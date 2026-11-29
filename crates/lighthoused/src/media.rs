//! Media cards: pictures, GIFs, videos and YouTube links, playing in a loop.
//!
//! One player task runs per source the config's media cards use. Each keeps the source's
//! current frame (PNG or JPEG bytes) in [`Media`], which the renderer loads as
//! `lh-media://<key>` (see [`lighthouse_actions::cards::media_key`]), and announces every new
//! frame to the host as a published value of the `media` module (`<key>.frame`, plus
//! `<key>.status` for "Loading…" or what went wrong). A changed frame number changes the
//! theme state, which is what makes the screen redraw.
//!
//! - **Pictures** (PNG, JPEG, BMP, WebP) and **animated GIFs, WebPs and PNGs** are decoded
//!   here, once, scaled down to the screen's size; animations play at their own speed, at
//!   most about 15 frames a second.
//! - **Videos** (any other file) need `ffmpeg` on the PATH, which turns them into small JPEG
//!   frames at 12 a second, looping.
//! - **Web addresses** go to ffmpeg too; **YouTube** links first go through `yt-dlp` (also on
//!   the PATH) to find the video's stream.
//!
//! Players keep running while their card is off screen; only the screen skips redrawing.

use lighthouse_actions::ModuleEvent;
use lighthouse_actions::cards::media_key;
use lighthouse_render_blitz::{Bytes, Resources};
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc::UnboundedSender;
use tokio::task::JoinHandle;
use tracing::{info, warn};

/// The module id the players publish under.
pub const MODULE: &str = "media";
/// Frames are scaled down to fit this (the screen, less the padding).
const MAX_W: u32 = 768;
const MAX_H: u32 = 456;
/// Video frames per second, and the fastest an animation is stepped.
const VIDEO_FPS: u32 = 12;
const MIN_STEP: Duration = Duration::from_millis(66);
/// Longest animation kept in memory.
const MAX_FRAMES: usize = 600;

#[derive(Default)]
pub struct Media {
    /// The current frame of each source, by key.
    frames: RwLock<HashMap<String, Bytes>>,
    players: Mutex<HashMap<String, Player>>,
    /// Where announcements go: the current host's event channel.
    tx: Mutex<Option<UnboundedSender<ModuleEvent>>>,
    /// Each source's last announcements, to repeat to a new host.
    published: Mutex<HashMap<String, Json>>,
}

struct Player {
    task: JoinHandle<()>,
}

impl Drop for Player {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Resources for Media {
    fn get(&self, url: &str) -> Option<Bytes> {
        let key = url.strip_prefix("lh-media://")?.trim_end_matches('/');
        self.frames.read().unwrap().get(key).cloned()
    }
}

impl Media {
    /// Play exactly `sources` (starting new ones, stopping ones no longer used), and announce
    /// to `tx` from now on. Called whenever a host starts.
    pub fn set(self: &std::sync::Arc<Self>, sources: Vec<String>, tx: UnboundedSender<ModuleEvent>) {
        *self.tx.lock().unwrap() = Some(tx.clone());
        let wanted: HashMap<String, String> = sources.into_iter().map(|s| (media_key(&s), s)).collect();
        let mut players = self.players.lock().unwrap();
        players.retain(|key, _| wanted.contains_key(key));
        self.frames.write().unwrap().retain(|key, _| wanted.contains_key(key));
        self.published.lock().unwrap().retain(|k, _| wanted.keys().any(|key| k.starts_with(&format!("{key}."))));
        for (key, source) in wanted {
            if players.contains_key(&key) {
                continue;
            }
            info!("media: playing {source}");
            let me = self.clone();
            let k = key.clone();
            let task = tokio::spawn(async move { me.play(k, source).await });
            players.insert(key, Player { task });
        }
        drop(players);
        // Bring the new host up to date.
        let values: BTreeMap<String, Json> = self.published.lock().unwrap().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        if !values.is_empty() {
            let _ = tx.send(ModuleEvent::Data { module: MODULE.into(), values });
        }
    }

    /// Stop every player.
    pub fn stop(&self) {
        self.players.lock().unwrap().clear();
    }

    fn announce(&self, key: &str, field: &str, value: Json) {
        let k = format!("{key}.{field}");
        self.published.lock().unwrap().insert(k.clone(), value.clone());
        if let Some(tx) = self.tx.lock().unwrap().as_ref() {
            let _ = tx.send(ModuleEvent::Data { module: MODULE.into(), values: BTreeMap::from([(k, value)]) });
        }
    }

    fn status(&self, key: &str, text: &str) {
        self.announce(key, "status", json!(text));
    }

    /// Show a new frame.
    fn show(&self, key: &str, frame: Bytes, n: u64) {
        self.frames.write().unwrap().insert(key.to_string(), frame);
        self.announce(key, "frame", json!(n));
    }

    async fn play(self: std::sync::Arc<Self>, key: String, source: String) {
        self.status(&key, "Loading…");
        let source = clean(&source);
        let result = if is_web(&source) {
            self.play_stream(&key, &source).await
        } else if !Path::new(&source).is_file() {
            Err(format!("No such file: {source}"))
        } else if is_picture(&source) {
            match tokio::task::spawn_blocking({
                let source = source.clone();
                move || load_picture(Path::new(&source))
            })
            .await
            {
                Ok(Ok(frames)) => self.play_frames(&key, frames).await,
                Ok(Err(e)) => Err(e),
                Err(e) => Err(format!("loading failed: {e}")),
            }
        } else {
            self.play_stream(&key, &source).await
        };
        if let Err(e) = result {
            warn!("media: {source}: {e}");
            self.status(&key, &e);
        }
    }

    /// Step through decoded frames forever, in time with their delays.
    async fn play_frames(&self, key: &str, frames: Vec<(Bytes, Duration)>) -> Result<(), String> {
        self.status(key, "");
        if frames.len() == 1 {
            self.show(key, frames[0].0.clone(), 1);
            return Ok(());
        }
        let total: Duration = frames.iter().map(|(_, d)| *d).sum();
        let start = Instant::now();
        let mut tick = tokio::time::interval(MIN_STEP);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let (mut shown, mut n) = (usize::MAX, 0u64);
        loop {
            tick.tick().await;
            // The frame that should be up now, by the animation's own clock.
            let mut t = Duration::from_nanos((start.elapsed().as_nanos() % total.as_nanos().max(1)) as u64);
            let mut i = 0;
            while i + 1 < frames.len() && t >= frames[i].1 {
                t -= frames[i].1;
                i += 1;
            }
            if i != shown {
                shown = i;
                n += 1;
                self.show(key, frames[i].0.clone(), n);
            }
        }
    }

    /// Run a video or web address through ffmpeg (YouTube through yt-dlp first), again and
    /// again. A file loops inside ffmpeg; a stream that ends is started over.
    async fn play_stream(&self, key: &str, source: &str) -> Result<(), String> {
        let mut n = 0u64;
        let mut failures = 0u32;
        loop {
            let input = if is_youtube(source) { youtube_stream(source).await? } else { source.to_string() };
            let looped = !is_web(source);
            let before = n;
            let result = self.run_ffmpeg(key, &input, looped, &mut n).await;
            match result {
                // A picture at a web address: one frame and done.
                Ok(()) if n - before == 1 && before == 0 => return Ok(()),
                Ok(()) => failures = 0,
                Err(e) if n == before => {
                    failures += 1;
                    self.status(key, &e);
                    if failures >= 3 {
                        return Err(e);
                    }
                }
                Err(_) => failures = 0,
            }
            tokio::time::sleep(Duration::from_secs(if failures > 0 { 5 } else { 1 })).await;
        }
    }

    /// One ffmpeg run, showing each frame as it arrives.
    async fn run_ffmpeg(&self, key: &str, input: &str, looped: bool, n: &mut u64) -> Result<(), String> {
        let mut cmd = tokio::process::Command::new("ffmpeg");
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
        if looped {
            cmd.args(["-stream_loop", "-1"]);
        }
        let scale = format!("fps={VIDEO_FPS},scale=w={MAX_W}:h={MAX_H}:force_original_aspect_ratio=decrease");
        cmd.args(["-re", "-i", input, "-an", "-vf", &scale, "-f", "image2pipe", "-c:v", "mjpeg", "-q:v", "5", "pipe:1"]);
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        no_window(&mut cmd);
        let mut child = cmd.spawn().map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => "Videos need ffmpeg: install it and add it to the PATH".to_string(),
            _ => format!("Couldn't start ffmpeg: {e}"),
        })?;
        let mut stdout = child.stdout.take().expect("piped");
        let mut stderr = child.stderr.take().expect("piped");
        let errors = tokio::spawn(async move {
            let mut text = String::new();
            let _ = stderr.read_to_string(&mut text).await;
            text
        });

        let mut buf: Vec<u8> = Vec::new();
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            let read = stdout.read(&mut chunk).await.map_err(|e| e.to_string())?;
            if read == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..read]);
            // ffmpeg's MJPEG frames are whole JPEGs back to back: FF D8 ... FF D9. (FF in the
            // image data is always followed by 00, so FF D9 only ends a frame.)
            while let Some(end) = find(&buf, &[0xFF, 0xD9]) {
                let frame: Vec<u8> = buf.drain(..end + 2).collect();
                if let Some(start) = find(&frame, &[0xFF, 0xD8]) {
                    if *n == 0 {
                        self.status(key, "");
                    }
                    *n += 1;
                    self.show(key, Bytes::from(frame[start..].to_vec()), *n);
                }
            }
        }
        let status = child.wait().await.map_err(|e| e.to_string())?;
        let errors = errors.await.unwrap_or_default();
        if status.success() {
            Ok(())
        } else {
            let last = errors.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("ffmpeg failed");
            Err(format!("ffmpeg: {}", last.trim()))
        }
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(windows)]
fn no_window(cmd: &mut tokio::process::Command) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}
#[cfg(not(windows))]
fn no_window(_cmd: &mut tokio::process::Command) {}

/// A source as typed or pasted: trimmed, without the quotes Windows' "Copy as path" adds.
fn clean(source: &str) -> String {
    source.trim().trim_matches('"').trim().to_string()
}

fn is_web(source: &str) -> bool {
    let s = source.to_ascii_lowercase();
    s.starts_with("http://") || s.starts_with("https://")
}

fn is_youtube(source: &str) -> bool {
    let s = source.to_ascii_lowercase();
    is_web(source) && ["youtube.com/", "youtu.be/", "youtube-nocookie.com/"].iter().any(|d| s.contains(d))
}

fn extension(source: &str) -> String {
    Path::new(source).extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase()
}

fn is_picture(source: &str) -> bool {
    matches!(extension(source).as_str(), "png" | "apng" | "jpg" | "jpeg" | "bmp" | "gif" | "webp")
}

/// The stream address of a YouTube video's picture, from yt-dlp: at most 480 lines tall,
/// H.264 if there is one (cheapest to decode). YouTube mostly serves picture and sound as
/// separate streams, and the card has no sound, so only the picture stream is asked for.
async fn youtube_stream(url: &str) -> Result<String, String> {
    let mut cmd = tokio::process::Command::new("yt-dlp");
    cmd.args(["--no-playlist", "-f", "bv*[height<=480][vcodec^=avc1]/bv*[height<=480]/bv*/b", "-g", url])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    no_window(&mut cmd);
    let out = cmd.output().await.map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "YouTube links need yt-dlp (and ffmpeg): install it and add it to the PATH".to_string(),
        _ => format!("Couldn't start yt-dlp: {e}"),
    })?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("yt-dlp failed");
        return Err(format!("yt-dlp: {}", last.trim()));
    }
    String::from_utf8_lossy(&out.stdout).lines().next().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).ok_or_else(|| "yt-dlp found no video".into())
}

/// Decode a picture, or every frame of an animated one, scaled to fit the screen and
/// encoded as PNG, with how long each frame shows.
fn load_picture(path: &Path) -> Result<Vec<(Bytes, Duration)>, String> {
    use image::AnimationDecoder;
    let open = || std::fs::File::open(path).map(std::io::BufReader::new).map_err(|e| format!("Can't open {}: {e}", path.display()));
    let frames: Vec<image::Frame> = match extension(&path.to_string_lossy()).as_str() {
        "gif" => image::codecs::gif::GifDecoder::new(open()?).map_err(err)?.into_frames().take(MAX_FRAMES).collect::<Result<_, _>>().map_err(err)?,
        "webp" => {
            let d = image::codecs::webp::WebPDecoder::new(open()?).map_err(err)?;
            if d.has_animation() { d.into_frames().take(MAX_FRAMES).collect::<Result<_, _>>().map_err(err)? } else { still(path)? }
        }
        "png" | "apng" => {
            let d = image::codecs::png::PngDecoder::new(open()?).map_err(err)?;
            if d.is_apng().map_err(err)? { d.apng().map_err(err)?.into_frames().take(MAX_FRAMES).collect::<Result<_, _>>().map_err(err)? } else { still(path)? }
        }
        _ => still(path)?,
    };
    if frames.is_empty() {
        return Err("The picture has no frames".into());
    }
    frames
        .into_iter()
        .map(|f| {
            let (num, den) = f.delay().numer_denom_ms();
            let ms = if den == 0 { 100 } else { num / den };
            // Browsers treat very short GIF delays as 100 ms; so do we.
            let delay = Duration::from_millis(if ms < 20 { 100 } else { ms as u64 });
            Ok((encode(f.into_buffer())?, delay))
        })
        .collect()
}

fn still(path: &Path) -> Result<Vec<image::Frame>, String> {
    let img = image::ImageReader::open(path)
        .map_err(|e| format!("Can't open {}: {e}", path.display()))?
        .with_guessed_format()
        .map_err(err)?
        .decode()
        .map_err(err)?;
    Ok(vec![image::Frame::new(img.into_rgba8())])
}

/// Scale down to fit the screen (never up; the theme scales to the card) and encode as PNG.
fn encode(img: image::RgbaImage) -> Result<Bytes, String> {
    let (w, h) = img.dimensions();
    let img = if w > MAX_W || h > MAX_H {
        let s = (MAX_W as f64 / w as f64).min(MAX_H as f64 / h as f64);
        let (nw, nh) = (((w as f64 * s).round() as u32).max(1), ((h as f64 * s).round() as u32).max(1));
        image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).map_err(err)?;
    Ok(Bytes::from(out))
}

fn err(e: impl std::fmt::Display) -> String {
    format!("Can't read the picture: {e}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_sources() {
        assert_eq!(clean("  \"C:\\Clips\\cat.gif\" "), "C:\\Clips\\cat.gif");
        assert!(is_picture("C:\\Clips\\cat.GIF"));
        assert!(!is_picture("clip.mp4"));
        assert!(is_youtube("https://www.youtube.com/watch?v=abc"));
        assert!(is_youtube("https://youtu.be/abc"));
        assert!(!is_youtube("https://example.com/a.mp4"));
        assert!(is_web("HTTPS://example.com/a.png"));
    }

    #[test]
    fn decodes_and_scales_an_animated_gif() {
        use image::codecs::gif::{GifEncoder, Repeat};
        let dir = std::env::temp_dir().join(format!("lighthouse-media-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("two.gif");
        {
            let mut enc = GifEncoder::new(std::fs::File::create(&path).unwrap());
            enc.set_repeat(Repeat::Infinite).unwrap();
            for c in [[255, 0, 0, 255], [0, 0, 255, 255]] {
                let f = image::Frame::from_parts(image::RgbaImage::from_pixel(1600, 100, image::Rgba(c)), 0, 0, image::Delay::from_numer_denom_ms(250, 1));
                enc.encode_frame(f).unwrap();
            }
        }
        let frames = load_picture(&path).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].1, Duration::from_millis(250));
        let first = image::load_from_memory(&frames[0].0).unwrap();
        assert_eq!((first.width(), first.height()), (MAX_W, 48), "scaled to fit, keeping its shape");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn splits_ffmpeg_frames() {
        let stream = [0xFF, 0xD8, 1, 2, 0xFF, 0x00, 0xFF, 0xD9, 0xFF, 0xD8, 3, 0xFF, 0xD9];
        assert_eq!(find(&stream, &[0xFF, 0xD9]), Some(6));
    }
}
