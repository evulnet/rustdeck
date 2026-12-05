//! Animated GIF limits, loop-point suggestion and trimming.
//!
//! Like Elgato's own software, a key animation is capped at [`MAX_FRAMES`]
//! frames and [`MAX_BYTES`] bytes. A larger GIF is refused on upload, and the
//! GUI/CLI offer to [`trim`] it to the loop that [`suggest_loop`] finds: the
//! window of at most `MAX_FRAMES` frames whose last→first transition is the
//! least visible.

use std::io::Cursor;
use std::time::Duration;

use image::codecs::gif::{GifEncoder, Repeat};
use image::{imageops, Delay, RgbaImage};

use crate::decode::{decode_with, Decoded, MAX_DECODE_FRAMES};
use crate::RenderError;

pub const MAX_FRAMES: usize = 300;
pub const MAX_BYTES: usize = 4 * 1024 * 1024;
/// Trimmed GIFs are shrunk to fit this square. Keys are 72px, so 2× leaves
/// room to crop later without visible loss.
pub const TRIM_MAX_SIDE: u32 = 144;
const THUMB: u32 = 16;

#[derive(Debug, Clone, PartialEq)]
pub struct GifInfo {
    pub frames: usize,
    pub bytes: usize,
    pub width: u32,
    pub height: u32,
    pub duration: Duration,
}

impl GifInfo {
    pub fn within_limits(&self) -> bool {
        self.frames <= MAX_FRAMES && self.bytes <= MAX_BYTES
    }

    /// Human-readable reason this GIF is over the limits, if it is.
    pub fn limit_problem(&self) -> Option<String> {
        if self.within_limits() {
            return None;
        }
        Some(format!(
            "GIF has {} frames / {:.1} MB; the limit is {MAX_FRAMES} frames / {} MB",
            self.frames,
            self.bytes as f64 / (1024.0 * 1024.0),
            MAX_BYTES / (1024 * 1024)
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoopSuggestion {
    /// First frame of the loop.
    pub start: usize,
    /// One past the last frame played; playback wraps from `end - 1` to `start`.
    pub end: usize,
    /// 1.0 = the wrap is invisible; lower = a visible jump.
    pub similarity: f32,
}

impl LoopSuggestion {
    pub fn len(&self) -> usize {
        self.end - self.start
    }

    pub fn is_empty(&self) -> bool {
        self.end <= self.start
    }
}

struct Analysis {
    info: GifInfo,
    thumbs: Vec<Vec<u8>>,
}

fn analyze_full(bytes: &[u8]) -> Result<Analysis, RenderError> {
    let mut dims = None;
    let mut thumbs = Vec::new();
    let decoded = decode_with(bytes, MAX_DECODE_FRAMES, |img| {
        dims.get_or_insert((img.width(), img.height()));
        let t = imageops::resize(&img, THUMB, THUMB, imageops::FilterType::Triangle);
        thumbs.push(t.pixels().flat_map(|p| [p.0[0], p.0[1], p.0[2]]).collect());
        RgbaImage::new(1, 1)
    })?;
    let (width, height) = dims.unwrap_or((0, 0));
    let duration = match &decoded {
        Decoded::Animated(f) => f.iter().map(|f| f.delay).sum(),
        Decoded::Still(_) => Duration::ZERO,
    };
    Ok(Analysis {
        info: GifInfo {
            frames: decoded.frame_count(),
            bytes: bytes.len(),
            width,
            height,
            duration,
        },
        thumbs,
    })
}

/// Frame count, size, dimensions and duration (decodes every frame).
pub fn analyze(bytes: &[u8]) -> Result<GifInfo, RenderError> {
    Ok(analyze_full(bytes)?.info)
}

/// Best loop of at most `max_len` frames.
pub fn suggest_loop(bytes: &[u8], max_len: usize) -> Result<LoopSuggestion, RenderError> {
    let a = analyze_full(bytes)?;
    Ok(suggest_loop_frames(&a.thumbs, max_len))
}

fn diff(a: &[u8], b: &[u8]) -> f32 {
    let s: u32 = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y) as u32).sum();
    s as f32 / (a.len().max(1) as f32 * 255.0)
}

/// Pure search over per-frame thumbnails (equal-length byte vectors).
///
/// Considers windows `start..end` with `end < n` (so frame `end` exists to
/// compare against `start`) and `min_len <= end - start <= max_len`, where
/// `min_len` is a third of `max_len` to avoid trivially short loops. Scores
/// favour seamless wraps, then longer loops.
pub fn suggest_loop_frames(thumbs: &[Vec<u8>], max_len: usize) -> LoopSuggestion {
    let n = thumbs.len();
    let max_len = max_len.max(1);
    if n <= max_len {
        return LoopSuggestion {
            start: 0,
            end: n,
            similarity: 1.0,
        };
    }
    let min_len = (max_len / 3).max(2).min(max_len);
    let mut best = LoopSuggestion {
        start: 0,
        end: max_len,
        similarity: 0.0,
    };
    let mut best_score = f32::INFINITY;
    for start in 0..n {
        let lo = start + min_len;
        let hi = (start + max_len).min(n - 1);
        for end in lo..=hi {
            let d = diff(&thumbs[start], &thumbs[end]);
            let len = (end - start) as f32;
            let score = d + 0.02 * (1.0 - len / max_len as f32);
            if score < best_score {
                best_score = score;
                best = LoopSuggestion {
                    start,
                    end,
                    similarity: 1.0 - d,
                };
            }
        }
    }
    best
}

/// Re-encode frames `start..end` as a looping GIF, shrunk to fit
/// [`TRIM_MAX_SIDE`] (then smaller if needed) so it fits [`MAX_BYTES`].
pub fn trim(bytes: &[u8], start: usize, end: usize) -> Result<Vec<u8>, RenderError> {
    if end <= start || end - start > MAX_FRAMES {
        return Err(RenderError(format!(
            "trim range {start}..{end} must be 1..={MAX_FRAMES} frames"
        )));
    }
    let mut idx = 0usize;
    let decoded = decode_with(bytes, end, |img| {
        let keep = idx >= start;
        idx += 1;
        if keep {
            img
        } else {
            RgbaImage::new(1, 1)
        }
    })?;
    let frames = match decoded {
        Decoded::Animated(f) => f,
        Decoded::Still(_) => return Err(RenderError("not an animated GIF".into())),
    };
    if frames.len() < end {
        return Err(RenderError(format!("GIF has only {} frames", frames.len())));
    }
    let frames = &frames[start..end];
    for side in [TRIM_MAX_SIDE, 96, 72] {
        let out = encode_gif(frames.iter().map(|f| (shrink(&f.image, side), f.delay)))?;
        if out.len() <= MAX_BYTES {
            return Ok(out);
        }
    }
    Err(RenderError(
        "could not get the GIF under the size limit even at 72px".into(),
    ))
}

/// Frames `start..end` shrunk to fit `side` px, for previewing a trim before
/// it is made. Frames before `start` are skipped without being kept.
pub fn preview_loop(
    bytes: &[u8],
    start: usize,
    end: usize,
    side: u32,
) -> Result<Vec<(RgbaImage, Duration)>, RenderError> {
    if end <= start {
        return Err(RenderError(format!("empty range {start}..{end}")));
    }
    let mut idx = 0usize;
    let decoded = decode_with(bytes, end, |img| {
        let keep = idx >= start;
        idx += 1;
        if keep {
            shrink(&img, side)
        } else {
            RgbaImage::new(1, 1)
        }
    })?;
    match decoded {
        Decoded::Animated(f) if f.len() > start => Ok(f
            .into_iter()
            .skip(start)
            .map(|f| (f.image, f.delay))
            .collect()),
        Decoded::Animated(f) => Err(RenderError(format!("GIF has only {} frames", f.len()))),
        Decoded::Still(_) => Err(RenderError("not an animated GIF".into())),
    }
}

fn shrink(img: &RgbaImage, side: u32) -> RgbaImage {
    let (w, h) = (img.width(), img.height());
    if w <= side && h <= side {
        return img.clone();
    }
    let s = side as f64 / w.max(h) as f64;
    let nw = ((w as f64 * s).round() as u32).max(1);
    let nh = ((h as f64 * s).round() as u32).max(1);
    imageops::resize(img, nw, nh, imageops::FilterType::Lanczos3)
}

/// Encode RGBA frames as an infinitely looping GIF.
pub fn encode_gif(
    frames: impl IntoIterator<Item = (RgbaImage, Duration)>,
) -> Result<Vec<u8>, RenderError> {
    let mut out = Vec::new();
    {
        let mut enc = GifEncoder::new_with_speed(Cursor::new(&mut out), 10);
        enc.set_repeat(Repeat::Infinite)?;
        for (img, d) in frames {
            enc.encode_frame(image::Frame::from_parts(
                img,
                0,
                0,
                Delay::from_saturating_duration(d),
            ))?;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// `n` frames whose brightness cycles with `period`.
    fn periodic_gif(n: usize, period: usize, side: u32) -> Vec<u8> {
        encode_gif((0..n).map(|k| {
            let v = ((k % period) * 255 / period) as u8;
            (
                RgbaImage::from_pixel(side, side, Rgba([v, 255 - v, v / 2, 255])),
                Duration::from_millis(40),
            )
        }))
        .unwrap()
    }

    #[test]
    fn preview_loop_returns_the_range_shrunk() {
        let g = periodic_gif(20, 5, 200);
        let f = preview_loop(&g, 5, 15, 96).unwrap();
        assert_eq!(f.len(), 10);
        assert_eq!(f[0].0.dimensions(), (96, 96));
        assert_eq!(f[0].1, Duration::from_millis(40));
        // Frame 5 has the same brightness as frame 0 (period 5).
        assert_eq!(f[0].0.get_pixel(0, 0)[1], 255);
        assert!(preview_loop(&g, 25, 30, 96).is_err());
    }

    #[test]
    fn analyze_counts_and_flags_limits() {
        let small = periodic_gif(10, 5, 8);
        let i = analyze(&small).unwrap();
        assert_eq!((i.frames, i.width, i.height), (10, 8, 8));
        assert_eq!(i.duration, Duration::from_millis(400));
        assert!(i.within_limits() && i.limit_problem().is_none());

        let i = GifInfo { frames: 301, ..i };
        assert!(i.limit_problem().unwrap().contains("301 frames"));
    }

    #[test]
    fn suggest_loop_frames_finds_period_and_prefers_longest() {
        // 400 thumbs with period 50: the best loop is a seamless multiple of 50, max 300.
        let thumbs: Vec<Vec<u8>> = (0..400).map(|k| vec![((k % 50) * 5) as u8; 12]).collect();
        let s = suggest_loop_frames(&thumbs, 300);
        assert_eq!(s.len(), 300, "{s:?}");
        assert_eq!(s.len() % 50, 0);
        assert!((s.similarity - 1.0).abs() < 1e-6);
        assert!(s.end < 400);
    }

    #[test]
    fn short_gifs_need_no_trim() {
        let thumbs = vec![vec![0u8; 3]; 20];
        assert_eq!(
            suggest_loop_frames(&thumbs, 300),
            LoopSuggestion {
                start: 0,
                end: 20,
                similarity: 1.0
            }
        );
    }

    #[test]
    fn suggest_and_trim_real_gif() {
        let big = periodic_gif(320, 40, 200);
        let info = analyze(&big).unwrap();
        assert!(!info.within_limits());
        let s = suggest_loop(&big, MAX_FRAMES).unwrap();
        assert_eq!(s.len() % 40, 0, "{s:?}");
        let out = trim(&big, s.start, s.end).unwrap();
        let t = analyze(&out).unwrap();
        assert_eq!(t.frames, s.len());
        assert!(t.within_limits());
        assert_eq!(
            (t.width, t.height),
            (TRIM_MAX_SIDE, TRIM_MAX_SIDE),
            "shrunk to the trim size"
        );
    }

    #[test]
    fn trim_rejects_bad_ranges() {
        let g = periodic_gif(10, 5, 8);
        assert!(trim(&g, 5, 5).is_err());
        assert!(trim(&g, 0, 301).is_err());
        assert!(trim(&g, 0, 11).is_err());
    }
}
