//! System audio: volume and mute for the default output, the default microphone, and
//! individual applications.
//!
//! Windows uses Core Audio. Every call initialises COM (multithreaded) on whatever thread runs
//! it and looks the device up again, so calls can run on any blocking-pool thread and always
//! follow the current default device. macOS isn't implemented yet; there,
//! [`SUPPORTED`] is false and the module doesn't offer audio actions.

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

pub const SUPPORTED: bool = cfg!(windows);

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

#[cfg(not(windows))]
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
        assert_eq!(
            Target::from_settings(&json!({ "target": "app", "app": " spotify.exe " })).unwrap(),
            Target::App("spotify.exe".into())
        );
        assert!(Target::from_settings(&json!({ "target": "app" })).is_err());
        assert!(Target::from_settings(&json!({ "target": "speakers" })).is_err());
    }

    #[test]
    fn labels() {
        assert_eq!(Target::App("spotify.exe".into()).label(), "Spotify");
        assert_eq!(Target::Input.label(), "Microphone");
    }

    /// Reads (never changes) the real output level. Fails only if Windows has no output device.
    #[cfg(windows)]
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
