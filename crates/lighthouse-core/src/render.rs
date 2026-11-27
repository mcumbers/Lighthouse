//! The renderer abstraction: HTML in, an RGB frame out.
//!
//! Blitz is the chosen implementation (see docs/renderer-findings.md). CEF is a proven
//! alternative that could sit behind the same trait if themes ever need JavaScript.

use crate::frame::Frame;

pub trait Renderer {
    /// Render a complete HTML document at the given size.
    ///
    /// Not `Send`: renderers may keep thread-local state, so the frame loop owns its renderer
    /// on a dedicated thread.
    fn render(&mut self, html: &str, width: u32, height: u32) -> anyhow::Result<Frame>;
}
