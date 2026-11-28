//! The computer's own display brightness (not the Mix Create's screen).
//!
//! - **Windows:** laptop panels through WMI (`WmiMonitorBrightness` in `root\WMI`), and
//!   external monitors over DDC/CI through the Monitor Configuration API (`dxva2`). Most
//!   desktop monitors support DDC/CI, though some ship with it turned off in their on-screen
//!   menu. Every display that answers is read (averaged) and set together.
//! - **macOS:** the built-in display, through the DisplayServices framework (private, but
//!   long-standing and widely used). It's loaded at run time, so a Mac without it gets a clear
//!   error rather than a crash. External monitors aren't covered.
//!
//! DDC/CI is slow (tens of milliseconds per call), so callers should run these off the async
//! runtime and avoid polling them often.

/// Whether this platform has an implementation at all.
pub const SUPPORTED: bool = cfg!(any(windows, target_os = "macos"));

/// Current brightness, 0.0-1.0 (the average across monitors on Windows).
pub fn brightness() -> anyhow::Result<f32> {
    imp::brightness()
}

/// Set brightness, 0.0-1.0. Returns the new level.
pub fn set_brightness(level: f32) -> anyhow::Result<f32> {
    imp::set_brightness(level.clamp(0.0, 1.0))
}

#[cfg(windows)]
mod imp {
    use windows::Win32::Devices::Display::{
        DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
        GetPhysicalMonitorsFromHMONITOR, PHYSICAL_MONITOR, SetMonitorBrightness,
    };
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
    use windows::core::BOOL;

    unsafe extern "system" fn collect(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let list = unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) };
        list.push(monitor);
        true.into()
    }

    /// Run `f` on every physical monitor that answers a brightness query, with its
    /// (min, current, max) range.
    fn with_monitors<T>(mut f: impl FnMut(&PHYSICAL_MONITOR, (u32, u32, u32)) -> Option<T>) -> anyhow::Result<Vec<T>> {
        let mut handles: Vec<HMONITOR> = Vec::new();
        unsafe {
            let _ = EnumDisplayMonitors(None, None, Some(collect), LPARAM(&mut handles as *mut _ as isize));
        }
        let mut out = Vec::new();
        for h in handles {
            let mut count = 0u32;
            if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(h, &mut count) }.is_err() || count == 0 {
                continue;
            }
            let mut monitors = vec![PHYSICAL_MONITOR::default(); count as usize];
            if unsafe { GetPhysicalMonitorsFromHMONITOR(h, &mut monitors) }.is_err() {
                continue;
            }
            for m in &monitors {
                let (mut min, mut cur, mut max) = (0u32, 0u32, 0u32);
                if unsafe { GetMonitorBrightness(m.hPhysicalMonitor, &mut min, &mut cur, &mut max) } != 0 && max > min {
                    if let Some(v) = f(m, (min, cur, max)) {
                        out.push(v);
                    }
                }
            }
            unsafe {
                let _ = DestroyPhysicalMonitors(&monitors);
            }
        }
        Ok(out)
    }

    fn none_answered() -> anyhow::Error {
        anyhow::anyhow!(
            "no display answered a brightness request (laptop panels use WMI; external monitors need DDC/CI, which may be off in the monitor's menu)"
        )
    }

    /// Laptop panels: `WmiMonitorBrightness` / `WmiMonitorBrightnessMethods` in `root\WMI`.
    mod panel {
        use serde::{Deserialize, Serialize};
        use wmi::WMIConnection;

        #[derive(Deserialize)]
        #[serde(rename = "WmiMonitorBrightness", rename_all = "PascalCase")]
        struct Brightness {
            current_brightness: u8,
            active: bool,
        }

        #[derive(Deserialize)]
        #[serde(rename = "WmiMonitorBrightnessMethods")]
        struct Methods {
            #[serde(rename = "__Path")]
            path: String,
            #[serde(rename = "Active")]
            active: bool,
        }

        #[derive(Serialize)]
        #[serde(rename_all = "PascalCase")]
        struct SetArgs {
            timeout: u32,
            brightness: u8,
        }

        fn connect() -> Option<WMIConnection> {
            WMIConnection::with_namespace_path(r"root\WMI").ok()
        }

        /// Each active panel's brightness, 0.0-1.0 (empty on desktops).
        pub fn levels() -> Vec<f32> {
            let Some(con) = connect() else { return Vec::new() };
            con.query::<Brightness>()
                .unwrap_or_default()
                .into_iter()
                .filter(|b| b.active)
                .map(|b| b.current_brightness as f32 / 100.0)
                .collect()
        }

        /// Set every active panel; returns how many accepted.
        pub fn set(level: f32) -> usize {
            let Some(con) = connect() else { return 0 };
            let percent = (level * 100.0).round() as u8;
            con.query::<Methods>()
                .unwrap_or_default()
                .into_iter()
                .filter(|m| m.active)
                .filter(|m| {
                    con.exec_instance_method::<Methods, ()>(&m.path, "WmiSetBrightness", SetArgs { timeout: 0, brightness: percent })
                        .is_ok()
                })
                .count()
        }
    }

    pub fn brightness() -> anyhow::Result<f32> {
        let mut levels = panel::levels();
        levels.extend(with_monitors(|_, (min, cur, max)| Some((cur - min) as f32 / (max - min) as f32))?);
        anyhow::ensure!(!levels.is_empty(), none_answered());
        Ok(levels.iter().sum::<f32>() / levels.len() as f32)
    }

    pub fn set_brightness(level: f32) -> anyhow::Result<f32> {
        let panels = panel::set(level);
        let monitors = with_monitors(|m, (min, _, max)| {
            let value = min + ((max - min) as f32 * level).round() as u32;
            (unsafe { SetMonitorBrightness(m.hPhysicalMonitor, value) } != 0).then_some(())
        })?;
        anyhow::ensure!(panels + monitors.len() > 0, none_answered());
        Ok(level)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::{CString, c_char, c_void};

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGMainDisplayID() -> u32;
    }

    unsafe extern "C" {
        fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }

    type GetFn = unsafe extern "C" fn(display: u32, brightness: *mut f32) -> i32;
    type SetFn = unsafe extern "C" fn(display: u32, brightness: f32) -> i32;

    const RTLD_LAZY: i32 = 1;

    fn symbols() -> anyhow::Result<(GetFn, SetFn)> {
        let path = CString::new("/System/Library/PrivateFrameworks/DisplayServices.framework/DisplayServices").unwrap();
        let handle = unsafe { dlopen(path.as_ptr(), RTLD_LAZY) };
        anyhow::ensure!(!handle.is_null(), "DisplayServices isn't available on this Mac");
        let lookup = |name: &str| {
            let n = CString::new(name).unwrap();
            unsafe { dlsym(handle, n.as_ptr()) }
        };
        let (get, set) = (lookup("DisplayServicesGetBrightness"), lookup("DisplayServicesSetBrightness"));
        anyhow::ensure!(!get.is_null() && !set.is_null(), "DisplayServices has no brightness functions on this Mac");
        Ok(unsafe { (std::mem::transmute::<*mut c_void, GetFn>(get), std::mem::transmute::<*mut c_void, SetFn>(set)) })
    }

    pub fn brightness() -> anyhow::Result<f32> {
        let (get, _) = symbols()?;
        let mut v = 0.0f32;
        let status = unsafe { get(CGMainDisplayID(), &mut v) };
        anyhow::ensure!(status == 0, "the main display doesn't report a brightness (error {status}); external displays aren't supported");
        Ok(v)
    }

    pub fn set_brightness(level: f32) -> anyhow::Result<f32> {
        let (_, set) = symbols()?;
        let status = unsafe { set(CGMainDisplayID(), level) };
        anyhow::ensure!(status == 0, "couldn't set the main display's brightness (error {status})");
        Ok(level)
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    pub fn brightness() -> anyhow::Result<f32> {
        anyhow::bail!("display brightness isn't implemented on this platform")
    }
    pub fn set_brightness(_: f32) -> anyhow::Result<f32> {
        anyhow::bail!("display brightness isn't implemented on this platform")
    }
}

#[cfg(test)]
mod tests {
    /// Read-only: reports what this machine's display answers, and never changes it. Passes
    /// either way, since not every display supports brightness control.
    #[test]
    fn reads_brightness_or_explains_why_not() {
        match super::brightness() {
            Ok(v) => {
                assert!((0.0..=1.0).contains(&v));
                println!("display brightness: {:.0}%", v * 100.0);
            }
            Err(e) => {
                assert!(!e.to_string().is_empty());
                println!("display brightness unavailable: {e:#}");
            }
        }
    }
}
