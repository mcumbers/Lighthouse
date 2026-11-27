//! Renderer spike, Blitz edition.
//!
//! Renders spikes/renderer/theme/index.html at 800x480 with Blitz's CPU painter, animating
//! the knob values every frame, and reports per-stage timings. Optionally pushes each frame
//! to a connected Mix Create.
//!
//! Usage: renderer-blitz-spike [--frames N] [--quality Q] [--device] [--theme file.html]
//!
//! Blitz has no JavaScript here, so every frame re-substitutes the template and re-parses
//! the whole document. That is the worst case for a declarative theme; DOM patching would
//! be cheaper and can come later.

use anyrender::{AntiAliasing, PaintScene as _, render_to_buffer};
use anyrender_vello_cpu::VelloCpuImageRenderer;
use blitz_dom::DocumentConfig;
use blitz_html::HtmlDocument;
use blitz_paint::paint_scene;
use blitz_traits::shell::{ColorScheme, Viewport};
use image::codecs::jpeg::JpegEncoder;
use image::{ImageBuffer, Rgb, Rgba};
use peniko::kurbo::Rect;
use peniko::{Color, Fill};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const W: u32 = 800;
const H: u32 = 480;

struct Args {
    theme: Option<String>,
    frames: u32,
    quality: u8,
    device: bool,
}

fn parse_args() -> Args {
    let mut a = Args { theme: None, frames: 60, quality: 80, device: false };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--frames" => a.frames = it.next().and_then(|v| v.parse().ok()).unwrap_or(60),
            "--quality" => a.quality = it.next().and_then(|v| v.parse().ok()).unwrap_or(80),
            "--device" => a.device = true,
            "--theme" => a.theme = it.next(),
            other => eprintln!("Ignoring unknown argument {other}"),
        }
    }
    a
}

/// Knob state for frame n: four values sweeping at different speeds, mutes toggling.
fn state(n: u32) -> ([u32; 4], [bool; 4]) {
    let t = n as f32 * 0.15;
    let v = [
        ((t.sin() * 0.5 + 0.5) * 100.0) as u32,
        (((t * 0.7).sin() * 0.5 + 0.5) * 100.0) as u32,
        (((t * 1.3 + 1.0).sin() * 0.5 + 0.5) * 100.0) as u32,
        (n * 3 % 101),
    ];
    let m = [false, (n / 20) % 2 == 1, false, (n / 35) % 2 == 1];
    (v, m)
}

fn fill_template(template: &str, n: u32) -> String {
    let (v, m) = state(n);
    let css = format!(
        ":root {{ --v1: {}; --v2: {}; --v3: {}; --v4: {}; }}",
        v[0], v[1], v[2], v[3]
    );
    let mut s = template.replace("{{state_css}}", &css).replace("{{frame}}", &n.to_string());
    for i in 0..4 {
        s = s.replace(&format!("{{{{v{}}}}}", i + 1), &v[i].to_string());
        s = s.replace(&format!("{{{{m{}}}}}", i + 1), if m[i] { "muted" } else { "" });
    }
    s
}

#[derive(Default)]
struct Totals {
    parse: Duration,
    layout: Duration,
    paint: Duration,
    encode: Duration,
    send: Duration,
    bytes: usize,
}

fn main() {
    let args = parse_args();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let theme_path = args.theme.as_ref().map(PathBuf::from).unwrap_or_else(|| root.join("../theme/index.html"));
    let template = std::fs::read_to_string(&theme_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", theme_path.display()));
    let out_dir = root.join("out");
    std::fs::create_dir_all(&out_dir).unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = stop.clone();
        ctrlc::set_handler(move || stop.store(true, Ordering::SeqCst)).unwrap();
    }

    let device = if args.device { device::open() } else { None };

    let mut t = Totals::default();
    let started = Instant::now();
    let mut done = 0;

    for n in 0..args.frames {
        if stop.load(Ordering::SeqCst) {
            break;
        }

        // 1. Parse
        let t0 = Instant::now();
        let html = fill_template(&template, n);
        let mut doc = HtmlDocument::from_html(
            &html,
            DocumentConfig {
                viewport: Some(Viewport::new(W, H, 1.0, ColorScheme::Dark)),
                ..Default::default()
            },
        );
        let t1 = Instant::now();

        // 2. Style + layout
        doc.as_mut().resolve(0.0);
        let t2 = Instant::now();

        // 3. Paint to RGBA
        let rgba = render_to_buffer::<VelloCpuImageRenderer, _>(
            |scene| {
                scene.fill(
                    Fill::NonZero,
                    Default::default(),
                    Color::BLACK,
                    Default::default(),
                    &Rect::new(0.0, 0.0, W as f64, H as f64),
                    AntiAliasing::Enabled,
                );
                paint_scene(scene, doc.as_mut(), 1.0, W, H, 0, 0);
            },
            W,
            H,
        );
        let t3 = Instant::now();

        // 4. RGBA -> RGB -> JPEG
        let rgb: ImageBuffer<Rgb<u8>, Vec<u8>> =
            ImageBuffer::from_fn(W, H, |x, y| {
                let i = ((y * W + x) * 4) as usize;
                Rgb([rgba[i], rgba[i + 1], rgba[i + 2]])
            });
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, args.quality).encode_image(&rgb).unwrap();
        let t4 = Instant::now();

        if n == 0 || n == args.frames / 2 {
            let png: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_raw(W, H, rgba).unwrap();
            png.save(out_dir.join(format!("blitz-frame-{n}.png"))).unwrap();
            std::fs::write(out_dir.join(format!("blitz-frame-{n}.jpg")), &jpeg).unwrap();
        }

        // 5. Optional: push to the device
        let bytes = jpeg.len();
        if let Some(dev) = &device {
            device::send(dev, jpeg);
        }
        let t5 = Instant::now();

        if n > 0 {
            // Frame 0 includes one-off costs (font discovery, stylesheet setup); report it apart.
            t.parse += t1 - t0;
            t.layout += t2 - t1;
            t.paint += t3 - t2;
            t.encode += t4 - t3;
            t.send += t5 - t4;
            t.bytes += bytes;
            done += 1;
        } else {
            println!(
                "first frame: parse {:?}, layout {:?}, paint {:?}, encode {:?}, send {:?}, {} bytes",
                t1 - t0, t2 - t1, t3 - t2, t4 - t3, t5 - t4, bytes
            );
        }
    }

    let wall = started.elapsed();
    if done > 0 {
        let avg = |d: Duration| d / done;
        println!("averages over {done} frames (excluding the first):");
        println!("  parse   {:?}", avg(t.parse));
        println!("  layout  {:?}", avg(t.layout));
        println!("  paint   {:?}", avg(t.paint));
        println!("  encode  {:?}", avg(t.encode));
        println!("  send    {:?}{}", avg(t.send), if device.is_some() { "" } else { " (no device)" });
        let render = avg(t.parse + t.layout + t.paint);
        println!("  render total {:?} -> max ~{:.0} fps before encode/send", render, 1.0 / render.as_secs_f64());
        println!("  jpeg avg {} bytes", t.bytes / done as usize);
        println!("  wall clock {:?} for {} frames (~{:.1} fps end to end)", wall, done + 1, (done + 1) as f64 / wall.as_secs_f64());
    }
    println!("sample frames written to {}", out_dir.display());

    if let Some(dev) = device {
        device::close(dev);
    }
}

mod device {
    use beacn_lib::MaybeFuture;
    use beacn_lib::controller::messages::Message;
    use beacn_lib::controller::{BeacnControlDevice, open_control_device};
    use beacn_lib::manager::get_beacn_mix_create_device;
    use std::sync::Arc;
    use std::time::Duration;

    pub type Dev = Arc<Box<dyn BeacnControlDevice>>;

    pub fn open() -> Option<Dev> {
        let location = get_beacn_mix_create_device().wait().into_iter().next()?;
        let (health_tx, _health_rx) = beacn_lib::flume::unbounded();
        match open_control_device(location, None, health_tx).wait() {
            Ok(d) => {
                println!("device: Mix Create opened");
                Some(d)
            }
            Err(e) => {
                eprintln!("device: failed to open ({e:?}); is the BEACN App running?");
                None
            }
        }
    }

    pub fn send(dev: &Dev, jpeg: Vec<u8>) {
        if let Err(e) = dev.handle_message(Message::Image(0, 0, Arc::new(jpeg))).wait() {
            eprintln!("device: send failed: {e:?}");
        }
    }

    pub fn close(dev: Dev) {
        let _ = dev.handle_message(Message::Enabled(false)).wait();
        drop(dev);
        std::thread::sleep(Duration::from_millis(600));
    }
}
