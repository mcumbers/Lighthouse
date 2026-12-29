//! Action modules: how knobs and buttons do things, and how what they control shows up on
//! the device. See docs/actions-design.md for the design this implements.
//!
//! - [`manifest`]: what a module declares (its actions, where they fit, their feedback).
//! - [`module`]: the [`ActionModule`](module::ActionModule) contract and its runtime, which
//!   combines knob turns while a module is busy.
//! - [`config`]: the bindings file (columns of controls, each slot bound to `module.action`,
//!   and the cards on the screen above them).
//! - [`cards`]: the card types the screen can show.
//! - [`feedback`]: what a binding reports back.
//! - [`host`]: routes device input to bindings and turns feedback into theme state and LEDs.
//! - [`local`]: a built-in module whose state lives in Lighthouse itself.
//! - [`plugin`]: plugin modules, separate processes speaking JSON-RPC over stdio.

pub mod cards;
pub mod config;
pub mod feedback;
pub mod host;
pub mod local;
pub mod manifest;
pub mod module;
pub mod plugin;

pub use feedback::{Colour, Feedback, List};
pub use host::{DeviceCommand, Host};
pub use module::{ActionModule, BindingId, HostMsg, ModuleCtx, ModuleEvent};
