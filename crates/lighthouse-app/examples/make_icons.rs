//! Regenerates the icons in `assets/icon` from `assets/icon/lighthouse.svg`:
//!
//!     cargo run -p lighthouse-app --example make_icons
//!
//! - `tray-dark.png` / `tray-light.png`: the tray icon, a filled silhouette (outline lines are
//!   too thin at 16-22 px), in black (light taskbars, and macOS, which recolours it as a
//!   template image) and white (dark taskbars). Square, transparent.
//! - `app-*.png` and `app.ico`: the app icon (installer, window, Finder, Start menu): the
//!   white silhouette on an orange rounded square.

use image::{ImageBuffer, Rgba, RgbaImage, imageops};
use resvg::{tiny_skia, usvg};
use std::path::Path;

const ORANGE: [u8; 4] = [0xff, 0x8c, 0x1a, 0xff];

fn main() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/icon");
    let svg = std::fs::read_to_string(dir.join("lighthouse.svg")).expect("lighthouse.svg");

    for (name, colour) in [("tray-dark.png", "black"), ("tray-light.png", "white")] {
        let icon = square(&silhouette(&svg, colour, 64), 64, 0.0);
        icon.save(dir.join(name)).unwrap();
    }

    let mut ico = Vec::new();
    for size in [16u32, 24, 32, 48, 64, 128, 256, 512, 1024] {
        let icon = app_icon(&svg, size);
        if [32, 128, 256, 512, 1024].contains(&size) {
            // 1024 px is 512 px at Retina density to macOS, marked by "@2x".
            let name = if size == 1024 { "app-512@2x.png".to_string() } else { format!("app-{size}.png") };
            icon.save(dir.join(name)).unwrap();
        }
        if size <= 256 {
            ico.push(icon);
        }
    }
    let frames: Vec<_> = ico
        .iter()
        .map(|i| image::codecs::ico::IcoFrame::as_png(i.as_raw(), i.width(), i.height(), image::ExtendedColorType::Rgba8).unwrap())
        .collect();
    let file = std::fs::File::create(dir.join("app.ico")).unwrap();
    image::codecs::ico::IcoEncoder::new(file).encode_images(&frames).unwrap();
    println!("icons written to {}", dir.display());
}

/// The drawing filled with `colour`, `height` pixels tall.
fn silhouette(svg: &str, colour: &str, height: u32) -> RgbaImage {
    let svg = svg
        .replace("fill:none", &format!("fill:{colour}"))
        .replace("stroke:black", &format!("stroke:{colour}"));
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).expect("valid SVG");
    let scale = height as f32 / tree.size().height();
    let width = (tree.size().width() * scale).ceil() as u32;
    let mut pixmap = tiny_skia::Pixmap::new(width, height).unwrap();
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    // tiny-skia is premultiplied; image wants straight alpha.
    let mut img = RgbaImage::new(width, height);
    for (p, c) in img.pixels_mut().zip(pixmap.pixels()) {
        let c = c.demultiply();
        *p = Rgba([c.red(), c.green(), c.blue(), c.alpha()]);
    }
    img
}

/// `img` centred on a transparent `size` square, leaving `margin` (a fraction) on each side.
fn square(img: &RgbaImage, size: u32, margin: f32) -> RgbaImage {
    let inner = (size as f32 * (1.0 - 2.0 * margin)).round() as u32;
    let scale = inner as f32 / img.width().max(img.height()) as f32;
    let (w, h) = ((img.width() as f32 * scale).round() as u32, (img.height() as f32 * scale).round() as u32);
    let fitted = imageops::resize(img, w.max(1), h.max(1), imageops::FilterType::Lanczos3);
    let mut out = ImageBuffer::from_pixel(size, size, Rgba([0, 0, 0, 0]));
    imageops::overlay(&mut out, &fitted, ((size - w) / 2) as i64, ((size - h) / 2) as i64);
    out
}

fn app_icon(svg: &str, size: u32) -> RgbaImage {
    // Render big and scale down, so small sizes are cleanly antialiased.
    let art = silhouette(svg, "white", 1024);
    let mut out = rounded_square(size);
    let art = square(&art, size, 0.16);
    imageops::overlay(&mut out, &art, 0, 0);
    out
}

fn rounded_square(size: u32) -> RgbaImage {
    let r = size as f32 * 0.22;
    let s = size as f32;
    ImageBuffer::from_fn(size, size, |x, y| {
        // Distance outside the rounded rectangle, sampled at the pixel centre, for a soft edge.
        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
        let dx = (r - px).max(px - (s - r)).max(0.0);
        let dy = (r - py).max(py - (s - r)).max(0.0);
        let outside = (dx * dx + dy * dy).sqrt() - r;
        let a = (0.5 - outside).clamp(0.0, 1.0);
        Rgba([ORANGE[0], ORANGE[1], ORANGE[2], (a * 255.0) as u8])
    })
}
