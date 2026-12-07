//! Whole-key rendering for visual and live tiles.

use std::time::Duration;

use image::{imageops, Rgb, RgbImage, RgbaImage};
use sd_proto::{Color, Content, Crop, Fit, Label, LabelPosition, TileState};

use crate::decode::Decoded;
use crate::geometry::{crop_rect, fit_plan};
use crate::text;

/// A rendered key: one frame for stills, several (with delays) for GIFs.
#[derive(Debug, Clone)]
pub struct RenderedTile {
    pub frames: Vec<(RgbImage, Duration)>,
}

impl RenderedTile {
    pub fn still(img: RgbImage) -> Self {
        RenderedTile {
            frames: vec![(img, Duration::ZERO)],
        }
    }

    pub fn is_animated(&self) -> bool {
        self.frames.len() > 1
    }

    pub fn first(&self) -> &RgbImage {
        &self.frames[0].0
    }
}

pub(crate) fn rgb(c: Color) -> Rgb<u8> {
    Rgb(c.0)
}

/// Crop (optional), fit into a `px` square over `bg`, alpha-composited.
pub fn fit_image(src: &RgbaImage, px: u32, fit: Fit, bg: Color, crop: Option<Crop>) -> RgbImage {
    let cropped;
    let src = match crop {
        Some(c) => {
            let r = crop_rect(src.width(), src.height(), c);
            cropped = imageops::crop_imm(src, r.x, r.y, r.w, r.h).to_image();
            &cropped
        }
        None => src,
    };
    let plan = fit_plan(src.width(), src.height(), px, fit);
    let scaled = if (plan.scaled_w, plan.scaled_h) == (src.width(), src.height()) {
        src.clone()
    } else {
        imageops::resize(
            src,
            plan.scaled_w,
            plan.scaled_h,
            imageops::FilterType::Lanczos3,
        )
    };
    let mut out = RgbImage::from_pixel(px, px, rgb(bg));
    for y in 0..px {
        let sy = y as i32 - plan.dy;
        if sy < 0 || sy >= plan.scaled_h as i32 {
            continue;
        }
        for x in 0..px {
            let sx = x as i32 - plan.dx;
            if sx < 0 || sx >= plan.scaled_w as i32 {
                continue;
            }
            let s = scaled.get_pixel(sx as u32, sy as u32).0;
            let a = s[3] as u32;
            let d = out.get_pixel_mut(x, y);
            for i in 0..3 {
                d.0[i] = ((s[i] as u32 * a + d.0[i] as u32 * (255 - a) + 127) / 255) as u8;
            }
        }
    }
    out
}

pub(crate) const MARGIN: f32 = 3.0;

pub(crate) fn draw_label(img: &mut RgbImage, label: &Label) {
    let lines: Vec<&str> = label
        .text
        .lines()
        .filter(|l| !l.is_empty())
        .take(3)
        .collect();
    if lines.is_empty() {
        return;
    }
    let px = img.width() as f32;
    let max_w = px - 2.0 * MARGIN;
    // One size for the whole label: the smallest any line needs.
    let size = lines
        .iter()
        .map(|l| text::fit_text(l, label.size, 8.0, max_w).1)
        .fold(label.size, f32::min);
    let lh = text::line_height(size);
    let block = lh * lines.len() as f32;
    let top = match label.position {
        LabelPosition::Top => MARGIN,
        LabelPosition::Middle => (px - block) / 2.0,
        LabelPosition::Bottom => px - MARGIN - block,
    };
    for (i, l) in lines.iter().enumerate() {
        let (t, s) = text::fit_text(l, size, 8.0, max_w);
        text::draw_centered(img, &t, s, top + lh * i as f32, rgb(label.color));
    }
}

/// Render a visual tile. `image` is the decoded asset (None = background only).
pub fn render_visual(
    px: u32,
    content: &Content,
    label: Option<&Label>,
    image: Option<&Decoded>,
) -> RenderedTile {
    let (fit, bg, crop, tint) = match content {
        Content::Visual {
            fit,
            bg,
            crop,
            tint,
            ..
        } => (*fit, *bg, *crop, *tint),
        Content::Live { .. } => (Fit::Cover, Color::BLACK, None, None),
    };
    let paint = |src| painted(src, tint);
    let finish = |mut img: RgbImage| {
        if let Some(l) = label {
            draw_label(&mut img, l);
        }
        img
    };
    match image {
        None => RenderedTile::still(finish(RgbImage::from_pixel(px, px, rgb(bg)))),
        Some(Decoded::Still(src)) => {
            RenderedTile::still(finish(fit_image(&paint(src), px, fit, bg, crop)))
        }
        Some(Decoded::Animated(frames)) => RenderedTile {
            frames: frames
                .iter()
                .map(|f| {
                    (
                        finish(fit_image(&paint(&f.image), px, fit, bg, crop)),
                        f.delay,
                    )
                })
                .collect(),
        },
    }
}

/// `src` in the image colour `tint`, if one is set (an icon's shape filled
/// with it).
fn painted(src: &RgbaImage, tint: Option<Color>) -> std::borrow::Cow<'_, RgbaImage> {
    match tint {
        Some(c) => std::borrow::Cow::Owned(crate::svg::tint(src, c)),
        None => std::borrow::Cow::Borrowed(src),
    }
}

/// Render a live tile from pushed state. `image` is the decoded `state.image`.
///
/// Layout (72px): optional image as background (cover); title at the top;
/// up to 4 lines below it; progress bar along the bottom.
pub fn render_live(
    px: u32,
    state: &TileState,
    image: Option<&Decoded>,
    label: Option<&Label>,
) -> RenderedTile {
    render_live_fit(px, state, image.map(|d| (d.first(), Fit::Cover)), label)
}

/// A live tile's own look, from the profile: what it shows before anything
/// is pushed and whenever no rule says otherwise.
#[derive(Debug, Default, Clone, Copy)]
pub struct LiveLook<'a> {
    /// The resting icon; a matching rule's icon replaces it.
    pub icon: Option<&'a Decoded>,
    /// The resting background; pushed state and rules override it.
    pub bg: Option<Color>,
    /// The icons' colour when the rule has no tint (not a pushed picture's).
    pub tint: Option<Color>,
    pub label: Option<&'a Label>,
    /// The state is old (see `stale_after_secs`) or restored from before a
    /// restart: draw it greyed out, so it isn't mistaken for current.
    pub stale: bool,
}

/// Grey a rendered key out: mostly desaturated, and dimmed.
pub fn grey_out(img: &mut RgbImage) {
    for p in img.pixels_mut() {
        let [r, g, b] = p.0.map(f32::from);
        let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let f = |c: f32| ((c * 0.25 + l * 0.75) * 0.5).round() as u8;
        p.0 = [f(r), f(g), f(b)];
    }
}

/// The grey a live tile's id is drawn in while it waits for its first push.
pub const WAITING_FG: Color = Color([110, 110, 110]);

/// A live tile (see `sd_proto::rules`). Layers, last wins: the tile's
/// `look`, the pushed `state` (`None` = nothing pushed yet) and its image,
/// then the matched `rule`'s colours, text and `rule_icon`. A rule's tint
/// recolours whichever picture ends up shown. With nothing at all to draw,
/// the tile shows its `id` in grey, so a waiting tile is never just black.
pub fn render_live_tile(
    px: u32,
    id: &str,
    look: LiveLook<'_>,
    state: Option<&TileState>,
    state_image: Option<&Decoded>,
    rule: Option<&sd_proto::Rule>,
    rule_icon: Option<&Decoded>,
) -> RenderedTile {
    let empty = TileState::default();
    let base = state.unwrap_or(&empty);
    let mut st = match rule {
        Some(r) => r.apply(base),
        None => base.clone(),
    };
    if st.bg.is_none() {
        st.bg = look.bg;
    }
    let (picture, fit) = match (rule_icon, state_image, look.icon) {
        (Some(i), _, _) => (Some(i), Fit::Contain),
        (None, Some(i), _) => (Some(i), Fit::Cover),
        (None, None, Some(i)) => (Some(i), Fit::Contain),
        (None, None, None) => (None, Fit::Contain),
    };
    let nothing = picture.is_none()
        && look.label.is_none()
        && st.title.as_deref().is_none_or(str::is_empty)
        && st.lines.is_empty()
        && st.progress.is_none();
    if state.is_none() && nothing {
        st.title = Some(id.to_string());
        st.fg = st.fg.or(Some(WAITING_FG));
    }
    let icon_tint = rule.and_then(|r| r.tint).or(look
        .tint
        .filter(|_| rule_icon.is_some() || state_image.is_none()));
    let tinted = match (picture, icon_tint) {
        (Some(d), Some(c)) => Some(crate::svg::tint(d.first(), c)),
        _ => None,
    };
    let image = match (&tinted, picture) {
        (Some(t), _) => Some((t, fit)),
        (None, Some(d)) => Some((d.first(), fit)),
        (None, None) => None,
    };
    let mut out = render_live_fit(px, &st, image, look.label);
    if look.stale && state.is_some() {
        for (img, _) in &mut out.frames {
            grey_out(img);
        }
    }
    out
}

fn render_live_fit(
    px: u32,
    state: &TileState,
    image: Option<(&RgbaImage, Fit)>,
    label: Option<&Label>,
) -> RenderedTile {
    let bg = state.bg.unwrap_or(Color::BLACK);
    let fg = rgb(state.fg.unwrap_or(Color::WHITE));
    let mut img = match image {
        Some((src, fit)) => fit_image(src, px, fit, bg, None),
        None => RgbImage::from_pixel(px, px, rgb(bg)),
    };
    let pxf = px as f32;
    let max_w = pxf - 2.0 * MARGIN;
    let bar_h = (pxf / 9.0).round();
    let bottom = if state.progress.is_some() {
        pxf - MARGIN - bar_h - 2.0
    } else {
        pxf - MARGIN
    };
    let mut y = MARGIN;
    if let Some(title) = state.title.as_deref().filter(|t| !t.is_empty()) {
        let (t, s) = text::fit_text(title, 15.0, 9.0, max_w);
        text::draw_centered(&mut img, &t, s, y, fg);
        y += text::line_height(s) + 1.0;
    }
    for line in &state.lines {
        let (t, s) = text::fit_text(&line.text, 12.0, 8.0, max_w);
        let lh = text::line_height(s);
        if y + lh > bottom + 1.0 {
            break;
        }
        text::draw_centered(&mut img, &t, s, y, line.color.map(rgb).unwrap_or(fg));
        y += lh;
    }
    if let Some(p) = state.progress {
        draw_progress(&mut img, p, bar_h as u32, fg);
    }
    if let Some(l) = label {
        draw_label(&mut img, l);
    }
    RenderedTile::still(img)
}

fn draw_progress(img: &mut RgbImage, p: f32, bar_h: u32, fg: Rgb<u8>) {
    let px = img.width();
    let m = MARGIN as u32;
    let (x0, x1) = (m, px - m);
    let (y0, y1) = (px - m - bar_h, px - m);
    let filled = x0 + ((x1 - x0) as f32 * p.clamp(0.0, 1.0)).round() as u32;
    for y in y0..y1 {
        for x in x0..x1 {
            let c = if x < filled { fg } else { Rgb([60, 60, 60]) };
            img.put_pixel(x, y, c);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn contain_letterboxes_on_bg() {
        let src = RgbaImage::from_pixel(200, 100, Rgba([255, 0, 0, 255]));
        let out = fit_image(&src, 72, Fit::Contain, Color([0, 0, 255]), None);
        assert_eq!(out.get_pixel(36, 2).0, [0, 0, 255], "top bar is bg");
        assert_eq!(out.get_pixel(36, 36).0, [255, 0, 0]);
    }

    #[test]
    fn crop_selects_region() {
        // Left half red, right half green; crop the right half.
        let src = RgbaImage::from_fn(100, 100, |x, _| {
            if x < 50 {
                Rgba([255, 0, 0, 255])
            } else {
                Rgba([0, 255, 0, 255])
            }
        });
        let out = fit_image(
            &src,
            72,
            Fit::Cover,
            Color::BLACK,
            Some(Crop {
                x: 0.5,
                y: 0.0,
                w: 0.5,
                h: 1.0,
            }),
        );
        assert_eq!(out.get_pixel(36, 36).0, [0, 255, 0]);
        assert!(out.get_pixel(1, 36).0[1] > 200);
    }

    #[test]
    fn transparency_composites_over_bg() {
        let src = RgbaImage::from_pixel(72, 72, Rgba([255, 255, 255, 0]));
        let out = fit_image(&src, 72, Fit::Cover, Color([10, 20, 30]), None);
        assert_eq!(out.get_pixel(5, 5).0, [10, 20, 30]);
    }

    #[test]
    fn progress_bar_fills_proportionally() {
        let s = TileState {
            progress: Some(0.5),
            fg: Some(Color([0, 255, 0])),
            ..Default::default()
        };
        let out = render_live(72, &s, None, None);
        let img = out.first();
        assert_eq!(img.get_pixel(10, 66).0, [0, 255, 0]);
        assert_eq!(img.get_pixel(60, 66).0, [60, 60, 60]);
    }

    #[test]
    fn a_live_tiles_icon_colour_fills_its_resting_icon() {
        let icon = Decoded::Still(
            crate::svg::rasterize(crate::icons::get("stop").unwrap().as_bytes(), 72).unwrap(),
        );
        let look = |tint| LiveLook {
            icon: Some(&icon),
            tint,
            ..Default::default()
        };
        let draw = |l| render_live_tile(72, "t", l, None, None, None, None);
        assert_eq!(draw(look(None)).first().get_pixel(36, 36).0, [0, 0, 0]);
        let white = draw(look(Some(Color::WHITE)));
        assert_eq!(white.first().get_pixel(36, 36).0, [255, 255, 255]);
    }

    #[test]
    fn an_image_colour_fills_an_icon() {
        let icon = Decoded::Still(
            crate::svg::rasterize(crate::icons::get("stop").unwrap().as_bytes(), 72).unwrap(),
        );
        let plain = render_visual(72, &Content::default_visual(), None, Some(&icon));
        assert!(
            plain.first().pixels().all(|p| p.0 == [0, 0, 0]),
            "a black icon on black: invisible"
        );
        let mut c = Content::default_visual();
        if let Content::Visual { tint, .. } = &mut c {
            *tint = Some(Color::WHITE);
        }
        let painted = render_visual(72, &c, None, Some(&icon));
        assert_eq!(painted.first().get_pixel(36, 36).0, [255, 255, 255]);
        assert_eq!(
            painted.first().get_pixel(0, 0).0,
            [0, 0, 0],
            "background stays"
        );
    }

    #[test]
    fn animated_input_gives_animated_tile() {
        use crate::decode::Frame;
        let f = |c| Frame {
            image: RgbaImage::from_pixel(10, 10, Rgba([c, c, c, 255])),
            delay: Duration::from_millis(50),
        };
        let d = Decoded::Animated(vec![f(0), f(255)]);
        let t = render_visual(72, &Content::default_visual(), None, Some(&d));
        assert!(t.is_animated());
        assert_eq!(t.frames[1].1, Duration::from_millis(50));
        assert_eq!(t.frames[1].0.get_pixel(36, 36).0, [255, 255, 255]);
    }
}
