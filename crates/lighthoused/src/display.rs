//! The frame loop: owns the renderer on its own thread, renders the latest state whenever it
//! changes, and sends only the changed regions to the device.
//!
//! State arrives on a `watch` channel, so a burst of knob events coalesces: the loop always
//! renders the newest state and never queues stale frames. Each device send completes before
//! the next begins (the device's own backpressure).

use lighthouse_core::device::Controller;
use lighthouse_core::frame::{DiffSettings, Frame, Rect, Update, plan_update};
use lighthouse_core::render::Renderer;
use lighthouse_core::theme::{State, Theme};
use lighthouse_render_blitz::BlitzRenderer;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use tokio::sync::watch;
use tracing::{debug, error, info, warn};

pub struct Settings {
    pub diff: DiffSettings,
    /// Receives every rendered frame, for the settings UI's live preview.
    pub shared: Arc<crate::app::Shared>,
}

/// Runs until the state sender is dropped, finishing any in-flight send first.
pub fn spawn<C: Controller>(
    dev: Arc<C>,
    mut states: watch::Receiver<State>,
    rt: Handle,
    settings: Settings,
) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name("display".into())
        .spawn(move || {
            // Images come from the media players (media cards' current frames).
            let mut renderer = BlitzRenderer::with_resources(settings.shared.media.clone());
            let (width, height) = dev.display_size();
            let mut shown: Option<Frame> = None;
            let mut warned_missing = false;
            let mut stats = Stats::default();
            let mut last_quality = 0u8;

            let mut theme: Option<Arc<Theme>> = None;
            states.mark_changed(); // draw the initial state immediately
            while rt.block_on(states.changed()).is_ok() {
                let state = states.borrow_and_update().clone();
                let t0 = Instant::now();

                // The theme can be switched by a config save: redraw all of it then.
                let current = settings.shared.theme.read().unwrap().clone();
                if !theme.as_ref().is_some_and(|t| Arc::ptr_eq(t, &current)) {
                    theme = Some(current.clone());
                    shown = None;
                    warned_missing = false;
                }
                let theme = current;

                let bound = theme.bind(&state);
                if !bound.missing.is_empty() && !warned_missing {
                    warn!("theme uses state the app doesn't provide: {:?}", bound.missing);
                    warned_missing = true;
                }
                let frame = match renderer.render(&bound.html, width, height) {
                    Ok(f) => f,
                    Err(e) => {
                        error!("render failed: {e:#}");
                        continue;
                    }
                };
                let t1 = Instant::now();
                *settings.shared.frame.lock().unwrap() = Some(Arc::new(frame.clone()));

                // Screen turned off: keep rendering for the preview, but don't send (drawing
                // would turn the screen back on), and redraw fully once it's back.
                if !settings.shared.screen_on.load(std::sync::atomic::Ordering::Relaxed) {
                    shown = None;
                    continue;
                }
                // A new picture quality applies to the whole screen at once.
                let quality = settings.shared.quality.load(std::sync::atomic::Ordering::Relaxed);
                if quality != last_quality {
                    shown = None;
                    last_quality = quality;
                }

                let update = plan_update(shown.as_ref(), &frame, settings.diff);
                let areas = match &update {
                    Update::Nothing => Vec::new(),
                    Update::Full => vec![frame.full_rect()],
                    Update::Regions(r) => r.clone(),
                };

                let mut ok = true;
                for area in &areas {
                    let sent = frame
                        .encode_jpeg(*area, quality)
                        .and_then(|jpeg| rt.block_on(dev.draw_jpeg(*area, jpeg)));
                    if let Err(e) = sent {
                        error!("sending {area:?} failed: {e:#}");
                        ok = false;
                        break;
                    }
                }
                let t2 = Instant::now();

                // If a send failed we no longer know what the screen shows: redraw fully next time.
                shown = if ok { Some(frame) } else { None };
                stats.record(&update, &areas, t1 - t0, t2 - t1);
                debug!(
                    "frame: {} in {:?} render + {:?} send",
                    describe(&update, &areas),
                    t1 - t0,
                    t2 - t1
                );
            }
            info!("display loop stopped ({})", stats.summary());
        })
        .expect("spawn display thread")
}

fn describe(update: &Update, areas: &[Rect]) -> String {
    match update {
        Update::Nothing => "no change".into(),
        Update::Full => "full frame".into(),
        Update::Regions(_) => {
            let px: u32 = areas.iter().map(Rect::area).sum();
            format!("{} region(s), {} px", areas.len(), px)
        }
    }
}

#[derive(Default)]
struct Stats {
    frames: u32,
    full: u32,
    partial: u32,
    render: Duration,
    send: Duration,
}

impl Stats {
    fn record(&mut self, update: &Update, _areas: &[Rect], render: Duration, send: Duration) {
        self.frames += 1;
        match update {
            Update::Full => self.full += 1,
            Update::Regions(_) => self.partial += 1,
            Update::Nothing => {}
        }
        self.render += render;
        self.send += send;
    }

    fn summary(&self) -> String {
        if self.frames == 0 {
            return "no frames".into();
        }
        format!(
            "{} frames: {} full, {} partial; avg render {:?}, avg send {:?}",
            self.frames,
            self.full,
            self.partial,
            self.render / self.frames,
            self.send / self.frames
        )
    }
}
