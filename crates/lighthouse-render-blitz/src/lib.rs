//! Renders theme HTML to frames with Blitz, headless on the CPU.
//!
//! Each call parses the whole document again. The renderer spike measured that at about
//! 7 ms for an 800x480 theme (well under the device's ~63 ms per full frame), so patching
//! the DOM in place is left as a later optimisation.
//!
//! Known Blitz CSS gaps (docs/renderer-findings.md): the hard-stop gradient shorthand
//! (`red 30%, #444 0`) and horizontal margins on inline elements.
//!
//! **Images.** There's no network: a renderer made [`with_resources`](BlitzRenderer::with_resources)
//! loads `<img src>` and CSS `url()` from a [`Resources`] lookup instead, synchronously, so the
//! frame always has the latest picture (e.g. a media card's current frame). PNG and JPEG
//! bytes are decoded.

use anyrender::{AntiAliasing, PaintScene as _, render_to_buffer};
use anyrender_vello_cpu::VelloCpuImageRenderer;
use blitz_dom::DocumentConfig;
use blitz_html::HtmlDocument;
use blitz_paint::paint_scene;
pub use blitz_traits::net::Bytes;
use blitz_traits::net::{NetHandler, NetProvider, Request};
use blitz_traits::shell::{ColorScheme, Viewport};
use std::sync::Arc;
use lighthouse_core::frame::Frame;
use lighthouse_core::render::Renderer;
use peniko::kurbo::Rect;
use peniko::{Color, Fill};

/// Where a renderer's images come from, by URL (e.g. `lh-media://3f2a`).
pub trait Resources: Send + Sync + 'static {
    /// The encoded image (PNG or JPEG) at `url`, if there is one.
    fn get(&self, url: &str) -> Option<Bytes>;
}

/// Answers Blitz's requests from [`Resources`] at once, inside the request.
struct Lookup(Arc<dyn Resources>);

impl NetProvider for Lookup {
    fn fetch(&self, _doc_id: usize, request: Request, handler: Box<dyn NetHandler>) {
        let url = request.url.to_string();
        match self.0.get(&url) {
            Some(bytes) => handler.bytes(url, bytes),
            None => handler.error(url, "no such resource".into()),
        }
    }
}

#[derive(Default)]
pub struct BlitzRenderer {
    resources: Option<Arc<dyn Resources>>,
}

impl BlitzRenderer {
    pub fn new() -> Self {
        Self::default()
    }

    /// A renderer that loads images from `resources`.
    pub fn with_resources(resources: Arc<dyn Resources>) -> Self {
        Self { resources: Some(resources) }
    }
}

impl Renderer for BlitzRenderer {
    fn render(&mut self, html: &str, width: u32, height: u32) -> anyhow::Result<Frame> {
        let mut doc = HtmlDocument::from_html(
            html,
            DocumentConfig {
                viewport: Some(Viewport::new(width, height, 1.0, ColorScheme::Dark)),
                net_provider: self.resources.clone().map(|r| Arc::new(Lookup(r)) as Arc<dyn NetProvider>),
                ..Default::default()
            },
        );
        // Images were answered while parsing; take them in before layout.
        doc.as_mut().handle_messages();
        doc.as_mut().resolve(0.0);

        let rgba = render_to_buffer::<VelloCpuImageRenderer, _>(
            |scene| {
                // Themes that don't paint a background still get a defined (black) one.
                scene.fill(
                    Fill::NonZero,
                    Default::default(),
                    Color::BLACK,
                    Default::default(),
                    &Rect::new(0.0, 0.0, width as f64, height as f64),
                    AntiAliasing::Enabled,
                );
                paint_scene(scene, doc.as_mut(), 1.0, width, height, 0, 0);
            },
            width,
            height,
        );
        Ok(Frame::from_rgba(width, height, &rgba))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(f: &Frame, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * f.width + x) * 3) as usize;
        [f.rgb[i], f.rgb[i + 1], f.rgb[i + 2]]
    }

    #[test]
    fn renders_simple_layout() {
        let html = r#"<html><body style="margin:0;background:#102030">
            <div style="position:absolute;left:10px;top:20px;width:30px;height:40px;background:#ff0000"></div>
        </body></html>"#;
        let f = BlitzRenderer::new().render(html, 100, 80).unwrap();
        assert_eq!((f.width, f.height), (100, 80));
        assert_eq!(pixel(&f, 25, 40), [255, 0, 0], "inside the red box");
        assert_eq!(pixel(&f, 80, 70), [0x10, 0x20, 0x30], "page background");
    }

    #[test]
    fn loads_images_from_resources() {
        struct One(Bytes);
        impl Resources for One {
            fn get(&self, url: &str) -> Option<Bytes> {
                (url == "lh-media://red").then(|| self.0.clone())
            }
        }
        let mut png = Vec::new();
        image::RgbImage::from_pixel(4, 4, image::Rgb([255, 0, 0]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let html = r#"<html><body style="margin:0;background:#000">
            <img src="lh-media://red" style="display:block;width:40px;height:40px;object-fit:cover">
            <img src="lh-media://missing" style="display:block;width:40px;height:40px">
        </body></html>"#;
        let f = BlitzRenderer::with_resources(Arc::new(One(Bytes::from(png)))).render(html, 100, 100).unwrap();
        assert_eq!(pixel(&f, 20, 20), [255, 0, 0], "the image, scaled up");
        assert_eq!(pixel(&f, 20, 60), [0, 0, 0], "a missing image draws nothing");
    }

    #[test]
    fn honours_css_custom_properties_in_calc() {
        // The theme contract relies on this: --x-value injected by the theme binder.
        let html = r#"<html><head><style>:root{--v:50}</style></head>
            <body style="margin:0;background:#000">
            <div style="height:10px;width:calc(var(--v) * 1%);background:#00ff00"></div>
        </body></html>"#;
        let f = BlitzRenderer::new().render(html, 200, 20).unwrap();
        assert_eq!(pixel(&f, 90, 5), [0, 255, 0], "inside the 50% bar");
        assert_eq!(pixel(&f, 110, 5), [0, 0, 0], "past the 50% bar");
    }
}
