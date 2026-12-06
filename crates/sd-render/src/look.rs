//! Drawing a live tile with a [`Look`](sd_proto::Look): background, then each
//! element in order (text from a template, bars, icons), then the label.

use std::collections::{BTreeMap, HashMap};

use image::{imageops, Rgb, RgbImage, RgbaImage};
use sd_proto::look::{format_template, paint, Align, Element, Look};
use sd_proto::{AssetId, Color, Fit, Rule, StateValue, TileState};

use crate::decode::Decoded;
use crate::text;
use crate::tile::{draw_label, fit_image, grey_out, rgb, LiveLook, RenderedTile, MARGIN};

/// The empty part of a bar when the look doesn't say.
pub const TRACK: Color = Color([60, 60, 60]);

/// Everything a look is drawn from.
pub struct LookInput<'a> {
    pub look: &'a Look,
    /// The pushed (or source) state; `None`: nothing yet.
    pub state: Option<&'a TileState>,
    /// The pushed image, decoded.
    pub state_image: Option<&'a Decoded>,
    /// The first rule that matched.
    pub rule: Option<&'a Rule>,
    pub rule_icon: Option<&'a Decoded>,
    /// Icons the look's elements name, by asset id.
    pub icons: &'a HashMap<AssetId, Decoded>,
    /// The tile's resting icon/background, label and staleness.
    pub tile: LiveLook<'a>,
}

/// Draw `input` on a `px` key.
pub fn render_look(px: u32, input: &LookInput<'_>) -> RenderedTile {
    let LookInput {
        look,
        state,
        state_image,
        rule,
        rule_icon,
        icons,
        tile,
    } = input;
    let value = |name: &str| -> Option<StateValue> {
        if name == "title" {
            if let Some(t) = rule.and_then(|r| r.text.clone()) {
                return Some(StateValue::Text(t));
            }
        }
        state.and_then(|s| s.lookup(name))
    };
    // The look's colours, its thresholds, then the rule's.
    let mut colors: BTreeMap<String, Color> = look.colors_for(value);
    if let Some(r) = rule {
        colors.extend(r.colors.iter().map(|(k, v)| (k.clone(), *v)));
    }
    let fg = rule
        .and_then(|r| r.fg)
        .or(state.and_then(|s| s.fg))
        .or(colors.get("fg").copied())
        .unwrap_or(Color::WHITE);
    let paint_or = |p: &Option<String>, default: Color| {
        p.as_deref()
            .and_then(|p| paint(p, &colors))
            .unwrap_or(default)
    };
    let bg = rule
        .and_then(|r| r.bg)
        .or(state.and_then(|s| s.bg))
        .or(look.bg.as_deref().and_then(|p| paint(p, &colors)))
        .or(tile.bg)
        .unwrap_or(Color::BLACK);
    // The tile's own picture: a rule's icon, the pushed image, the resting icon.
    let (picture, fit) = match (rule_icon, state_image, tile.icon) {
        (Some(i), _, _) => (Some(*i), Fit::Contain),
        (None, Some(i), _) => (Some(*i), Fit::Cover),
        (None, None, Some(i)) => (Some(i), Fit::Contain),
        _ => (None, Fit::Contain),
    };
    let tint = rule.and_then(|r| r.tint);
    let tinted = |img: &RgbaImage, t: Option<Color>| match t {
        Some(c) => crate::svg::tint(img, c),
        None => img.clone(),
    };
    let has_icon_element = look
        .elements
        .iter()
        .any(|e| matches!(e, Element::Icon { .. }));
    let mut img = match picture.filter(|_| !has_icon_element) {
        // No icon element: the tile's picture fills the key, as in the classic layout.
        Some(p) => fit_image(&tinted(p.first(), tint), px, fit, bg, None),
        None => RgbImage::from_pixel(px, px, rgb(bg)),
    };
    let pxf = px as f32;
    let scale = pxf / 72.0;
    let at = |pct: f32| pct / 100.0 * pxf;
    for e in &look.elements {
        match e {
            Element::Text {
                text: t,
                y,
                size,
                color,
                align,
            } => {
                // A template whose values are all missing draws nothing (the
                // meter's detail line on a source that has none).
                let names = sd_proto::look::template_names(t);
                if !names.is_empty() && names.iter().all(|n| value(n).is_none()) {
                    continue;
                }
                let s = format_template(t, value);
                if s.trim().is_empty() {
                    continue;
                }
                let size = size * scale;
                let max_w = pxf - 2.0 * MARGIN;
                let (s, size) = text::fit_text(&s, size, (size * 0.6).max(6.0), max_w);
                let w = text::text_width(&s, size);
                let x = match align {
                    Align::Left => MARGIN,
                    Align::Center => (pxf - w) / 2.0,
                    Align::Right => pxf - MARGIN - w,
                };
                text::draw_shadowed(&mut img, &s, size, x, at(*y), rgb(paint_or(color, fg)));
            }
            Element::Bar {
                value: name,
                min,
                max,
                y,
                height,
                color,
                track,
            } => {
                let Some(v) = value(name).and_then(|v| v.as_number()) else {
                    continue;
                };
                let frac = ((v - min) / (max - min)).clamp(0.0, 1.0) as f32;
                let (x0, x1) = (MARGIN, pxf - MARGIN);
                let (y0, y1) = (at(*y), (at(*y) + at(*height)).min(pxf));
                let filled = x0 + (x1 - x0) * frac;
                let (on, off) = (rgb(paint_or(color, fg)), rgb(paint_or(track, TRACK)));
                fill(&mut img, x0, y0, x1, y1, off);
                fill(&mut img, x0, y0, filled, y1, on);
            }
            Element::Icon {
                icon,
                x,
                y,
                size,
                tint: t,
            } => {
                let src = match icon {
                    Some(id) => icons.get(id).map(|d| d.first()),
                    None => picture.map(|p| p.first()),
                };
                let Some(src) = src else { continue };
                // A rule's tint applies to the tile's own picture; the
                // element's tint (a colour or a name) to any icon.
                let t = t
                    .as_deref()
                    .and_then(|p| paint(p, &colors))
                    .or(if icon.is_none() { tint } else { None });
                let side = at(*size).round().max(1.0) as u32;
                let left = at(*x) - side as f32 / 2.0;
                overlay_contain(&mut img, &tinted(src, t), left, at(*y), side);
            }
        }
    }
    if let Some(l) = tile.label {
        draw_label(&mut img, l);
    }
    if tile.stale && state.is_some() {
        grey_out(&mut img);
    }
    RenderedTile::still(img)
}

fn fill(img: &mut RgbImage, x0: f32, y0: f32, x1: f32, y1: f32, c: Rgb<u8>) {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let (x0, x1) = (
        x0.round().clamp(0.0, w) as u32,
        x1.round().clamp(0.0, w) as u32,
    );
    let (y0, y1) = (
        y0.round().clamp(0.0, h) as u32,
        y1.round().clamp(0.0, h) as u32,
    );
    for y in y0..y1 {
        for x in x0..x1 {
            img.put_pixel(x, y, c);
        }
    }
}

/// Scale `src` to fit a `side` square (keeping its shape) and blend it in,
/// the square's top-left at (`left`, `top`).
fn overlay_contain(img: &mut RgbImage, src: &RgbaImage, left: f32, top: f32, side: u32) {
    let (sw, sh) = (src.width().max(1) as f32, src.height().max(1) as f32);
    let k = side as f32 / sw.max(sh);
    let (w, h) = (
        ((sw * k).round() as u32).max(1),
        ((sh * k).round() as u32).max(1),
    );
    let scaled = imageops::resize(src, w, h, imageops::FilterType::Triangle);
    let ox = left + (side - w) as f32 / 2.0;
    let oy = top + (side - h) as f32 / 2.0;
    for (sx, sy, p) in scaled.enumerate_pixels() {
        let (x, y) = (ox + sx as f32, oy + sy as f32);
        if x < 0.0 || y < 0.0 || x >= img.width() as f32 || y >= img.height() as f32 {
            continue;
        }
        let a = f32::from(p[3]) / 255.0;
        if a == 0.0 {
            continue;
        }
        let d = img.get_pixel_mut(x as u32, y as u32);
        for i in 0..3 {
            d[i] = (f32::from(p[i]) * a + f32::from(d[i]) * (1.0 - a)).round() as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sd_proto::look::builtin_looks;

    fn mem_state(percent: f64) -> TileState {
        let mut s = TileState {
            title: Some("RAM".into()),
            value: Some(StateValue::Number(percent)),
            ..Default::default()
        };
        s.fields
            .insert("percent".into(), StateValue::Number(percent));
        s.fields
            .insert("detail".into(), StateValue::Text("9.8 of 16 GB".into()));
        s
    }

    fn draw(look: &Look, state: &TileState, rule: Option<&Rule>) -> RgbImage {
        let icons = HashMap::new();
        render_look(
            72,
            &LookInput {
                look,
                state: Some(state),
                state_image: None,
                rule,
                rule_icon: None,
                icons: &icons,
                tile: LiveLook::default(),
            },
        )
        .first()
        .clone()
    }

    #[test]
    fn a_meter_fills_its_bar_and_a_rule_recolours_the_accent() {
        let lib = builtin_looks();
        let meter = &lib["meter"];
        let img = draw(meter, &mem_state(50.0), None);
        // The bar (y 84..95 %): filled left of the middle, track to the right.
        let y = (0.89 * 72.0) as u32;
        assert_eq!(img.get_pixel(10, y).0, [0x40, 0xc0, 0x70]);
        assert_eq!(img.get_pixel(62, y).0, TRACK.0);
        let red = Rule {
            min: Some(95.0),
            field: Some("percent".into()),
            colors: BTreeMap::from([("accent".to_string(), Color([0xe0, 0x20, 0x20]))]),
            ..Default::default()
        };
        let img = draw(meter, &mem_state(97.0), Some(&red));
        assert_eq!(img.get_pixel(10, y).0, [0xe0, 0x20, 0x20]);
    }

    #[test]
    fn the_meters_thresholds_turn_it_yellow_then_red() {
        let lib = builtin_looks();
        let y = (0.89 * 72.0) as u32;
        let at = |p: f64| draw(&lib["meter"], &mem_state(p), None).get_pixel(10, y).0;
        assert_eq!(at(50.0), [0x40, 0xc0, 0x70]);
        assert_eq!(at(80.0), [0xe0, 0xc0, 0x00]);
        assert_eq!(at(95.0), [0xe0, 0x30, 0x30]);
        // A rule still has the last word.
        let blue = Rule {
            colors: BTreeMap::from([("accent".to_string(), Color([0, 0, 0xff]))]),
            ..Default::default()
        };
        let img = draw(&lib["meter"], &mem_state(95.0), Some(&blue));
        assert_eq!(img.get_pixel(10, y).0, [0, 0, 0xff]);
    }

    #[test]
    fn missing_values_draw_nothing_and_text_stays_inside() {
        let lib = builtin_looks();
        // No `percent`: no bar, and the big number shows "–%" rather than panic.
        let img = draw(&lib["meter"], &TileState::default(), None);
        let y = (0.89 * 72.0) as u32;
        assert_eq!(img.get_pixel(10, y).0, [0, 0, 0]);
        let long = Look {
            elements: vec![Element::Text {
                text: "a very long text that cannot fit".into(),
                y: 90.0,
                size: 40.0,
                color: Some("#ff0000".into()),
                align: Align::Right,
            }],
            ..Default::default()
        };
        let _ = draw(&long, &TileState::default(), None); // must not panic off the edge
    }
}
