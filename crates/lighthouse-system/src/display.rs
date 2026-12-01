//! The computer's own display brightness (not the Mix Create's screen).
//!
//! - **Windows:** laptop panels through WMI (`WmiMonitorBrightness` in `root\WMI`), and
//!   external monitors over DDC/CI through the Monitor Configuration API (`dxva2`). Most
//!   desktop monitors support DDC/CI, though some ship with it turned off in their on-screen
//!   menu. Every display that answers is read (averaged) and set together.
//! - **macOS:** the built-in display, through the DisplayServices framework (private, but
//!   long-standing and widely used). It's loaded at run time, so a Mac without it gets a clear
//!   error rather than a crash. External monitors aren't covered.
//! - **Linux:** laptop panels through `/sys/class/backlight` and systemd-logind, and external
//!   monitors over DDC/CI through `/dev/i2c-*` (the `i2c-dev` driver, with permission from
//!   `assets/linux/70-lighthouse.rules`). Every display that answers, as on Windows.
//!
//! DDC/CI is slow (tens of milliseconds per call), so callers should run these off the async
//! runtime and avoid polling them often.

/// Whether this platform has an implementation at all.
pub const SUPPORTED: bool = cfg!(any(windows, target_os = "macos", target_os = "linux"));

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

#[cfg(target_os = "linux")]
mod imp {
    pub fn brightness() -> anyhow::Result<f32> {
        let mut levels = backlight::levels();
        levels.extend(ddc::levels());
        anyhow::ensure!(!levels.is_empty(), none_answered());
        Ok(levels.iter().sum::<f32>() / levels.len() as f32)
    }

    pub fn set_brightness(level: f32) -> anyhow::Result<f32> {
        let set = backlight::set(level) + ddc::set(level);
        anyhow::ensure!(set > 0, none_answered());
        Ok(level)
    }

    fn none_answered() -> anyhow::Error {
        let mut why = String::from("no display answered a brightness request");
        if let Some(hint) = ddc::hint() {
            why.push_str(": ");
            why.push_str(hint);
        }
        anyhow::anyhow!(why)
    }

    /// Laptop panels: read from `/sys/class/backlight`, set through systemd-logind, which lets
    /// the person at the computer change it without root.
    mod backlight {
        use std::path::{Path, PathBuf};
        use std::time::Duration;

        /// One device per panel: a panel can have several interfaces (firmware, platform, raw),
        /// and only the preferred kind is used, as desktops do.
        fn panels() -> Vec<PathBuf> {
            let Ok(entries) = std::fs::read_dir("/sys/class/backlight") else { return Vec::new() };
            let all: Vec<(PathBuf, String)> = entries
                .flatten()
                .map(|e| e.path())
                .map(|p| {
                    let kind = std::fs::read_to_string(p.join("type")).unwrap_or_default().trim().to_string();
                    (p, kind)
                })
                .collect();
            for kind in ["firmware", "platform", "raw"] {
                let chosen: Vec<PathBuf> = all.iter().filter(|(_, k)| k == kind).map(|(p, _)| p.clone()).collect();
                if !chosen.is_empty() {
                    return chosen;
                }
            }
            Vec::new()
        }

        fn read(path: &Path, file: &str) -> Option<u32> {
            std::fs::read_to_string(path.join(file)).ok()?.trim().parse().ok()
        }

        pub fn levels() -> Vec<f32> {
            panels()
                .iter()
                .filter_map(|p| {
                    let max = read(p, "max_brightness").filter(|m| *m > 0)?;
                    let now = read(p, "actual_brightness").or_else(|| read(p, "brightness"))?;
                    Some((now as f32 / max as f32).clamp(0.0, 1.0))
                })
                .collect()
        }

        /// Set every panel; returns how many accepted.
        pub fn set(level: f32) -> usize {
            panels()
                .iter()
                .filter(|p| {
                    let Some(max) = read(p, "max_brightness").filter(|m| *m > 0) else { return false };
                    // Never all the way off: at 0 some panels go black, which looks broken.
                    let value = ((max as f32 * level).round() as u32).max(1);
                    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    match set_with_logind(&name, value) {
                        Ok(()) => true,
                        // Without logind (or an inactive session), writing works only where a
                        // rule allows it.
                        Err(e) => {
                            let written = std::fs::write(p.join("brightness"), value.to_string()).is_ok();
                            if !written {
                                tracing::debug!("couldn't set {name}'s brightness through logind: {e}");
                            }
                            written
                        }
                    }
                })
                .count()
        }

        fn set_with_logind(name: &str, value: u32) -> Result<(), dbus::Error> {
            let conn = dbus::blocking::Connection::new_system()?;
            let session = conn.with_proxy("org.freedesktop.login1", "/org/freedesktop/login1/session/auto", Duration::from_secs(2));
            session.method_call("org.freedesktop.login1.Session", "SetBrightness", ("backlight", name, value))
        }
    }

    /// External monitors over DDC/CI: the Monitor Control Command Set's brightness (VCP 0x10),
    /// through the `i2c-dev` driver's `/dev/i2c-*`. Only the graphics cards' buses are tried.
    /// Finding the monitors means asking each bus, so the list is kept for a few minutes.
    mod ddc {
        use std::fs::File;
        use std::io::{Read, Write};
        use std::os::fd::AsRawFd;
        use std::path::{Path, PathBuf};
        use std::sync::Mutex;
        use std::time::{Duration, Instant};

        const I2C_SLAVE: libc::c_ulong = 0x0703;
        const DDC_ADDRESS: libc::c_ulong = 0x37;
        const BRIGHTNESS: u8 = 0x10;
        const KEEP_LIST: Duration = Duration::from_secs(300);

        #[derive(Default)]
        struct Found {
            at: Option<Instant>,
            monitors: Vec<PathBuf>,
            /// Display buses Lighthouse wasn't allowed to open.
            denied: usize,
            /// No `/sys/class/i2c-dev`: the driver isn't loaded.
            no_driver: bool,
        }

        static FOUND: Mutex<Found> = Mutex::new(Found { at: None, monitors: Vec::new(), denied: 0, no_driver: false });

        fn monitors() -> Vec<PathBuf> {
            let mut found = FOUND.lock().unwrap();
            if found.at.is_none_or(|t| t.elapsed() > KEEP_LIST) {
                *found = search();
            }
            found.monitors.clone()
        }

        /// The next read asks every bus again (after a monitor stopped answering).
        fn forget() {
            FOUND.lock().unwrap().at = None;
        }

        /// Why no monitor was found, when there's a reason Lighthouse can see.
        pub fn hint() -> Option<&'static str> {
            let found = FOUND.lock().unwrap();
            if found.no_driver {
                Some("external monitors need the i2c-dev driver: install Lighthouse's device permissions (see Lighthouse on Linux), then restart the computer")
            } else if found.denied > 0 {
                Some("external monitors need permission for /dev/i2c-*: install Lighthouse's device permissions (see Lighthouse on Linux), then restart the computer")
            } else {
                None
            }
        }

        fn search() -> Found {
            let mut found = Found { at: Some(Instant::now()), ..Default::default() };
            let Ok(entries) = std::fs::read_dir("/sys/class/i2c-dev") else {
                found.no_driver = true;
                return found;
            };
            for entry in entries.flatten() {
                if !is_display_bus(&entry.path()) {
                    continue;
                }
                let dev = Path::new("/dev").join(entry.file_name());
                match File::options().read(true).write(true).open(&dev) {
                    Ok(mut bus) => {
                        if get_brightness(&mut bus).is_ok() {
                            found.monitors.push(dev);
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => found.denied += 1,
                    Err(_) => {}
                }
            }
            tracing::debug!("DDC/CI monitors: {:?}", found.monitors);
            found
        }

        /// A graphics card's bus: under a DRM connector, or (NVIDIA's driver) a display
        /// controller's PCI device.
        fn is_display_bus(class_entry: &Path) -> bool {
            let Ok(device) = std::fs::canonicalize(class_entry.join("device")) else { return false };
            if device.to_string_lossy().contains("/drm/") {
                return true;
            }
            device
                .parent()
                .and_then(|p| std::fs::read_to_string(p.join("class")).ok())
                .is_some_and(|c| c.trim().starts_with("0x03"))
        }

        fn open(path: &Path) -> std::io::Result<File> {
            File::options().read(true).write(true).open(path)
        }

        fn address(bus: &File) -> std::io::Result<()> {
            if unsafe { libc::ioctl(bus.as_raw_fd(), I2C_SLAVE, DDC_ADDRESS) } < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        }

        /// The checksum of a message to the monitor: XOR with the monitor's write address.
        fn with_checksum(body: &[u8]) -> Vec<u8> {
            let check = body.iter().fold(0x6e, |a, b| a ^ b);
            let mut out = body.to_vec();
            out.push(check);
            out
        }

        /// (current, maximum).
        fn get_brightness(bus: &mut File) -> std::io::Result<(u16, u16)> {
            address(bus)?;
            bus.write_all(&with_checksum(&[0x51, 0x82, 0x01, BRIGHTNESS]))?;
            std::thread::sleep(Duration::from_millis(40));
            let mut reply = [0u8; 11];
            bus.read_exact(&mut reply)?;
            parse_reply(&reply).ok_or_else(|| std::io::Error::other("not a brightness reply"))
        }

        /// A "VCP feature reply": source, length, opcode 0x02, result, code, type, max (2
        /// bytes), current (2 bytes), checksum.
        fn parse_reply(r: &[u8; 11]) -> Option<(u16, u16)> {
            let check = r[..10].iter().fold(0x50, |a, b| a ^ b);
            let ok = r[1] == 0x88 && r[2] == 0x02 && r[3] == 0 && r[4] == BRIGHTNESS && check == r[10];
            let max = u16::from_be_bytes([r[6], r[7]]);
            let current = u16::from_be_bytes([r[8], r[9]]);
            (ok && max > 0).then_some((current, max))
        }

        fn set_brightness(bus: &mut File, value: u16) -> std::io::Result<()> {
            address(bus)?;
            let [hi, lo] = value.to_be_bytes();
            bus.write_all(&with_checksum(&[0x51, 0x84, 0x03, BRIGHTNESS, hi, lo]))?;
            // Monitors need a moment before the next command.
            std::thread::sleep(Duration::from_millis(50));
            Ok(())
        }

        pub fn levels() -> Vec<f32> {
            let mut out = Vec::new();
            for path in monitors() {
                match open(&path).and_then(|mut b| get_brightness(&mut b)) {
                    Ok((current, max)) => out.push((current as f32 / max as f32).clamp(0.0, 1.0)),
                    Err(_) => forget(),
                }
            }
            out
        }

        /// Set every monitor; returns how many accepted.
        pub fn set(level: f32) -> usize {
            let mut count = 0;
            for path in monitors() {
                let result = open(&path).and_then(|mut bus| {
                    let (_, max) = get_brightness(&mut bus)?;
                    std::thread::sleep(Duration::from_millis(40));
                    set_brightness(&mut bus, (max as f32 * level).round() as u16)
                });
                match result {
                    Ok(()) => count += 1,
                    Err(_) => forget(),
                }
            }
            count
        }

        #[cfg(test)]
        mod tests {
            use super::*;

            #[test]
            fn builds_and_reads_messages() {
                // A "get brightness" request, as ddcutil sends it.
                assert_eq!(with_checksum(&[0x51, 0x82, 0x01, 0x10]), [0x51, 0x82, 0x01, 0x10, 0xac]);
                // A reply: brightness 50 of 100.
                let mut reply = [0x6e, 0x88, 0x02, 0x00, 0x10, 0x00, 0x00, 0x64, 0x00, 0x32, 0x00];
                reply[10] = reply[..10].iter().fold(0x50, |a, b| a ^ b);
                assert_eq!(parse_reply(&reply), Some((50, 100)));
                reply[3] = 1; // "unsupported"
                assert_eq!(parse_reply(&reply), None);
            }
        }
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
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
