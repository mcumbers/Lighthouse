//! Frames and how they get to the device.
//!
//! The Mix Create accepts JPEGs at any position, so after rendering a full frame we compare
//! it with the last one sent and send only what changed.
//!
//! Measured on hardware (docs/core-findings.md): every image message costs about 12 ms
//! regardless of its size, plus a size-dependent part that only shows up under sustained load
//! (a full frame is ~28 ms when isolated, ~63-74 ms back to back). So the planner prefers
//! **one** message: several changed regions are merged into their bounding box, and only a
//! box covering most of the screen becomes a full frame.

use image::codecs::jpeg::JpegEncoder;
use image::{ExtendedColorType, ImageEncoder};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub fn new(x: u32, y: u32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }

    pub fn area(&self) -> u32 {
        self.w * self.h
    }
}

/// A full-screen RGB8 image, row-major, no padding.
#[derive(Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Frame({}x{})", self.width, self.height)
    }
}

impl Frame {
    pub fn new(width: u32, height: u32, rgb: Vec<u8>) -> Self {
        assert_eq!(rgb.len(), (width * height * 3) as usize, "RGB buffer size mismatch");
        Self { width, height, rgb }
    }

    pub fn filled(width: u32, height: u32, colour: [u8; 3]) -> Self {
        let rgb = colour.iter().copied().cycle().take((width * height * 3) as usize).collect();
        Self { width, height, rgb }
    }

    /// Convert from RGBA8 (alpha dropped).
    pub fn from_rgba(width: u32, height: u32, rgba: &[u8]) -> Self {
        assert_eq!(rgba.len(), (width * height * 4) as usize, "RGBA buffer size mismatch");
        let rgb = rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        Self { width, height, rgb }
    }

    pub fn full_rect(&self) -> Rect {
        Rect::new(0, 0, self.width, self.height)
    }

    /// Copy out one region as a tightly packed RGB buffer.
    pub fn crop(&self, r: Rect) -> Vec<u8> {
        assert!(r.x + r.w <= self.width && r.y + r.h <= self.height, "crop out of bounds");
        let mut out = Vec::with_capacity((r.w * r.h * 3) as usize);
        for row in r.y..r.y + r.h {
            let start = ((row * self.width + r.x) * 3) as usize;
            out.extend_from_slice(&self.rgb[start..start + (r.w * 3) as usize]);
        }
        out
    }

    /// Encode one region as a baseline JPEG.
    pub fn encode_jpeg(&self, r: Rect, quality: u8) -> anyhow::Result<Vec<u8>> {
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut out, quality).write_image(
            &self.crop(r),
            r.w,
            r.h,
            ExtendedColorType::Rgb8,
        )?;
        Ok(out)
    }

    fn tile_differs(&self, other: &Frame, r: Rect) -> bool {
        (r.y..r.y + r.h).any(|row| {
            let start = ((row * self.width + r.x) * 3) as usize;
            let end = start + (r.w * 3) as usize;
            self.rgb[start..end] != other.rgb[start..end]
        })
    }
}

/// What to send to bring the device from the previous frame to the next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Update {
    Nothing,
    Full,
    Regions(Vec<Rect>),
}

#[derive(Debug, Clone, Copy)]
pub struct DiffSettings {
    /// Comparison grid size in pixels. A multiple of 16 keeps regions aligned to JPEG blocks.
    pub tile: u32,
    /// If changed regions cover more than this fraction of the screen, send a full frame.
    pub full_frame_ratio: f32,
    /// If more regions than this changed, merge them all into their bounding box. Each
    /// message costs ~12 ms however small, so the default of 1 always sends a single image.
    pub max_regions: usize,
}

impl Default for DiffSettings {
    fn default() -> Self {
        Self { tile: 32, full_frame_ratio: 0.5, max_regions: 1 }
    }
}

/// Decide what to send. `prev` is what the device currently shows (if known).
pub fn plan_update(prev: Option<&Frame>, next: &Frame, settings: DiffSettings) -> Update {
    let Some(prev) = prev else { return Update::Full };
    if prev.width != next.width || prev.height != next.height {
        return Update::Full;
    }
    let mut regions = changed_regions(prev, next, settings.tile);
    if regions.is_empty() {
        return Update::Nothing;
    }
    if regions.len() > settings.max_regions.max(1) {
        regions = vec![bounding_box(&regions)];
    }
    let changed: u32 = regions.iter().map(Rect::area).sum();
    let total = next.width * next.height;
    if changed as f32 > total as f32 * settings.full_frame_ratio {
        Update::Full
    } else {
        Update::Regions(regions)
    }
}

/// The smallest rectangle containing all of `rects` (which must not be empty).
pub fn bounding_box(rects: &[Rect]) -> Rect {
    let x0 = rects.iter().map(|r| r.x).min().expect("non-empty");
    let y0 = rects.iter().map(|r| r.y).min().expect("non-empty");
    let x1 = rects.iter().map(|r| r.x + r.w).max().expect("non-empty");
    let y1 = rects.iter().map(|r| r.y + r.h).max().expect("non-empty");
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

/// Regions (on a `tile`-sized grid) where the frames differ, merged into rectangles:
/// adjacent changed tiles in a row become one span, and identical spans in consecutive rows
/// become one rectangle.
pub fn changed_regions(prev: &Frame, next: &Frame, tile: u32) -> Vec<Rect> {
    assert!(tile > 0);
    let cols = next.width.div_ceil(tile);
    let rows = next.height.div_ceil(tile);
    let tile_rect = |c: u32, r: u32| {
        let x = c * tile;
        let y = r * tile;
        Rect::new(x, y, tile.min(next.width - x), tile.min(next.height - y))
    };

    // Spans of changed tiles per tile row: (start column, end column exclusive).
    let mut open: Vec<(u32, u32, Rect)> = Vec::new(); // spans still growing downwards
    let mut done: Vec<Rect> = Vec::new();

    for r in 0..rows {
        let mut spans = Vec::new();
        let mut c = 0;
        while c < cols {
            if next.tile_differs(prev, tile_rect(c, r)) {
                let start = c;
                while c < cols && next.tile_differs(prev, tile_rect(c, r)) {
                    c += 1;
                }
                spans.push((start, c));
            } else {
                c += 1;
            }
        }

        let mut still_open = Vec::new();
        for (s, e, rect) in open.drain(..) {
            if let Some(i) = spans.iter().position(|&(ss, se)| ss == s && se == e) {
                // Same span continues: grow the rectangle down by this row's height.
                spans.remove(i);
                let h = tile_rect(s, r).h;
                still_open.push((s, e, Rect { h: rect.h + h, ..rect }));
            } else {
                done.push(rect);
            }
        }
        for (s, e) in spans {
            let first = tile_rect(s, r);
            let last = tile_rect(e - 1, r);
            still_open.push((s, e, Rect::new(first.x, first.y, last.x + last.w - first.x, first.h)));
        }
        open = still_open;
    }
    done.extend(open.into_iter().map(|(_, _, rect)| rect));
    done.sort_by_key(|r| (r.y, r.x));
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paint(frame: &mut Frame, r: Rect, colour: [u8; 3]) {
        for y in r.y..r.y + r.h {
            for x in r.x..r.x + r.w {
                let i = ((y * frame.width + x) * 3) as usize;
                frame.rgb[i..i + 3].copy_from_slice(&colour);
            }
        }
    }

    fn base() -> Frame {
        Frame::filled(800, 480, [10, 10, 20])
    }

    #[test]
    fn identical_frames_need_nothing() {
        let a = base();
        assert_eq!(plan_update(Some(&a), &a.clone(), DiffSettings::default()), Update::Nothing);
    }

    #[test]
    fn first_frame_is_full() {
        assert_eq!(plan_update(None, &base(), DiffSettings::default()), Update::Full);
    }

    #[test]
    fn single_pixel_change_is_one_tile() {
        let a = base();
        let mut b = a.clone();
        paint(&mut b, Rect::new(100, 70, 1, 1), [255, 0, 0]);
        assert_eq!(changed_regions(&a, &b, 32), vec![Rect::new(96, 64, 32, 32)]);
    }

    #[test]
    fn block_spanning_tiles_merges_into_one_rect() {
        let a = base();
        let mut b = a.clone();
        // A 120x300 meter at (40,120), like the device spike's.
        paint(&mut b, Rect::new(40, 120, 120, 300), [0, 200, 255]);
        // Tiles from x=32..160 (cols 1-4), y=96..448 (rows 3-13).
        assert_eq!(changed_regions(&a, &b, 32), vec![Rect::new(32, 96, 128, 352)]);
    }

    #[test]
    fn separate_changes_stay_separate() {
        let a = base();
        let mut b = a.clone();
        paint(&mut b, Rect::new(0, 0, 10, 10), [255, 255, 255]);
        // x 700..710 straddles the tile boundary at 704, so it covers two tiles.
        paint(&mut b, Rect::new(700, 400, 10, 10), [255, 255, 255]);
        assert_eq!(
            changed_regions(&a, &b, 32),
            vec![Rect::new(0, 0, 32, 32), Rect::new(672, 384, 64, 32)]
        );
    }

    #[test]
    fn mostly_changed_frame_goes_full() {
        let a = base();
        let mut b = a.clone();
        paint(&mut b, Rect::new(0, 0, 800, 300), [1, 2, 3]);
        assert_eq!(plan_update(Some(&a), &b, DiffSettings::default()), Update::Full);
    }

    #[test]
    fn several_changes_in_one_column_merge_into_one_message() {
        let a = base();
        let mut b = a.clone();
        // A knob turn changes the number, the ring and the bar: three separate strips.
        paint(&mut b, Rect::new(60, 100, 80, 20), [1, 1, 1]);
        paint(&mut b, Rect::new(60, 200, 80, 20), [1, 1, 1]);
        paint(&mut b, Rect::new(60, 380, 80, 8), [1, 1, 1]);
        assert_eq!(changed_regions(&a, &b, 32).len(), 3);
        assert_eq!(
            plan_update(Some(&a), &b, DiffSettings::default()),
            Update::Regions(vec![Rect::new(32, 96, 128, 320)])
        );
    }

    #[test]
    fn spread_out_changes_become_full_frame_via_bounding_box() {
        let a = base();
        let mut b = a.clone();
        paint(&mut b, Rect::new(0, 0, 10, 10), [255, 255, 255]);
        paint(&mut b, Rect::new(700, 400, 10, 10), [255, 255, 255]);
        assert_eq!(plan_update(Some(&a), &b, DiffSettings::default()), Update::Full);
        let keep_separate = DiffSettings { max_regions: 8, ..Default::default() };
        assert!(matches!(plan_update(Some(&a), &b, keep_separate), Update::Regions(r) if r.len() == 2));
    }

    #[test]
    fn small_change_is_regions() {
        let a = base();
        let mut b = a.clone();
        paint(&mut b, Rect::new(40, 120, 120, 300), [0, 200, 255]);
        assert!(matches!(plan_update(Some(&a), &b, DiffSettings::default()), Update::Regions(r) if r.len() == 1));
    }

    #[test]
    fn edge_tiles_are_clipped_to_frame() {
        let a = Frame::filled(100, 50, [0, 0, 0]);
        let mut b = a.clone();
        paint(&mut b, Rect::new(99, 49, 1, 1), [9, 9, 9]);
        assert_eq!(changed_regions(&a, &b, 32), vec![Rect::new(96, 32, 4, 18)]);
    }

    #[test]
    fn encodes_region_jpeg_of_right_size() {
        let mut f = base();
        paint(&mut f, Rect::new(32, 32, 64, 32), [200, 100, 0]);
        let jpeg = f.encode_jpeg(Rect::new(32, 32, 64, 32), 80).unwrap();
        let img = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((img.width(), img.height()), (64, 32));
    }
}
