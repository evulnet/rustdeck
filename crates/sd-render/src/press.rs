//! Press feedback: the variant of a rendered key shown while it is held.

use image::imageops::{self, FilterType};
use image::{Rgb, RgbImage};
use sd_proto::PressFeedback;

use crate::tile::RenderedTile;

/// How dark `Dim` goes (fraction of the original kept).
const DIM_KEEP: f32 = 0.4;
/// How far `Brighten` moves each channel towards white.
const BRIGHTEN_TOWARDS_WHITE: f32 = 0.35;
/// `ZoomOut` shrinks the image to this fraction of the key, on black.
const ZOOM_OUT_SCALE: f32 = 0.8;
/// `ZoomIn` magnifies the centre of the image by this factor.
const ZOOM_IN_SCALE: f32 = 1.25;

/// The held-down look of one frame. `None` for [`PressFeedback::None`].
pub fn press_frame(img: &RgbImage, fb: PressFeedback) -> Option<RgbImage> {
    let (w, h) = img.dimensions();
    Some(match fb {
        PressFeedback::None => return None,
        PressFeedback::Dim => map_channels(img, |c| c * DIM_KEEP),
        PressFeedback::Brighten => map_channels(img, |c| c + (255.0 - c) * BRIGHTEN_TOWARDS_WHITE),
        PressFeedback::ZoomOut => {
            let sw = ((w as f32 * ZOOM_OUT_SCALE).round() as u32).max(1);
            let sh = ((h as f32 * ZOOM_OUT_SCALE).round() as u32).max(1);
            let small = imageops::resize(img, sw, sh, FilterType::Triangle);
            let mut out = RgbImage::from_pixel(w, h, Rgb([0, 0, 0]));
            imageops::overlay(
                &mut out,
                &small,
                i64::from((w - sw) / 2),
                i64::from((h - sh) / 2),
            );
            out
        }
        PressFeedback::ZoomIn => {
            let cw = ((w as f32 / ZOOM_IN_SCALE).round() as u32).clamp(1, w);
            let ch = ((h as f32 / ZOOM_IN_SCALE).round() as u32).clamp(1, h);
            let centre = imageops::crop_imm(img, (w - cw) / 2, (h - ch) / 2, cw, ch).to_image();
            imageops::resize(&centre, w, h, FilterType::Triangle)
        }
    })
}

/// The held-down variant of a whole tile (every frame of an animation).
pub fn press_tile(tile: &RenderedTile, fb: PressFeedback) -> Option<RenderedTile> {
    let frames = tile
        .frames
        .iter()
        .map(|(img, d)| press_frame(img, fb).map(|p| (p, *d)))
        .collect::<Option<Vec<_>>>()?;
    Some(RenderedTile { frames })
}

fn map_channels(img: &RgbImage, f: impl Fn(f32) -> f32) -> RgbImage {
    let mut out = img.clone();
    for p in out.pixels_mut() {
        for c in &mut p.0 {
            *c = f(f32::from(*c)).round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn grey(v: u8) -> RgbImage {
        RgbImage::from_pixel(72, 72, Rgb([v, v, v]))
    }

    #[test]
    fn none_has_no_variant() {
        assert!(press_frame(&grey(100), PressFeedback::None).is_none());
    }

    #[test]
    fn dim_and_brighten_move_the_right_way() {
        let dim = press_frame(&grey(200), PressFeedback::Dim).unwrap();
        assert_eq!(dim.get_pixel(10, 10).0, [80, 80, 80]);
        let bright = press_frame(&grey(0), PressFeedback::Brighten).unwrap();
        assert_eq!(bright.get_pixel(10, 10).0, [89, 89, 89]);
        // White stays white; black stays black when dimmed.
        assert_eq!(
            press_frame(&grey(255), PressFeedback::Brighten)
                .unwrap()
                .get_pixel(0, 0)
                .0,
            [255; 3]
        );
        assert_eq!(
            press_frame(&grey(0), PressFeedback::Dim)
                .unwrap()
                .get_pixel(0, 0)
                .0,
            [0; 3]
        );
    }

    #[test]
    fn zoom_out_leaves_a_black_border_and_keeps_size() {
        let z = press_frame(&grey(200), PressFeedback::ZoomOut).unwrap();
        assert_eq!(z.dimensions(), (72, 72));
        assert_eq!(z.get_pixel(0, 0).0, [0; 3]);
        assert_eq!(z.get_pixel(36, 36).0, [200; 3]);
    }

    #[test]
    fn zoom_in_magnifies_the_centre() {
        // Left half black, right half white: after zooming in, the edge stays
        // in the middle but column 5 (black before) is still black, and the
        // size is unchanged.
        let img = RgbImage::from_fn(
            72,
            72,
            |x, _| if x < 36 { Rgb([0; 3]) } else { Rgb([255; 3]) },
        );
        let z = press_frame(&img, PressFeedback::ZoomIn).unwrap();
        assert_eq!(z.dimensions(), (72, 72));
        assert_eq!(z.get_pixel(5, 36).0, [0; 3]);
        assert_eq!(z.get_pixel(66, 36).0, [255; 3]);
    }

    #[test]
    fn animations_keep_every_frame_and_delay() {
        let t = RenderedTile {
            frames: vec![
                (grey(10), Duration::from_millis(40)),
                (grey(20), Duration::from_millis(60)),
            ],
        };
        let p = press_tile(&t, PressFeedback::Dim).unwrap();
        assert_eq!(p.frames.len(), 2);
        assert_eq!(p.frames[1].1, Duration::from_millis(60));
        assert!(press_tile(&t, PressFeedback::None).is_none());
    }
}
