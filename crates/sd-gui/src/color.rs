//! Colour-picker maths: HSV ↔ RGB and the picker's gradient images.
//! Pure functions, so they're tested without a window.

use sd_proto::Color;

/// Hue in degrees `0..360`, saturation and value in `0..=1`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hsv {
    pub h: f32,
    pub s: f32,
    pub v: f32,
}

impl Hsv {
    pub fn from_color(c: Color) -> Hsv {
        let [r, g, b] = c.0.map(|x| f32::from(x) / 255.0);
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let d = max - min;
        let h = if d == 0.0 {
            0.0
        } else if max == r {
            60.0 * ((g - b) / d).rem_euclid(6.0)
        } else if max == g {
            60.0 * ((b - r) / d + 2.0)
        } else {
            60.0 * ((r - g) / d + 4.0)
        };
        Hsv {
            h,
            s: if max == 0.0 { 0.0 } else { d / max },
            v: max,
        }
    }

    pub fn to_color(self) -> Color {
        let h = self.h.rem_euclid(360.0) / 60.0;
        let (s, v) = (self.s.clamp(0.0, 1.0), self.v.clamp(0.0, 1.0));
        let c = v * s;
        let x = c * (1.0 - (h % 2.0 - 1.0).abs());
        let (r, g, b) = match h as u32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let m = v - c;
        let byte = |f: f32| ((f + m) * 255.0).round().clamp(0.0, 255.0) as u8;
        Color([byte(r), byte(g), byte(b)])
    }
}

/// The saturation (x, left to right) × value (y, top bright) square for
/// `hue`, as RGBA.
pub fn sv_square(hue: f32, side: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((side * side * 4) as usize);
    let max = (side - 1).max(1) as f32;
    for y in 0..side {
        for x in 0..side {
            let c = Hsv {
                h: hue,
                s: x as f32 / max,
                v: 1.0 - y as f32 / max,
            }
            .to_color();
            out.extend_from_slice(&[c.0[0], c.0[1], c.0[2], 255]);
        }
    }
    out
}

/// A horizontal hue rainbow, `w` × `h`, as RGBA.
pub fn hue_bar(w: u32, h: u32) -> Vec<u8> {
    let max = (w - 1).max(1) as f32;
    let row: Vec<u8> = (0..w)
        .flat_map(|x| {
            let c = Hsv {
                h: 360.0 * x as f32 / max,
                s: 1.0,
                v: 1.0,
            }
            .to_color();
            [c.0[0], c.0[1], c.0[2], 255]
        })
        .collect();
    row.repeat(h as usize)
}

/// Draw the picker's position markers into an RGBA image `w` wide: a ring
/// (white with a dark edge, visible on any colour) centred at (`cx`, `cy`).
pub fn draw_ring(rgba: &mut [u8], w: u32, cx: f32, cy: f32, r: f32) {
    let h = (rgba.len() / 4) as u32 / w;
    for y in 0..h {
        for x in 0..w {
            let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
            let px = if (d - r).abs() < 1.0 {
                Some(255)
            } else if (d - r).abs() < 2.0 {
                Some(0)
            } else {
                None
            };
            if let Some(v) = px {
                let i = ((y * w + x) * 4) as usize;
                rgba[i..i + 3].copy_from_slice(&[v, v, v]);
            }
        }
    }
}

/// A vertical tick across a hue bar at `x`.
pub fn draw_tick(rgba: &mut [u8], w: u32, x: f32) {
    let h = (rgba.len() / 4) as u32 / w;
    let x = x.round() as i64;
    for y in 0..h {
        for (dx, v) in [(-2, 0u8), (-1, 255), (0, 255), (1, 255), (2, 0)] {
            let xx = x + dx;
            if (0..i64::from(w)).contains(&xx) {
                let i = ((y as i64 * i64::from(w) + xx) * 4) as usize;
                rgba[i..i + 3].copy_from_slice(&[v, v, v]);
            }
        }
    }
}

/// Where `p` (widget-relative, in px) falls in a `side`-px square, as
/// (saturation, value).
pub fn sv_at(x: f32, y: f32, side: f32) -> (f32, f32) {
    let f = |a: f32| (a / side).clamp(0.0, 1.0);
    (f(x), 1.0 - f(y))
}

/// Hue at `x` along a `w`-px bar.
pub fn hue_at(x: f32, w: f32) -> f32 {
    (x / w).clamp(0.0, 1.0) * 359.99
}

/// Starting points: status colours first, then neutrals.
pub const SWATCHES: [Color; 14] = [
    Color([0xd0, 0x20, 0x20]),
    Color([0xe0, 0x70, 0x10]),
    Color([0xe0, 0xc0, 0x20]),
    Color([0x20, 0xa0, 0x40]),
    Color([0x10, 0xa0, 0xa0]),
    Color([0x20, 0x60, 0xd0]),
    Color([0x70, 0x40, 0xc0]),
    Color([0xd0, 0x40, 0xa0]),
    Color([0xff, 0xff, 0xff]),
    Color([0xc0, 0xc0, 0xc0]),
    Color([0x80, 0x80, 0x80]),
    Color([0x40, 0x40, 0x40]),
    Color([0x20, 0x20, 0x20]),
    Color([0x00, 0x00, 0x00]),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_round_trips_every_swatch_and_more() {
        let mut colors = SWATCHES.to_vec();
        for i in 0..=255u8 {
            colors.push(Color([i, 255 - i, i / 2]));
        }
        for c in colors {
            assert_eq!(Hsv::from_color(c).to_color(), c, "{c}");
        }
    }

    #[test]
    fn known_values() {
        let red = Hsv::from_color(Color([255, 0, 0]));
        assert_eq!((red.h, red.s, red.v), (0.0, 1.0, 1.0));
        let blue = Hsv::from_color(Color([0, 0, 255]));
        assert_eq!(blue.h, 240.0);
        let grey = Hsv::from_color(Color([128, 128, 128]));
        assert_eq!(grey.s, 0.0);
        assert_eq!(
            Hsv {
                h: 120.0,
                s: 1.0,
                v: 0.5
            }
            .to_color(),
            Color([0, 128, 0])
        );
    }

    #[test]
    fn gradients_have_the_right_corners() {
        let side = 10;
        let sq = sv_square(0.0, side);
        assert_eq!(sq.len(), (side * side * 4) as usize);
        assert_eq!(&sq[..4], &[255, 255, 255, 255], "top-left: white");
        let tr = ((side - 1) * 4) as usize;
        assert_eq!(&sq[tr..tr + 4], &[255, 0, 0, 255], "top-right: pure hue");
        let bl = ((side - 1) * side * 4) as usize;
        assert_eq!(&sq[bl..bl + 3], &[0, 0, 0], "bottom: black");
        let bar = hue_bar(7, 2);
        assert_eq!(bar.len(), 7 * 2 * 4);
        assert_eq!(&bar[..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn markers_draw_where_asked() {
        let mut img = vec![10u8; 20 * 20 * 4];
        draw_ring(&mut img, 20, 10.0, 10.0, 5.0);
        let at = |x: usize, y: usize| img[(y * 20 + x) * 4];
        assert_eq!(at(15, 10), 255, "on the ring");
        assert_eq!(at(10, 10), 10, "centre untouched");
        let mut bar = vec![10u8; 10 * 2 * 4];
        draw_tick(&mut bar, 10, 0.0);
        assert_eq!((bar[0], bar[4]), (255, 255), "tick, light core");
        assert_eq!(bar[8], 0, "dark edge");
        assert_eq!(bar[3 * 4], 10, "untouched");
    }

    #[test]
    fn positions_clamp() {
        assert_eq!(sv_at(-5.0, 500.0, 100.0), (0.0, 0.0));
        assert_eq!(sv_at(50.0, 25.0, 100.0), (0.5, 0.75));
        assert_eq!(hue_at(200.0, 100.0), 359.99);
    }
}
