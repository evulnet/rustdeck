//! Decode PNG/JPEG/GIF into RGBA frames. GIFs keep their frames and delays.

use std::io::Cursor;
use std::time::Duration;

use image::codecs::gif::GifDecoder;
use image::{AnimationDecoder, ImageFormat, RgbaImage};

use crate::RenderError;

/// Hard ceiling on decoded frames, whatever the source claims.
pub const MAX_DECODE_FRAMES: usize = 5000;
/// Largest accepted source dimension.
pub const MAX_DIMENSION: u32 = 8192;

#[derive(Debug, Clone)]
pub struct Frame {
    pub image: RgbaImage,
    pub delay: Duration,
}

#[derive(Debug, Clone)]
pub enum Decoded {
    Still(RgbaImage),
    Animated(Vec<Frame>),
}

impl Decoded {
    pub fn first(&self) -> &RgbaImage {
        match self {
            Decoded::Still(i) => i,
            Decoded::Animated(f) => &f[0].image,
        }
    }

    pub fn frame_count(&self) -> usize {
        match self {
            Decoded::Still(_) => 1,
            Decoded::Animated(f) => f.len(),
        }
    }
}

/// Browsers treat GIF delays under 20 ms as 100 ms; so do we.
pub fn normalize_delay(d: Duration) -> Duration {
    if d < Duration::from_millis(20) {
        Duration::from_millis(100)
    } else {
        d
    }
}

pub fn decode(bytes: &[u8]) -> Result<Decoded, RenderError> {
    decode_with(bytes, MAX_DECODE_FRAMES, |f| f)
}

/// Decode, applying `map` to each frame as it is produced (so huge GIFs can be
/// shrunk on the fly without holding every full-size frame in memory).
pub fn decode_with(
    bytes: &[u8],
    max_frames: usize,
    mut map: impl FnMut(RgbaImage) -> RgbaImage,
) -> Result<Decoded, RenderError> {
    if crate::svg::looks_like_svg(bytes) {
        let img = crate::svg::rasterize(bytes, crate::svg::SVG_RASTER_PX)?;
        return Ok(Decoded::Still(map(img)));
    }
    let format = image::guess_format(bytes)?;
    if format == ImageFormat::Gif {
        let dec = GifDecoder::new(Cursor::new(bytes))?;
        let mut frames = Vec::new();
        for f in dec.into_frames().take(max_frames.max(1)) {
            let f = f?;
            let delay = normalize_delay(Duration::from(f.delay()));
            let image = f.into_buffer();
            check_dims(image.width(), image.height())?;
            frames.push(Frame {
                image: map(image),
                delay,
            });
        }
        return match frames.len() {
            0 => Err(RenderError("GIF has no frames".into())),
            1 => Ok(Decoded::Still(frames.remove(0).image)),
            _ => Ok(Decoded::Animated(frames)),
        };
    }
    let reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    let (w, h) = reader.into_dimensions()?;
    check_dims(w, h)?;
    let img = image::load_from_memory_with_format(bytes, format)?.into_rgba8();
    Ok(Decoded::Still(map(img)))
}

fn check_dims(w: u32, h: u32) -> Result<(), RenderError> {
    if w == 0 || h == 0 || w > MAX_DIMENSION || h > MAX_DIMENSION {
        return Err(RenderError(format!(
            "image is {w}x{h}; max is {MAX_DIMENSION}x{MAX_DIMENSION}"
        )));
    }
    Ok(())
}
