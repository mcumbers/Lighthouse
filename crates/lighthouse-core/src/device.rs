//! The device abstraction. A backend (e.g. `lighthouse-beacn`) implements [`Controller`];
//! input arrives separately on the channel the backend hands out when it opens a device.

use crate::frame::Rect;
use crate::input::{InputEvent, Light, Rgb};
use std::future::Future;

/// What a device backend reports on its event channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceEvent {
    Input(InputEvent),
    /// The device was unplugged or its connection failed. The handle is now dead.
    Disconnected,
}

/// A connected controller with a screen.
///
/// Methods complete only once the device has accepted the command, which gives the frame
/// loop natural backpressure: it never queues more than one image.
pub trait Controller: Send + Sync + 'static {
    /// Screen size in pixels (800x480 on the Mix Create).
    fn display_size(&self) -> (u32, u32);

    /// Draw a baseline JPEG at `area`'s position. The JPEG must be exactly `area`'s size.
    fn draw_jpeg(&self, area: Rect, jpeg: Vec<u8>) -> impl Future<Output = anyhow::Result<()>> + Send;

    fn set_light(&self, light: Light, colour: Rgb) -> impl Future<Output = anyhow::Result<()>> + Send;

    /// Display brightness, 1-100.
    fn set_brightness(&self, percent: u8) -> impl Future<Output = anyhow::Result<()>> + Send;

    /// How long without input before the screen dims.
    fn set_dim_timeout(&self, after: std::time::Duration) -> impl Future<Output = anyhow::Result<()>> + Send;

    /// Turn the screen on or off. Note: on the Mix Create, drawing an image turns it back on.
    fn set_screen(&self, on: bool) -> impl Future<Output = anyhow::Result<()>> + Send;

    /// Called periodically while idle so the device knows the host is alive.
    fn keep_alive(&self) -> impl Future<Output = anyhow::Result<()>> + Send;

    /// Blank the device and release it. Must be called before exit: killing the process while
    /// an image is mid-send can lock the Mix Create's firmware until it is power cycled.
    fn shutdown(self) -> impl Future<Output = anyhow::Result<()>> + Send
    where
        Self: Sized;
}
