//! Renderer spike, CEF edition (Windows).
//!
//! Loads spikes/renderer/theme/index.html into a windowless (offscreen) CEF browser at
//! 800x480, then drives each frame through the page's own JavaScript (`setState`), the way
//! a JS-capable theme would work. For each frame it measures the time from the JS call
//! until CEF delivers the repainted pixels, plus JPEG encoding and the optional device send.
//!
//! Usage: renderer-cef-spike [--frames N] [--quality Q] [--device]
//!
//! CEF re-launches this same executable for its renderer/GPU/utility subprocesses;
//! `execute_process` below handles that.
//!
//! Needs the CEF runtime (libcef.dll and friends) on PATH; see README.md.

use cef::{args::Args, *};
use image::codecs::jpeg::JpegEncoder;
use image::{ImageBuffer, Rgb, Rgba};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const W: i32 = 800;
const H: i32 = 480;

// ---------- state shared with CEF callbacks ----------

#[derive(Clone, Default)]
struct Shared {
    /// Latest painted frame, BGRA, W*H*4 bytes.
    pixels: Arc<Mutex<Vec<u8>>>,
    /// Incremented on every on_paint.
    paints: Arc<AtomicU64>,
}

#[derive(Clone)]
struct Osr {
    shared: Shared,
}

wrap_render_handler! {
    struct RenderHandlerBuilder {
        osr: Osr,
    }

    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            if let Some(rect) = rect {
                rect.x = 0;
                rect.y = 0;
                rect.width = W;
                rect.height = H;
            }
        }

        fn screen_info(
            &self,
            _browser: Option<&mut Browser>,
            screen_info: Option<&mut ScreenInfo>,
        ) -> ::std::os::raw::c_int {
            if let Some(info) = screen_info {
                info.device_scale_factor = 1.0;
                return true as _;
            }
            false as _
        }

        fn on_paint(
            &self,
            _browser: Option<&mut Browser>,
            _type_: PaintElementType,
            _dirty_rects: Option<&[Rect]>,
            buffer: *const u8,
            width: ::std::os::raw::c_int,
            height: ::std::os::raw::c_int,
        ) {
            if buffer.is_null() || width != W || height != H {
                return;
            }
            let len = (width * height * 4) as usize;
            let src = unsafe { std::slice::from_raw_parts(buffer, len) };
            let mut px = self.osr.shared.pixels.lock().unwrap();
            px.clear();
            px.extend_from_slice(src);
            self.osr.shared.paints.fetch_add(1, Ordering::SeqCst);
        }
    }
}

wrap_client! {
    struct ClientBuilder {
        render_handler: RenderHandler,
    }

    impl Client {
        fn render_handler(&self) -> Option<cef::RenderHandler> {
            Some(self.render_handler.clone())
        }
    }
}

#[derive(Clone)]
struct SpikeApp;

wrap_app! {
    struct AppBuilder {
        app: SpikeApp,
    }

    impl App {
        fn on_before_command_line_processing(
            &self,
            _process_type: Option<&cef::CefStringUtf16>,
            command_line: Option<&mut cef::CommandLine>,
        ) {
            let Some(cl) = command_line else { return };
            cl.append_switch(Some(&"no-startup-window".into()));
            cl.append_switch(Some(&"noerrdialogs".into()));
            cl.append_switch(Some(&"mute-audio".into()));
            // Let file:// pages load their own relative assets (fonts, images).
            cl.append_switch(Some(&"allow-file-access-from-files".into()));
        }
    }
}

// ---------- test state (same animation as the Blitz spike) ----------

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

fn state_js(n: u32) -> String {
    let (v, m) = state(n);
    format!(
        "setState({{v1:{},v2:{},v3:{},v4:{},m1:{},m2:{},m3:{},m4:{},frame:{}}})",
        v[0], v[1], v[2], v[3], m[0], m[1], m[2], m[3], n
    )
}

// ---------- helpers ----------

fn bgra_to_rgb(bgra: &[u8]) -> ImageBuffer<Rgb<u8>, Vec<u8>> {
    ImageBuffer::from_fn(W as u32, H as u32, |x, y| {
        let i = ((y * W as u32 + x) * 4) as usize;
        Rgb([bgra[i + 2], bgra[i + 1], bgra[i]])
    })
}

fn save_png(bgra: &[u8], path: PathBuf) {
    let img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_fn(W as u32, H as u32, |x, y| {
        let i = ((y * W as u32 + x) * 4) as usize;
        Rgba([bgra[i + 2], bgra[i + 1], bgra[i], 255])
    });
    img.save(path).unwrap();
}

/// Pump CEF until `cond` is true or `timeout` passes. Returns whether cond became true.
fn pump_until(timeout: Duration, mut cond: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + timeout;
    while Instant::now() < end {
        do_message_loop_work();
        if cond() {
            return true;
        }
        std::thread::sleep(Duration::from_micros(500));
    }
    cond()
}

/// Total memory of this process and its CEF subprocesses (same executable name).
fn cef_memory_mb() -> (usize, f64) {
    use sysinfo::{ProcessesToUpdate, System};
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    let me = std::env::current_exe().unwrap();
    let name = me.file_name().unwrap().to_owned();
    let procs: Vec<_> = sys.processes().values().filter(|p| p.name() == name.as_os_str()).collect();
    let bytes: u64 = procs.iter().map(|p| p.memory()).sum();
    (procs.len(), bytes as f64 / 1024.0 / 1024.0)
}

// ---------- main ----------

fn main() -> std::process::ExitCode {
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);

    let args = Args::new();
    let cmd = args.as_cmd_line().unwrap();
    let is_browser_process = cmd.has_switch(Some(&CefString::from("type"))) != 1;

    let mut app = AppBuilder::new(SpikeApp);
    let ret = execute_process(Some(args.as_main_args()), Some(&mut app), std::ptr::null_mut());
    if !is_browser_process {
        // We are a CEF subprocess (renderer, GPU, utility); it has done its work.
        return (ret.max(0) as u8).into();
    }

    // --- our own arguments ---
    let mut frames = 60u32;
    let mut quality = 80u8;
    let mut use_device = false;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--frames" => frames = it.next().and_then(|v| v.parse().ok()).unwrap_or(60),
            "--quality" => quality = it.next().and_then(|v| v.parse().ok()).unwrap_or(80),
            "--device" => use_device = true,
            _ => {}
        }
    }

    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = stop.clone();
        ctrlc::set_handler(move || stop.store(true, Ordering::SeqCst)).unwrap();
    }

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let out_dir = root.join("out");
    std::fs::create_dir_all(&out_dir).unwrap();
    let template = std::fs::read_to_string(root.join("../theme/index.html")).unwrap();
    let page = out_dir.join("theme-frame0.html");
    std::fs::write(&page, fill_template(&template, 0)).unwrap();
    let url = format!("file:///{}", page.display().to_string().replace('\\', "/"));

    // --- start CEF ---
    let t_start = Instant::now();
    let cache = out_dir.join("cef-cache");
    let settings = Settings {
        windowless_rendering_enabled: true as _,
        external_message_pump: true as _,
        no_sandbox: true as _,
        root_cache_path: CefString::from(cache.to_string_lossy().as_ref()),
        log_severity: LogSeverity::WARNING,
        ..Default::default()
    };
    assert_eq!(
        initialize(Some(args.as_main_args()), Some(&settings), Some(&mut app), std::ptr::null_mut()),
        1,
        "CEF failed to initialize"
    );

    let shared = Shared::default();
    let window_info = WindowInfo {
        windowless_rendering_enabled: true as _,
        ..Default::default()
    };
    let browser_settings = BrowserSettings {
        windowless_frame_rate: 60,
        ..Default::default()
    };
    let mut client = ClientBuilder::new(RenderHandlerBuilder::new(Osr { shared: shared.clone() }));

    // The browser context finishes initialising on the message loop; retry until it's ready.
    let mut browser = None;
    pump_until(Duration::from_secs(10), || {
        browser = browser_host_create_browser_sync(
            Some(&window_info),
            Some(&mut client),
            Some(&url.as_str().into()),
            Some(&browser_settings),
            None,
            None,
        );
        browser.is_some()
    });
    let browser = browser.expect("could not create CEF browser");

    let painted = pump_until(Duration::from_secs(15), || shared.paints.load(Ordering::SeqCst) > 0);
    assert!(painted, "no frame painted within 15s");
    // Let the first layout settle (fonts etc.) and take the stable first frame.
    pump_until(Duration::from_millis(300), || false);
    let startup = t_start.elapsed();
    let (nprocs, mem) = cef_memory_mb();
    println!("startup to first paint: {startup:?}");
    println!("memory after load: {mem:.0} MB across {nprocs} processes");

    save_png(&shared.pixels.lock().unwrap(), out_dir.join("cef-frame-0.png"));

    let device = if use_device { device::open() } else { None };
    let frame = browser.main_frame().expect("no main frame");

    // --- frame loop ---
    let (mut t_js_paint, mut t_encode, mut t_send) = (Duration::ZERO, Duration::ZERO, Duration::ZERO);
    let (mut bytes, mut done, mut missed) = (0usize, 0u32, 0u32);
    let loop_start = Instant::now();

    for n in 1..frames {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let before = shared.paints.load(Ordering::SeqCst);
        let t0 = Instant::now();
        frame.execute_java_script(Some(&state_js(n).as_str().into()), Some(&"".into()), 0);
        let ok = pump_until(Duration::from_millis(500), || shared.paints.load(Ordering::SeqCst) > before);
        let t1 = Instant::now();
        if !ok {
            missed += 1;
            continue;
        }

        let bgra = shared.pixels.lock().unwrap().clone();
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, quality).encode_image(&bgra_to_rgb(&bgra)).unwrap();
        let t2 = Instant::now();

        if n == frames / 2 {
            save_png(&bgra, out_dir.join(format!("cef-frame-{n}.png")));
        }

        bytes += jpeg.len();
        if let Some(dev) = &device {
            device::send(dev, jpeg);
        }
        let t3 = Instant::now();

        t_js_paint += t1 - t0;
        t_encode += t2 - t1;
        t_send += t3 - t2;
        done += 1;
    }
    let wall = loop_start.elapsed();

    if done > 0 {
        println!("averages over {done} frames ({missed} without a repaint):");
        println!("  js -> paint  {:?}", t_js_paint / done);
        println!("  encode       {:?}", t_encode / done);
        println!("  send         {:?}{}", t_send / done, if device.is_some() { "" } else { " (no device)" });
        println!("  jpeg avg {} bytes", bytes / done as usize);
        println!("  wall clock {:?} (~{:.1} fps end to end)", wall, done as f64 / wall.as_secs_f64());
    }
    let (nprocs, mem) = cef_memory_mb();
    println!("memory after run: {mem:.0} MB across {nprocs} processes");
    println!("sample frames written to {}", out_dir.display());

    // --- shut down ---
    if let Some(dev) = device {
        device::close(dev);
    }
    if let Some(host) = browser.host() {
        host.close_browser(1);
    }
    pump_until(Duration::from_millis(500), || false);
    drop(frame);
    drop(browser);
    shutdown();
    0.into()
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
