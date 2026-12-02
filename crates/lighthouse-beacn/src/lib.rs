//! BEACN Mix Create and BEACN Mix backend: implements [`Controller`] on top of beacn-lib.
//!
//! See docs/spike-findings.md for what was verified on hardware. In short: interface 0 is
//! WinUSB on Windows and free on macOS; access is exclusive with the official BEACN App;
//! images are baseline JPEGs at any position; input is polled every 50 ms.
//!
//! The Mix (experimental, not yet tried on hardware) is the same to beacn-lib: the same
//! 800x480 screen, knobs and knob presses, but none of the Mix Create's buttons, so it simply
//! never sends those. A connected Mix Create is preferred if both are plugged in.

use beacn_lib::controller::messages::Message;
use beacn_lib::controller::{
    BeacnControlDevice, ButtonLighting, ButtonState, Buttons, Dials, Interactions,
    open_control_device,
};
use beacn_lib::manager::{get_beacn_mix_create_device, get_beacn_mix_device};
use beacn_lib::types::RGBA;
use lighthouse_core::device::{Controller, DeviceEvent};
use lighthouse_core::frame::Rect;
use lighthouse_core::input::{Button, Dial, InputEvent, Light, Rgb};
use std::sync::Arc;
use tokio::sync::mpsc;
use tracing::{debug, warn};

/// Which device it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model {
    MixCreate,
    /// Knobs only (no buttons). Experimental.
    Mix,
}

impl Model {
    /// Stable id for the settings page and the config folder: `mix_create` or `mix`.
    pub fn id(self) -> &'static str {
        match self {
            Model::MixCreate => "mix_create",
            Model::Mix => "mix",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "mix_create" => Some(Model::MixCreate),
            "mix" => Some(Model::Mix),
            _ => None,
        }
    }

    /// "Mix Create" or "Mix".
    pub fn short_name(self) -> &'static str {
        match self {
            Model::MixCreate => "Mix Create",
            Model::Mix => "Mix",
        }
    }

    /// "BEACN Mix Create" or "BEACN Mix".
    pub fn name(self) -> String {
        format!("BEACN {}", self.short_name())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error("no BEACN Mix Create or Mix is connected")]
    NotFound,
    #[error("the BEACN App is using the {}; close it so Lighthouse can connect", .0.short_name())]
    BusyWithBeacnApp(Model),
    /// Linux: the Beacn Utility (beacn-on-linux) opened it first.
    #[error("the Beacn Utility is using the {}; close it so Lighthouse can connect", .0.short_name())]
    BusyWithBeacnUtility(Model),
    /// Linux: another program has it.
    #[error("another program is using the {}; close it so Lighthouse can connect", .0.short_name())]
    Busy(Model),
    /// Linux: no permission to open it (no udev rule; see docs/linux.md).
    #[error("Lighthouse isn't allowed to open the {}: install its device permissions (see the Linux install steps), then plug it in again", .0.short_name())]
    PermissionDenied(Model),
    #[error("could not open the {}: {}", .0.short_name(), .1)]
    Other(Model, String),
}

impl OpenError {
    /// A few words, for a menu.
    pub fn short(&self) -> String {
        match self {
            OpenError::NotFound => "No BEACN device connected".into(),
            OpenError::BusyWithBeacnApp(m) => format!("The BEACN App is using the {}", m.short_name()),
            OpenError::BusyWithBeacnUtility(m) => format!("The Beacn Utility is using the {}", m.short_name()),
            OpenError::Busy(m) => format!("Another program is using the {}", m.short_name()),
            OpenError::PermissionDenied(m) => format!("No permission to open the {}", m.short_name()),
            OpenError::Other(m, _) => format!("Couldn't open the {}", m.short_name()),
        }
    }
}

/// An open Mix Create or Mix.
pub struct Device {
    dev: Arc<Box<dyn BeacnControlDevice>>,
    model: Model,
    serial: String,
    firmware: String,
}

impl Device {
    /// Find and open the first Mix Create, or else the first Mix. Input and disconnect events
    /// arrive on the returned channel until the device is shut down or lost.
    pub async fn open() -> Result<(Self, mpsc::UnboundedReceiver<DeviceEvent>), OpenError> {
        let (location, model) = match get_beacn_mix_create_device().await.into_iter().next() {
            Some(l) => (l, Model::MixCreate),
            None => (get_beacn_mix_device().await.into_iter().next().ok_or(OpenError::NotFound)?, Model::Mix),
        };

        let (input_tx, input_rx) = beacn_lib::flume::unbounded::<Interactions>();
        let (health_tx, health_rx) = beacn_lib::flume::unbounded::<()>();

        let dev = match open_control_device(location, Some(input_tx), health_tx).await {
            Ok(dev) => dev,
            Err(e) => {
                debug!("open_control_device failed: {e:?}");
                use beacn_lib::{BeacnError, UsbError};
                return Err(match e {
                    BeacnError::Usb(UsbError::PermissionDenied) => OpenError::PermissionDenied(model),
                    BeacnError::Usb(UsbError::Busy) if running("beacn-utility") => OpenError::BusyWithBeacnUtility(model),
                    BeacnError::Usb(UsbError::Busy) => OpenError::Busy(model),
                    _ if cfg!(windows) && running("BEACN.exe") => OpenError::BusyWithBeacnApp(model),
                    e => OpenError::Other(model, e.to_string()),
                });
            }
        };

        let (tx, rx) = mpsc::unbounded_channel();
        {
            let tx = tx.clone();
            tokio::spawn(async move {
                while let Ok(i) = input_rx.recv_async().await {
                    if tx.send(DeviceEvent::Input(map_interaction(i))).is_err() {
                        break;
                    }
                }
            });
        }
        tokio::spawn(async move {
            if health_rx.recv_async().await.is_ok() {
                let _ = tx.send(DeviceEvent::Disconnected);
            }
        });

        // beacn-lib returns before its background control task is accepting commands, and
        // commands sent in that window fail with "Sender is disconnected". Wait until a
        // keep-alive goes through so callers can use the device immediately.
        let mut ready = false;
        for _ in 0..60 {
            if dev.handle_message(Message::KeepAlive).await.is_ok() {
                ready = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        if !ready {
            return Err(OpenError::Other(model, "device opened but never became ready".into()));
        }

        let serial = dev.get_serial();
        let firmware = dev.get_version().to_string();
        Ok((Self { dev, model, serial, firmware }, rx))
    }

    pub fn model(&self) -> Model {
        self.model
    }

    pub fn serial(&self) -> &str {
        &self.serial
    }

    pub fn firmware(&self) -> &str {
        &self.firmware
    }

    async fn send(&self, msg: Message) -> anyhow::Result<()> {
        self.dev.handle_message(msg).await.map(|_| ()).map_err(|e| anyhow::anyhow!("{e:?}"))
    }
}

impl Controller for Device {
    fn display_size(&self) -> (u32, u32) {
        self.dev.get_display_size()
    }

    async fn draw_jpeg(&self, area: Rect, jpeg: Vec<u8>) -> anyhow::Result<()> {
        self.send(Message::Image(area.x, area.y, Arc::new(jpeg))).await
    }

    async fn set_light(&self, light: Light, colour: Rgb) -> anyhow::Result<()> {
        let target = match light {
            // beacn-lib calls these Dial1-4, but on the hardware they light the mute buttons
            // under the knobs (verified with the light_test example; the knobs have no LEDs).
            Light::Mute(d) => [
                ButtonLighting::Dial1,
                ButtonLighting::Dial2,
                ButtonLighting::Dial3,
                ButtonLighting::Dial4,
            ][d.index()],
            Light::Mix => ButtonLighting::Mix,
            Light::PageLeft => ButtonLighting::Left,
            Light::PageRight => ButtonLighting::Right,
        };
        let Rgb(r, g, b) = colour;
        self.send(Message::ButtonColour(target, RGBA::from([r, g, b, 255]))).await
    }

    async fn set_brightness(&self, percent: u8) -> anyhow::Result<()> {
        self.send(Message::DisplayBrightness(percent.clamp(1, 100))).await
    }

    async fn set_dim_timeout(&self, after: std::time::Duration) -> anyhow::Result<()> {
        // beacn-lib accepts 30-300 s.
        let secs = after.as_secs().clamp(30, 300);
        self.send(Message::DisplayDimTime(std::time::Duration::from_secs(secs))).await
    }

    async fn set_screen(&self, on: bool) -> anyhow::Result<()> {
        self.send(Message::Enabled(on)).await
    }

    async fn keep_alive(&self) -> anyhow::Result<()> {
        self.send(Message::KeepAlive).await
    }

    async fn shutdown(self) -> anyhow::Result<()> {
        if let Err(e) = self.send(Message::Enabled(false)).await {
            warn!("could not blank the device on shutdown: {e}");
        }
        // Dropping the last handle stops beacn-lib's control task; give it time to close USB.
        drop(self.dev);
        tokio::time::sleep(std::time::Duration::from_millis(600)).await;
        Ok(())
    }
}

fn dial(d: Dials) -> Dial {
    let n = match d {
        Dials::Dial1 => 1,
        Dials::Dial2 => 2,
        Dials::Dial3 => 3,
        Dials::Dial4 => 4,
    };
    Dial::new(n).expect("1-4 is a valid dial")
}

fn button(b: Buttons) -> Button {
    let d = |n| Dial::new(n).expect("1-4 is a valid dial");
    match b {
        Buttons::AudienceMix => Button::Mix,
        Buttons::PageLeft => Button::PageLeft,
        Buttons::PageRight => Button::PageRight,
        Buttons::Dial1 => Button::DialPress(d(1)),
        Buttons::Dial2 => Button::DialPress(d(2)),
        Buttons::Dial3 => Button::DialPress(d(3)),
        Buttons::Dial4 => Button::DialPress(d(4)),
        Buttons::Audience1 => Button::Mute(d(1)),
        Buttons::Audience2 => Button::Mute(d(2)),
        Buttons::Audience3 => Button::Mute(d(3)),
        Buttons::Audience4 => Button::Mute(d(4)),
    }
}

fn map_interaction(i: Interactions) -> InputEvent {
    match i {
        Interactions::ButtonPress(b, ButtonState::Press) => InputEvent::ButtonDown(button(b)),
        Interactions::ButtonPress(b, ButtonState::Release) => InputEvent::ButtonUp(button(b)),
        Interactions::DialChanged(d, delta) => InputEvent::DialTurned { dial: dial(d), delta: delta as i32 },
    }
}

/// Whether a program with this name is running, to say who has the device. On Windows the
/// official app holds it exclusively (error 5 on open), which beacn-lib reports as a generic
/// USB error; on Linux a busy device says so, and this only names the likely holder.
fn running(name: &str) -> bool {
    use sysinfo::{ProcessesToUpdate, System};
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::All, false);
    sys.processes().values().any(|p| p.name().to_string_lossy().eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_every_button() {
        use strum_like::ALL_BUTTONS;
        let ids: Vec<String> = ALL_BUTTONS.iter().map(|b| button(*b).id()).collect();
        assert_eq!(
            ids,
            [
                "mix", "page_left", "page_right", "dial1", "dial2", "dial3", "dial4", "mute1",
                "mute2", "mute3", "mute4"
            ]
        );
    }

    #[test]
    fn maps_dial_delta() {
        assert_eq!(
            map_interaction(Interactions::DialChanged(Dials::Dial3, -7)),
            InputEvent::DialTurned { dial: Dial::new(3).unwrap(), delta: -7 }
        );
    }

    mod strum_like {
        use beacn_lib::controller::Buttons;
        pub const ALL_BUTTONS: [Buttons; 11] = [
            Buttons::AudienceMix,
            Buttons::PageLeft,
            Buttons::PageRight,
            Buttons::Dial1,
            Buttons::Dial2,
            Buttons::Dial3,
            Buttons::Dial4,
            Buttons::Audience1,
            Buttons::Audience2,
            Buttons::Audience3,
            Buttons::Audience4,
        ];
    }
}
