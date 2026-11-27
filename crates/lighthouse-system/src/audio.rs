//! System audio: volume and mute for the default output, the default microphone, and
//! individual applications.
//!
//! Windows uses Core Audio. Every call initialises COM (multithreaded) on whatever thread runs
//! it and looks the device up again, so calls can run on any blocking-pool thread and always
//! follow the current default device. macOS uses CoreAudio for the output and microphone;
//! per-app volume is Windows-only ([`PER_APP`]).

/// What a volume or mute action controls.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Target {
    /// The default playback device.
    Output,
    /// The default recording device (microphone).
    Input,
    /// Every audio session of a process, matched by executable name (e.g. `spotify.exe`).
    App(String),
}

impl Target {
    /// From binding settings: `{ "target": "output" | "input" | "app", "app": "spotify.exe" }`.
    pub fn from_settings(settings: &serde_json::Value) -> anyhow::Result<Self> {
        match settings.get("target").and_then(|v| v.as_str()).unwrap_or("output") {
            "output" | "master" => Ok(Target::Output),
            "input" | "mic" => Ok(Target::Input),
            "app" => {
                anyhow::ensure!(PER_APP, "per-app volume isn't available on this platform (macOS has no way to set one app's volume)");
                let app = settings.get("app").and_then(|v| v.as_str()).unwrap_or("").trim();
                anyhow::ensure!(!app.is_empty(), "target \"app\" needs an \"app\" setting, e.g. spotify.exe");
                Ok(Target::App(app.to_string()))
            }
            other => anyhow::bail!("unknown audio target {other:?}"),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Target::Output => "Output".into(),
            Target::Input => "Microphone".into(),
            Target::App(exe) => {
                let name = exe.strip_suffix(".exe").unwrap_or(exe);
                let mut c = name.chars();
                c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
            }
        }
    }
}

/// A target's current state. `available` is false when an app has no audio session (it isn't
/// running or hasn't played anything yet).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Level {
    pub volume: f32,
    pub muted: bool,
    pub available: bool,
}

impl Level {
    pub const UNAVAILABLE: Level = Level { volume: 0.0, muted: false, available: false };
}

pub const SUPPORTED: bool = cfg!(any(windows, target_os = "macos"));

/// Whether one application's volume can be controlled (Windows only: macOS has no public API).
pub const PER_APP: bool = cfg!(windows);

pub fn level(target: &Target) -> anyhow::Result<Level> {
    imp::level(target)
}

/// Set volume (0.0-1.0). Returns the new level.
pub fn set_volume(target: &Target, volume: f32) -> anyhow::Result<Level> {
    imp::set_volume(target, volume.clamp(0.0, 1.0))
}

pub fn set_mute(target: &Target, muted: bool) -> anyhow::Result<Level> {
    imp::set_mute(target, muted)
}

#[cfg(windows)]
mod imp {
    use super::{Level, Target};
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{
        EDataFlow, IAudioSessionControl2, IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator,
        ISimpleAudioVolume, MMDeviceEnumerator, eCapture, eConsole, eRender,
    };
    use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    use windows::core::{Interface, PWSTR};

    fn com() {
        // S_FALSE (already initialised on this thread) is fine; a different apartment model
        // would make later calls fail with a clear error.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
    }

    fn default_device(flow: EDataFlow) -> anyhow::Result<IMMDevice> {
        com();
        unsafe {
            let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            Ok(enumerator.GetDefaultAudioEndpoint(flow, eConsole)?)
        }
    }

    fn endpoint(flow: EDataFlow) -> anyhow::Result<IAudioEndpointVolume> {
        let dev = default_device(flow)?;
        unsafe { Ok(dev.Activate(CLSCTX_ALL, None)?) }
    }

    fn endpoint_level(ep: &IAudioEndpointVolume) -> anyhow::Result<Level> {
        unsafe {
            Ok(Level { volume: ep.GetMasterVolumeLevelScalar()?, muted: ep.GetMute()?.as_bool(), available: true })
        }
    }

    fn process_exe(pid: u32) -> Option<String> {
        if pid == 0 {
            return None;
        }
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
            let _ = CloseHandle(h);
            if !ok {
                return None;
            }
            let path = String::from_utf16_lossy(&buf[..len as usize]);
            path.rsplit(['\\', '/']).next().map(str::to_string)
        }
    }

    /// Every session belonging to `exe` (case-insensitive) on the default output device.
    fn app_sessions(exe: &str) -> anyhow::Result<Vec<ISimpleAudioVolume>> {
        let dev = default_device(eRender)?;
        let mut out = Vec::new();
        unsafe {
            let manager: IAudioSessionManager2 = dev.Activate(CLSCTX_ALL, None)?;
            let sessions = manager.GetSessionEnumerator()?;
            for i in 0..sessions.GetCount()? {
                let control = sessions.GetSession(i)?;
                let control2: IAudioSessionControl2 = control.cast()?;
                let Ok(pid) = control2.GetProcessId() else { continue };
                if process_exe(pid).is_some_and(|name| name.eq_ignore_ascii_case(exe)) {
                    out.push(control.cast()?);
                }
            }
        }
        Ok(out)
    }

    fn sessions_level(sessions: &[ISimpleAudioVolume]) -> anyhow::Result<Level> {
        let Some(first) = sessions.first() else { return Ok(Level::UNAVAILABLE) };
        unsafe {
            Ok(Level { volume: first.GetMasterVolume()?, muted: first.GetMute()?.as_bool(), available: true })
        }
    }

    pub fn level(target: &Target) -> anyhow::Result<Level> {
        match target {
            Target::Output => endpoint_level(&endpoint(eRender)?),
            Target::Input => endpoint_level(&endpoint(eCapture)?),
            Target::App(exe) => sessions_level(&app_sessions(exe)?),
        }
    }

    pub fn set_volume(target: &Target, volume: f32) -> anyhow::Result<Level> {
        match target {
            Target::Output | Target::Input => {
                let ep = endpoint(if *target == Target::Output { eRender } else { eCapture })?;
                unsafe { ep.SetMasterVolumeLevelScalar(volume, std::ptr::null())? };
                endpoint_level(&ep)
            }
            Target::App(exe) => {
                let sessions = app_sessions(exe)?;
                for s in &sessions {
                    unsafe { s.SetMasterVolume(volume, std::ptr::null())? };
                }
                sessions_level(&sessions)
            }
        }
    }

    pub fn set_mute(target: &Target, muted: bool) -> anyhow::Result<Level> {
        match target {
            Target::Output | Target::Input => {
                let ep = endpoint(if *target == Target::Output { eRender } else { eCapture })?;
                unsafe { ep.SetMute(muted, std::ptr::null())? };
                endpoint_level(&ep)
            }
            Target::App(exe) => {
                let sessions = app_sessions(exe)?;
                for s in &sessions {
                    unsafe { s.SetMute(muted, std::ptr::null())? };
                }
                sessions_level(&sessions)
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    //! CoreAudio, through its C API. Volume uses the "virtual main volume" property from
    //! AudioToolbox's hardware service, which spreads one level across a device's channels
    //! the way the menu-bar slider does; devices without it fall back to the main element's
    //! volume, then to channels 1 and 2. Mute uses the device's mute property.
    //!
    //! Per-app volume isn't available: macOS has no public API for it.

    use super::{Level, Target};
    use std::ffi::c_void;
    use std::mem::size_of;

    type AudioObjectId = u32;
    type OsStatus = i32;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct PropertyAddress {
        selector: u32,
        scope: u32,
        element: u32,
    }

    const fn fourcc(s: &[u8; 4]) -> u32 {
        ((s[0] as u32) << 24) | ((s[1] as u32) << 16) | ((s[2] as u32) << 8) | (s[3] as u32)
    }

    const SYSTEM_OBJECT: AudioObjectId = 1;
    const DEFAULT_OUTPUT_DEVICE: u32 = fourcc(b"dOut");
    const DEFAULT_INPUT_DEVICE: u32 = fourcc(b"dIn ");
    const SCOPE_GLOBAL: u32 = fourcc(b"glob");
    const SCOPE_OUTPUT: u32 = fourcc(b"outp");
    const SCOPE_INPUT: u32 = fourcc(b"inpt");
    const ELEMENT_MAIN: u32 = 0;
    const VOLUME_SCALAR: u32 = fourcc(b"volm");
    const MUTE: u32 = fourcc(b"mute");
    const VIRTUAL_MAIN_VOLUME: u32 = fourcc(b"vmvc");

    #[link(name = "CoreAudio", kind = "framework")]
    unsafe extern "C" {
        fn AudioObjectHasProperty(id: AudioObjectId, address: *const PropertyAddress) -> u8;
        fn AudioObjectGetPropertyData(
            id: AudioObjectId,
            address: *const PropertyAddress,
            qualifier_size: u32,
            qualifier: *const c_void,
            size: *mut u32,
            data: *mut c_void,
        ) -> OsStatus;
        fn AudioObjectSetPropertyData(
            id: AudioObjectId,
            address: *const PropertyAddress,
            qualifier_size: u32,
            qualifier: *const c_void,
            size: u32,
            data: *const c_void,
        ) -> OsStatus;
    }

    #[link(name = "AudioToolbox", kind = "framework")]
    unsafe extern "C" {
        fn AudioHardwareServiceHasProperty(id: AudioObjectId, address: *const PropertyAddress) -> u8;
        fn AudioHardwareServiceGetPropertyData(
            id: AudioObjectId,
            address: *const PropertyAddress,
            qualifier_size: u32,
            qualifier: *const c_void,
            size: *mut u32,
            data: *mut c_void,
        ) -> OsStatus;
        fn AudioHardwareServiceSetPropertyData(
            id: AudioObjectId,
            address: *const PropertyAddress,
            qualifier_size: u32,
            qualifier: *const c_void,
            size: u32,
            data: *const c_void,
        ) -> OsStatus;
    }

    fn check(status: OsStatus, what: &str) -> anyhow::Result<()> {
        anyhow::ensure!(status == 0, "CoreAudio {what} failed (OSStatus {status})");
        Ok(())
    }

    fn get<T: Copy + Default>(id: AudioObjectId, addr: PropertyAddress, what: &str) -> anyhow::Result<T> {
        let mut value = T::default();
        let mut size = size_of::<T>() as u32;
        let status = unsafe {
            AudioObjectGetPropertyData(id, &addr, 0, std::ptr::null(), &mut size, &mut value as *mut T as *mut c_void)
        };
        check(status, what)?;
        Ok(value)
    }

    fn set<T: Copy>(id: AudioObjectId, addr: PropertyAddress, value: T, what: &str) -> anyhow::Result<()> {
        let status = unsafe {
            AudioObjectSetPropertyData(id, &addr, 0, std::ptr::null(), size_of::<T>() as u32, &value as *const T as *const c_void)
        };
        check(status, what)
    }

    fn has(id: AudioObjectId, addr: PropertyAddress) -> bool {
        unsafe { AudioObjectHasProperty(id, &addr) != 0 }
    }

    /// The current default device for `target`, and the scope to address it in.
    fn device(target: &Target) -> anyhow::Result<(AudioObjectId, u32)> {
        let (selector, scope) = match target {
            Target::Output => (DEFAULT_OUTPUT_DEVICE, SCOPE_OUTPUT),
            Target::Input => (DEFAULT_INPUT_DEVICE, SCOPE_INPUT),
            Target::App(_) => anyhow::bail!("per-app volume isn't available on macOS"),
        };
        let addr = PropertyAddress { selector, scope: SCOPE_GLOBAL, element: ELEMENT_MAIN };
        let id: AudioObjectId = get(SYSTEM_OBJECT, addr, "default device lookup")?;
        anyhow::ensure!(id != 0, "no default {} device", if scope == SCOPE_OUTPUT { "output" } else { "input" });
        Ok((id, scope))
    }

    fn volume(id: AudioObjectId, scope: u32) -> anyhow::Result<f32> {
        let virtual_main = PropertyAddress { selector: VIRTUAL_MAIN_VOLUME, scope, element: ELEMENT_MAIN };
        if unsafe { AudioHardwareServiceHasProperty(id, &virtual_main) } != 0 {
            let mut v: f32 = 0.0;
            let mut size = size_of::<f32>() as u32;
            let status = unsafe {
                AudioHardwareServiceGetPropertyData(id, &virtual_main, 0, std::ptr::null(), &mut size, &mut v as *mut f32 as *mut c_void)
            };
            check(status, "virtual main volume read")?;
            return Ok(v);
        }
        let main = PropertyAddress { selector: VOLUME_SCALAR, scope, element: ELEMENT_MAIN };
        if has(id, main) {
            return get(id, main, "volume read");
        }
        // Per-channel volume only: average channels 1 and 2 (whichever exist).
        let levels: Vec<f32> = (1..=2)
            .map(|ch| PropertyAddress { selector: VOLUME_SCALAR, scope, element: ch })
            .filter(|a| has(id, *a))
            .filter_map(|a| get(id, a, "channel volume read").ok())
            .collect();
        anyhow::ensure!(!levels.is_empty(), "this device has no adjustable volume");
        Ok(levels.iter().sum::<f32>() / levels.len() as f32)
    }

    fn set_volume_raw(id: AudioObjectId, scope: u32, v: f32) -> anyhow::Result<()> {
        let virtual_main = PropertyAddress { selector: VIRTUAL_MAIN_VOLUME, scope, element: ELEMENT_MAIN };
        if unsafe { AudioHardwareServiceHasProperty(id, &virtual_main) } != 0 {
            let status = unsafe {
                AudioHardwareServiceSetPropertyData(id, &virtual_main, 0, std::ptr::null(), size_of::<f32>() as u32, &v as *const f32 as *const c_void)
            };
            return check(status, "virtual main volume write");
        }
        let main = PropertyAddress { selector: VOLUME_SCALAR, scope, element: ELEMENT_MAIN };
        if has(id, main) {
            return set(id, main, v, "volume write");
        }
        let mut wrote = false;
        for ch in 1..=2 {
            let a = PropertyAddress { selector: VOLUME_SCALAR, scope, element: ch };
            if has(id, a) {
                set(id, a, v, "channel volume write")?;
                wrote = true;
            }
        }
        anyhow::ensure!(wrote, "this device has no adjustable volume");
        Ok(())
    }

    fn muted(id: AudioObjectId, scope: u32) -> bool {
        let a = PropertyAddress { selector: MUTE, scope, element: ELEMENT_MAIN };
        has(id, a) && get::<u32>(id, a, "mute read").map(|m| m != 0).unwrap_or(false)
    }

    pub fn level(target: &Target) -> anyhow::Result<Level> {
        let (id, scope) = device(target)?;
        Ok(Level { volume: volume(id, scope)?, muted: muted(id, scope), available: true })
    }

    pub fn set_volume(target: &Target, v: f32) -> anyhow::Result<Level> {
        let (id, scope) = device(target)?;
        set_volume_raw(id, scope, v)?;
        level(target)
    }

    pub fn set_mute(target: &Target, mute: bool) -> anyhow::Result<Level> {
        let (id, scope) = device(target)?;
        let a = PropertyAddress { selector: MUTE, scope, element: ELEMENT_MAIN };
        anyhow::ensure!(has(id, a), "this device can't be muted");
        set(id, a, mute as u32, "mute write")?;
        level(target)
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    use super::{Level, Target};

    pub fn level(_: &Target) -> anyhow::Result<Level> {
        anyhow::bail!("system audio control isn't implemented on this platform yet")
    }
    pub fn set_volume(_: &Target, _: f32) -> anyhow::Result<Level> {
        anyhow::bail!("system audio control isn't implemented on this platform yet")
    }
    pub fn set_mute(_: &Target, _: bool) -> anyhow::Result<Level> {
        anyhow::bail!("system audio control isn't implemented on this platform yet")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn targets_from_settings() {
        assert_eq!(Target::from_settings(&json!({})).unwrap(), Target::Output);
        assert_eq!(Target::from_settings(&json!({ "target": "mic" })).unwrap(), Target::Input);
        if PER_APP {
            assert_eq!(
                Target::from_settings(&json!({ "target": "app", "app": " spotify.exe " })).unwrap(),
                Target::App("spotify.exe".into())
            );
        } else {
            assert!(Target::from_settings(&json!({ "target": "app", "app": "spotify" })).is_err());
        }
        assert!(Target::from_settings(&json!({ "target": "app" })).is_err());
        assert!(Target::from_settings(&json!({ "target": "speakers" })).is_err());
    }

    #[test]
    fn labels() {
        assert_eq!(Target::App("spotify.exe".into()).label(), "Spotify");
        assert_eq!(Target::Input.label(), "Microphone");
    }

    /// Reads (never changes) the real output level. Fails only if there is no output device.
    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn reads_default_output_level() {
        let l = level(&Target::Output).expect("read output level");
        assert!(l.available);
        assert!((0.0..=1.0).contains(&l.volume));
    }

    #[cfg(windows)]
    #[test]
    fn missing_app_is_unavailable_not_an_error() {
        let l = level(&Target::App("no-such-app-lighthouse-test.exe".into())).unwrap();
        assert_eq!(l, Level::UNAVAILABLE);
    }
}
