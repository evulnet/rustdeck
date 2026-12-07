//! Fit and crop math, integer pixel results, no image data involved.

use sd_proto::{Crop, Fit};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// How to place a `src_w`×`src_h` image into a `px`×`px` key.
///
/// Scale the source to `scaled_w`×`scaled_h`, then copy it with its top-left at
/// (`dx`, `dy`) on the key (negative for cover: the overflow is cropped).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FitPlan {
    pub scaled_w: u32,
    pub scaled_h: u32,
    pub dx: i32,
    pub dy: i32,
}

pub fn fit_plan(src_w: u32, src_h: u32, px: u32, fit: Fit) -> FitPlan {
    let (sw, sh) = (src_w.max(1) as f64, src_h.max(1) as f64);
    let p = px as f64;
    let (w, h) = match fit {
        Fit::Stretch => (px, px),
        Fit::Cover | Fit::Contain => {
            let s = if fit == Fit::Cover {
                (p / sw).max(p / sh)
            } else {
                (p / sw).min(p / sh)
            };
            let w = (sw * s).round().max(1.0) as u32;
            let h = (sh * s).round().max(1.0) as u32;
            // Guard against rounding leaving a 1px gap (cover) or overflow (contain).
            if fit == Fit::Cover {
                (w.max(px), h.max(px))
            } else {
                (w.min(px), h.min(px))
            }
        }
    };
    FitPlan {
        scaled_w: w,
        scaled_h: h,
        dx: (px as i32 - w as i32) / 2,
        dy: (px as i32 - h as i32) / 2,
    }
}

/// Pixel rectangle of a normalized crop, clamped inside the image, at least 1×1.
pub fn crop_rect(src_w: u32, src_h: u32, crop: Crop) -> Rect {
    let clamp = |v: f32| v.clamp(0.0, 1.0) as f64;
    let (fw, fh) = (src_w as f64, src_h as f64);
    let x = ((clamp(crop.x) * fw).round() as u32).min(src_w.saturating_sub(1));
    let y = ((clamp(crop.y) * fh).round() as u32).min(src_h.saturating_sub(1));
    let w = ((clamp(crop.w) * fw).round() as u32).clamp(1, src_w - x);
    let h = ((clamp(crop.h) * fh).round() as u32).clamp(1, src_h - y);
    Rect { x, y, w, h }
}

/// The largest centered square crop of an image, normalized (the GUI's default).
pub fn centered_square(src_w: u32, src_h: u32) -> Crop {
    let (w, h) = (src_w.max(1) as f32, src_h.max(1) as f32);
    if w >= h {
        let cw = h / w;
        Crop {
            x: (1.0 - cw) / 2.0,
            y: 0.0,
            w: cw,
            h: 1.0,
        }
    } else {
        let ch = w / h;
        Crop {
            x: 0.0,
            y: (1.0 - ch) / 2.0,
            w: 1.0,
            h: ch,
        }
    }
}

/// The gap between neighbouring keys' screens, in key widths: what hides
/// under the faceplate bar between two pictures. Measured on an MK.2: a
/// 3.6 mm bar plus about 1 mm of cap border either side, between 14.3 mm
/// screens (5.6 / 14.3). The XL and Mini use it too, unmeasured.
pub const KEY_GAP: f32 = 0.39;

/// Width over height of a block of `cols`×`rows` keys with `gap` (in key
/// widths, 0 for none) between neighbours: the shape to crop a picture to
/// before slicing it across them.
pub fn slice_aspect(cols: u8, rows: u8, gap: f32) -> f32 {
    let span = |n: u8| {
        let n = f32::from(n.max(1));
        n + (n - 1.0) * gap.max(0.0)
    };
    span(cols) / span(rows)
}

/// Split `crop` (the whole block's part of the picture, normalized) into one
/// crop per key, row by row. With a `gap`, the strips under the gaps are
/// skipped, so the picture seems to sit behind the faceplate; with 0 every
/// pixel lands on a key. Cropped to [`slice_aspect`], each slice is square.
pub fn slice_crop(crop: Crop, cols: u8, rows: u8, gap: f32) -> Vec<Crop> {
    let gap = gap.max(0.0);
    let (cols, rows) = (cols.max(1), rows.max(1));
    let span = |n: u8| f32::from(n) + f32::from(n - 1) * gap;
    let kw = crop.w / span(cols);
    let kh = crop.h / span(rows);
    let mut out = Vec::with_capacity(usize::from(cols) * usize::from(rows));
    for r in 0..rows {
        for c in 0..cols {
            let x = (crop.x + f32::from(c) * (1.0 + gap) * kw).clamp(0.0, 1.0);
            let y = (crop.y + f32::from(r) * (1.0 + gap) * kh).clamp(0.0, 1.0);
            out.push(Crop {
                x,
                y,
                w: kw.min(1.0 - x),
                h: kh.min(1.0 - y),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slice_aspect_counts_the_gaps() {
        assert_eq!(slice_aspect(3, 2, 0.0), 1.5);
        assert_eq!(slice_aspect(1, 1, KEY_GAP), 1.0);
        // 3 keys and 2 half-key gaps across, 2 keys and 1 gap down.
        assert_eq!(slice_aspect(3, 2, 0.5), 4.0 / 2.5);
    }

    #[test]
    fn slices_tile_the_crop_and_skip_the_gaps() {
        let whole = Crop {
            x: 0.1,
            y: 0.2,
            w: 0.8,
            h: 0.6,
        };
        let near = |a: f32, b: f32| (a - b).abs() < 1e-6;
        // No gap: quarters that meet edge to edge, row by row.
        let s = slice_crop(whole, 2, 2, 0.0);
        assert_eq!(s.len(), 4);
        assert!(near(s[0].x, 0.1) && near(s[0].w, 0.4) && near(s[0].h, 0.3));
        assert!(near(s[1].x, 0.5) && near(s[1].y, 0.2), "{:?}", s[1]);
        assert!(near(s[2].x, 0.1) && near(s[2].y, 0.5), "{:?}", s[2]);
        // A gap of a whole key: 3 units across, keys on the first and last.
        let s = slice_crop(whole, 2, 1, 1.0);
        assert!(near(s[0].w, 0.8 / 3.0));
        assert!(near(s[1].x, 0.1 + 2.0 * 0.8 / 3.0));
        assert!(near(s[1].x + s[1].w, 0.9), "ends at the crop's edge");
        for c in s {
            c.validate().unwrap();
        }
    }

    #[test]
    fn slices_of_a_block_shaped_crop_are_square() {
        let (w, h) = (1000.0f32, 400.0f32);
        let a = slice_aspect(5, 3, KEY_GAP);
        // The biggest centred crop of that shape.
        let (cw, ch) = if w / h > a { (h * a, h) } else { (w, w / a) };
        let crop = Crop {
            x: (w - cw) / 2.0 / w,
            y: (h - ch) / 2.0 / h,
            w: cw / w,
            h: ch / h,
        };
        let s = slice_crop(crop, 5, 3, KEY_GAP);
        assert_eq!(s.len(), 15);
        for c in &s {
            assert!((c.w * w - c.h * h).abs() < 1e-2, "{c:?}");
            c.validate().unwrap();
        }
        let last = s[14];
        assert!((last.x + last.w - (crop.x + crop.w)).abs() < 1e-5);
        assert!((last.y + last.h - (crop.y + crop.h)).abs() < 1e-5);
    }

    #[test]
    fn cover_fills_and_centers_overflow() {
        assert_eq!(
            fit_plan(200, 100, 72, Fit::Cover),
            FitPlan {
                scaled_w: 144,
                scaled_h: 72,
                dx: -36,
                dy: 0
            }
        );
        assert_eq!(
            fit_plan(100, 300, 72, Fit::Cover),
            FitPlan {
                scaled_w: 72,
                scaled_h: 216,
                dx: 0,
                dy: -72
            }
        );
    }

    #[test]
    fn contain_letterboxes() {
        assert_eq!(
            fit_plan(200, 100, 72, Fit::Contain),
            FitPlan {
                scaled_w: 72,
                scaled_h: 36,
                dx: 0,
                dy: 18
            }
        );
        assert_eq!(
            fit_plan(10, 10, 72, Fit::Contain),
            FitPlan {
                scaled_w: 72,
                scaled_h: 72,
                dx: 0,
                dy: 0
            }
        );
    }

    #[test]
    fn stretch_ignores_aspect() {
        assert_eq!(
            fit_plan(500, 3, 72, Fit::Stretch),
            FitPlan {
                scaled_w: 72,
                scaled_h: 72,
                dx: 0,
                dy: 0
            }
        );
    }

    #[test]
    fn extreme_aspect_never_collapses() {
        let p = fit_plan(10_000, 1, 72, Fit::Contain);
        assert_eq!((p.scaled_w, p.scaled_h), (72, 1));
        let p = fit_plan(1, 10_000, 72, Fit::Cover);
        assert!(p.scaled_w >= 72 && p.scaled_h >= 72);
    }

    #[test]
    fn crop_rect_maps_and_clamps() {
        let r = crop_rect(
            400,
            200,
            Crop {
                x: 0.25,
                y: 0.5,
                w: 0.5,
                h: 0.5,
            },
        );
        assert_eq!(
            r,
            Rect {
                x: 100,
                y: 100,
                w: 200,
                h: 100
            }
        );
        let r = crop_rect(
            10,
            10,
            Crop {
                x: 1.0,
                y: 1.0,
                w: 1.0,
                h: 1.0,
            },
        );
        assert_eq!(
            r,
            Rect {
                x: 9,
                y: 9,
                w: 1,
                h: 1
            }
        );
    }

    #[test]
    fn centered_square_crop() {
        let c = centered_square(200, 100);
        assert_eq!((c.x, c.y, c.w, c.h), (0.25, 0.0, 0.5, 1.0));
        let c = centered_square(100, 400);
        assert_eq!((c.x, c.y, c.w, c.h), (0.0, 0.375, 1.0, 0.25));
    }
}
