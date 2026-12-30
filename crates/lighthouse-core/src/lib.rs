//! Core of Lighthouse: everything that does not depend on a particular device or renderer.
//!
//! - [`input`]: the physical controls and the events they produce.
//! - [`device`]: the [`Controller`](device::Controller) trait a device backend implements.
//! - [`render`]: the [`Renderer`](render::Renderer) trait (HTML in, pixels out).
//! - [`theme`]: binds app state into a theme's HTML template.
//! - [`frame`]: frames, changed-region detection, and JPEG encoding for the device.

pub mod device;
pub mod frame;
pub mod input;
pub mod plugin_cards;
pub mod render;
pub mod theme;
