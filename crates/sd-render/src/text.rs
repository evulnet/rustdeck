//! Text drawing with the bundled Liberation Sans Bold (SIL OFL 1.1, see
//! `assets/LICENSE-LiberationSans.txt`). No system fonts, so output is the same
//! everywhere.

use std::sync::OnceLock;

use ab_glyph::{point, Font, FontRef, PxScale, ScaleFont};
use image::{Rgb, RgbImage};

static FONT_BYTES: &[u8] = include_bytes!("../assets/LiberationSans-Bold.ttf");

fn font() -> &'static FontRef<'static> {
    static F: OnceLock<FontRef<'static>> = OnceLock::new();
    F.get_or_init(|| FontRef::try_from_slice(FONT_BYTES).expect("bundled font is valid"))
}

/// Width in pixels of `text` at `size`.
pub fn text_width(text: &str, size: f32) -> f32 {
    let f = font().as_scaled(PxScale::from(size));
    let mut w = 0.0;
    let mut prev = None;
    for c in text.chars() {
        let id = f.glyph_id(c);
        if let Some(p) = prev {
            w += f.kern(p, id);
        }
        w += f.h_advance(id);
        prev = Some(id);
    }
    w
}

/// Line height (ascent − descent) at `size`.
pub fn line_height(size: f32) -> f32 {
    let f = font().as_scaled(PxScale::from(size));
    f.ascent() - f.descent()
}

/// Shrink `size` (down to `min`) until `text` fits in `max_w`, then elide with
/// "…" if it still doesn't. Returns the text and size to draw.
pub fn fit_text(text: &str, size: f32, min: f32, max_w: f32) -> (String, f32) {
    let mut s = size;
    while s > min && text_width(text, s) > max_w {
        s -= 1.0;
    }
    let s = s.max(min);
    if text_width(text, s) <= max_w {
        return (text.to_string(), s);
    }
    let mut chars: Vec<char> = text.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let t: String = chars.iter().collect::<String>() + "…";
        if text_width(&t, s) <= max_w {
            return (t, s);
        }
    }
    (String::new(), s)
}

/// Draw `text` with its top edge at `top`, horizontally centered on the image,
/// with a 1px dark shadow for legibility on any background.
pub fn draw_centered(img: &mut RgbImage, text: &str, size: f32, top: f32, color: Rgb<u8>) {
    let x = (img.width() as f32 - text_width(text, size)) / 2.0;
    draw_shadowed(img, text, size, x, top, color);
}

pub fn draw_shadowed(img: &mut RgbImage, text: &str, size: f32, x: f32, top: f32, color: Rgb<u8>) {
    draw(img, text, size, x + 1.0, top + 1.0, Rgb([0, 0, 0]), 0.6);
    draw(img, text, size, x, top, color, 1.0);
}

fn draw(img: &mut RgbImage, text: &str, size: f32, x: f32, top: f32, color: Rgb<u8>, opacity: f32) {
    let font = font();
    let f = font.as_scaled(PxScale::from(size));
    let baseline = top + f.ascent();
    let mut caret = x;
    let mut prev = None;
    let (w, h) = (img.width() as i32, img.height() as i32);
    for c in text.chars() {
        let id = f.glyph_id(c);
        if let Some(p) = prev {
            caret += f.kern(p, id);
        }
        let glyph = id.with_scale_and_position(f.scale(), point(caret, baseline));
        caret += f.h_advance(id);
        prev = Some(id);
        let Some(outline) = font.outline_glyph(glyph) else {
            continue;
        };
        let b = outline.px_bounds();
        outline.draw(|gx, gy, cov| {
            let px = b.min.x as i32 + gx as i32;
            let py = b.min.y as i32 + gy as i32;
            if px < 0 || py < 0 || px >= w || py >= h {
                return;
            }
            let a = (cov * opacity).clamp(0.0, 1.0);
            let dst = img.get_pixel_mut(px as u32, py as u32);
            for i in 0..3 {
                dst.0[i] = (dst.0[i] as f32 * (1.0 - a) + color.0[i] as f32 * a).round() as u8;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn width_grows_with_text_and_size() {
        assert!(text_width("WW", 14.0) > text_width("W", 14.0));
        assert!(text_width("W", 20.0) > text_width("W", 10.0));
        assert_eq!(text_width("", 14.0), 0.0);
    }

    #[test]
    fn fit_text_shrinks_then_elides() {
        let (t, s) = fit_text("Hi", 14.0, 8.0, 64.0);
        assert_eq!((t.as_str(), s), ("Hi", 14.0));
        let (t, s) = fit_text("Backup status", 14.0, 8.0, 64.0);
        assert!(s < 14.0 && text_width(&t, s) <= 64.0);
        let (t, _) = fit_text(&"W".repeat(40), 14.0, 8.0, 64.0);
        assert!(t.ends_with('…'));
        assert!(text_width(&t, 8.0) <= 64.0);
    }

    #[test]
    fn draw_changes_pixels_and_clips_safely() {
        let mut img = RgbImage::new(72, 72);
        draw_centered(&mut img, "Test", 14.0, 30.0, Rgb([255, 255, 255]));
        assert!(img.pixels().any(|p| p.0[0] > 200));
        // Off-canvas text must not panic.
        draw_shadowed(&mut img, "Edge", 30.0, 60.0, 65.0, Rgb([255, 0, 0]));
        draw_shadowed(&mut img, "Edge", 30.0, -40.0, -20.0, Rgb([255, 0, 0]));
    }
}
