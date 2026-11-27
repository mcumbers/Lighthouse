//! Device spike for the BEACN Mix Create.
//!
//! Proves three things:
//!   1. the device can be enumerated and opened through beacn-lib on this OS,
//!   2. knob and button events can be read,
//!   3. a JPEG can be pushed to the 800x480 screen (full frame, plus small partial updates).
//!
//! Usage: device-spike [--seconds N] [--quality Q] [--image path.jpg] [--bench N]
//!
//! Ctrl+C exits cleanly. beacn-lib warns that killing the process while an image is
//! mid-send can lock the firmware until a power cycle, so never kill this process hard.

use beacn_lib::MaybeFuture;
use beacn_lib::controller::messages::Message;
use beacn_lib::controller::{
    BeacnControlDevice, ButtonLighting, ButtonState, Buttons, Dials, Interactions,
    open_control_device,
};
use beacn_lib::manager::get_beacn_mix_create_device;
use beacn_lib::types::RGBA;
use image::codecs::jpeg::JpegEncoder;
use image::{ImageBuffer, Rgb, RgbImage};
use log::{error, info, warn};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const W: u32 = 800;
const H: u32 = 480;

// Layout of the four dial meters drawn on screen, one per column.
const METER_W: u32 = 120;
const METER_H: u32 = 300;
const METER_Y: u32 = 120;

struct Args {
    seconds: u64,
    quality: u8,
    image: Option<String>,
    bench: u32,
}

fn parse_args() -> Args {
    let mut args = Args { seconds: 60, quality: 80, image: None, bench: 0 };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--seconds" => args.seconds = it.next().and_then(|v| v.parse().ok()).unwrap_or(60),
            "--quality" => args.quality = it.next().and_then(|v| v.parse().ok()).unwrap_or(80),
            "--image" => args.image = it.next(),
            "--bench" => args.bench = it.next().and_then(|v| v.parse().ok()).unwrap_or(10),
            other => warn!("Ignoring unknown argument {other}"),
        }
    }
    args
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args = parse_args();

    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = stop.clone();
        ctrlc::set_handler(move || {
            info!("Ctrl+C received, finishing the current transfer and shutting down...");
            stop.store(true, Ordering::SeqCst);
        })
        .expect("failed to install Ctrl+C handler");
    }

    // --- 1. Enumerate -------------------------------------------------------------------
    let devices = get_beacn_mix_create_device().wait();
    info!("Found {} Mix Create device(s)", devices.len());
    for d in &devices {
        info!("  {:?}", d);
    }
    let Some(location) = devices.into_iter().next() else {
        error!("No BEACN Mix Create found. Is it plugged in, and is interface 0 bound to WinUSB?");
        std::process::exit(1);
    };

    // --- 1b. Open -----------------------------------------------------------------------
    let (input_tx, input_rx) = flume::unbounded();
    let (health_tx, health_rx) = flume::unbounded();
    let t = Instant::now();
    let dev = match open_control_device(location, Some(input_tx), health_tx).wait() {
        Ok(d) => d,
        Err(e) => {
            error!("Failed to open device: {e:?}");
            error!("If the official BEACN App is running it may hold the interface; try closing it.");
            std::process::exit(2);
        }
    };
    info!(
        "Opened Mix Create in {:?}: serial={} firmware={} display={:?}",
        t.elapsed(),
        dev.get_serial(),
        dev.get_version(),
        dev.get_display_size()
    );

    // --- 3. Push a full-screen JPEG -----------------------------------------------------
    let jpeg = match &args.image {
        Some(path) => load_jpeg(path, args.quality),
        None => encode(&background(), args.quality),
    };
    send_image(&dev, 0, 0, jpeg.clone(), "full frame");

    // Optional: measure sustained full-frame throughput (alternating two frames so the
    // device can't skip identical data).
    if args.bench > 0 {
        let alt = encode(&image::imageops::flip_horizontal(&background()), args.quality);
        let t = Instant::now();
        for n in 0..args.bench {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let frame = if n % 2 == 0 { alt.clone() } else { jpeg.clone() };
            send_image(&dev, 0, 0, frame, "bench frame");
        }
        let per = t.elapsed() / args.bench;
        info!("Bench: {} full frames, {:?} per frame (~{:.1} fps)", args.bench, per, 1.0 / per.as_secs_f64());
    }

    let mut dial_values = [50i32; 4];
    for (i, v) in dial_values.iter().enumerate() {
        send_image(&dev, meter_x(i), METER_Y, encode(&meter(*v, i), args.quality), "meter");
    }

    // --- 2. Read input events -----------------------------------------------------------
    info!(
        "Listening for {}s. Turn the knobs and press the buttons. Ctrl+C to quit.",
        args.seconds
    );
    let deadline = Instant::now() + Duration::from_secs(args.seconds);
    let mut last_keepalive = Instant::now();
    let mut events = 0u32;

    while !stop.load(Ordering::SeqCst) && Instant::now() < deadline {
        if last_keepalive.elapsed() >= Duration::from_secs(1) {
            let _ = dev.handle_message(Message::KeepAlive).wait();
            last_keepalive = Instant::now();
        }

        if health_rx.try_recv().is_ok() {
            error!("Device handler thread exited (device unplugged or USB error).");
            break;
        }

        let event = match input_rx.recv_timeout(Duration::from_millis(100)) {
            Ok(ev) => ev,
            Err(flume::RecvTimeoutError::Timeout) => continue,
            Err(flume::RecvTimeoutError::Disconnected) => {
                error!("Input channel closed.");
                break;
            }
        };
        events += 1;
        info!("event: {event:?}");

        match event {
            Interactions::DialChanged(dial, delta) => {
                let i = dial_index(dial);
                dial_values[i] = (dial_values[i] + delta as i32).clamp(0, 100);
                let img = encode(&meter(dial_values[i], i), args.quality);
                send_image(&dev, meter_x(i), METER_Y, img, "meter");
            }
            Interactions::ButtonPress(button, state) => {
                if let Some(light) = light_for(button) {
                    let colour = match state {
                        ButtonState::Press => RGBA::from([255, 140, 0, 255]),
                        ButtonState::Release => RGBA::from([0, 0, 0, 255]),
                    };
                    let _ = dev.handle_message(Message::ButtonColour(light, colour)).wait();
                }
            }
        }
    }

    info!("Received {events} input events. Disabling device and exiting.");
    if let Err(e) = dev.handle_message(Message::Enabled(false)).wait() {
        warn!("Failed to disable device cleanly: {e:?}");
    }
    // Dropping the handle tells the control thread to stop; give it a moment to close USB.
    drop(dev);
    std::thread::sleep(Duration::from_millis(600));
}

fn send_image(dev: &Arc<Box<dyn BeacnControlDevice>>, x: u32, y: u32, jpeg: Vec<u8>, what: &str) {
    let len = jpeg.len();
    let t = Instant::now();
    match dev.handle_message(Message::Image(x, y, Arc::new(jpeg))).wait() {
        Ok(_) => info!("Sent {what} at ({x},{y}): {len} bytes in {:?}", t.elapsed()),
        Err(e) => error!("Failed to send {what}: {e:?}"),
    }
}

fn encode(img: &RgbImage, quality: u8) -> Vec<u8> {
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, quality)
        .encode_image(img)
        .expect("JPEG encode failed");
    out
}

/// Load an arbitrary image file, fit it to 800x480, and re-encode as baseline JPEG.
fn load_jpeg(path: &str, quality: u8) -> Vec<u8> {
    let img = image::open(path).unwrap_or_else(|e| panic!("failed to open {path}: {e}"));
    let img = img.resize_to_fill(W, H, image::imageops::FilterType::Triangle).to_rgb8();
    encode(&img, quality)
}

/// A recognisable test card: dark gradient, coloured corner markers, a header bar.
fn background() -> RgbImage {
    ImageBuffer::from_fn(W, H, |x, y| {
        let corner = 40;
        let in_corner = |cx: bool, cy: bool| {
            (if cx { x < corner } else { x >= W - corner })
                && (if cy { y < corner } else { y >= H - corner })
        };
        if in_corner(true, true) {
            Rgb([255, 0, 0]) // top-left red
        } else if in_corner(false, true) {
            Rgb([0, 255, 0]) // top-right green
        } else if in_corner(true, false) {
            Rgb([0, 0, 255]) // bottom-left blue
        } else if in_corner(false, false) {
            Rgb([255, 255, 255]) // bottom-right white
        } else if (50..90).contains(&y) {
            Rgb([255, 140, 0]) // header bar
        } else {
            let r = (x * 60 / W) as u8;
            let b = (y * 90 / H) as u8 + 20;
            Rgb([r, 10, b])
        }
    })
}

/// A vertical level meter for one dial, value 0..=100.
fn meter(value: i32, dial: usize) -> RgbImage {
    let palette = [[0, 200, 255], [120, 255, 120], [255, 200, 0], [255, 80, 160]];
    let fill_from = METER_H - (value as u32 * METER_H / 100);
    ImageBuffer::from_fn(METER_W, METER_H, |x, y| {
        let border = x < 3 || x >= METER_W - 3 || y < 3 || y >= METER_H - 3;
        if border {
            Rgb([200, 200, 200])
        } else if y >= fill_from {
            Rgb(palette[dial])
        } else {
            Rgb([25, 25, 35])
        }
    })
}

fn meter_x(dial: usize) -> u32 {
    // Four equal columns, meter centred in each.
    let col = W / 4;
    dial as u32 * col + (col - METER_W) / 2
}

fn dial_index(d: Dials) -> usize {
    match d {
        Dials::Dial1 => 0,
        Dials::Dial2 => 1,
        Dials::Dial3 => 2,
        Dials::Dial4 => 3,
    }
}

fn light_for(b: Buttons) -> Option<ButtonLighting> {
    Some(match b {
        Buttons::Dial1 => ButtonLighting::Dial1,
        Buttons::Dial2 => ButtonLighting::Dial2,
        Buttons::Dial3 => ButtonLighting::Dial3,
        Buttons::Dial4 => ButtonLighting::Dial4,
        Buttons::PageLeft => ButtonLighting::Left,
        Buttons::PageRight => ButtonLighting::Right,
        Buttons::AudienceMix => ButtonLighting::Mix,
        _ => return None,
    })
}
