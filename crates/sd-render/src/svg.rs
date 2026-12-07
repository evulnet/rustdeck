//! SVG icons, rasterized with resvg (pure Rust), and tinting.
//!
//! SVGs can arrive over the LAN (a live tile's pushed image), so parsing is
//! locked down: no text (no font loading), and `href`s to files are never
//! followed. Only images embedded as `data:` URLs are drawn. Otherwise a
//! pushed SVG could pull a file off the daemon's disk onto the key.

use image::RgbaImage;
use resvg::{tiny_skia, usvg};
use sd_proto::Color;

use crate::RenderError;

/// SVGs are rasterized to fit this square, then fitted to the key like any image.
pub const SVG_RASTER_PX: u32 = 288;

/// Whether `bytes` look like an SVG document.
pub fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(1024)];
    let Ok(text) =
        std::str::from_utf8(head).or_else(|e| std::str::from_utf8(&head[..e.valid_up_to()]))
    else {
        return false;
    };
    let t = text.trim_start_matches('\u{feff}').trim_start();
    (t.starts_with("<svg") || t.starts_with("<?xml") || t.starts_with("<!--"))
        && text.contains("<svg")
}

fn options() -> usvg::Options<'static> {
    usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: usvg::ImageHrefResolver::default_data_resolver(),
            resolve_string: Box::new(|_href, _opts| None),
        },
        ..usvg::Options::default()
    }
}

/// Rasterize an SVG to fit `side`×`side`, keeping its aspect ratio.
pub fn rasterize(bytes: &[u8], side: u32) -> Result<RgbaImage, RenderError> {
    let tree = usvg::Tree::from_data(bytes, &options())
        .map_err(|e| RenderError(format!("bad SVG: {e}")))?;
    let size = tree.size();
    let scale = side as f32 / size.width().max(size.height());
    let w = ((size.width() * scale).round() as u32).clamp(1, side);
    let h = ((size.height() * scale).round() as u32).clamp(1, side);
    let mut pixmap =
        tiny_skia::Pixmap::new(w, h).ok_or_else(|| RenderError("SVG has no size".into()))?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let mut out = RgbaImage::new(w, h);
    for (dst, src) in out.pixels_mut().zip(pixmap.pixels()) {
        let c = src.demultiply();
        dst.0 = [c.red(), c.green(), c.blue(), c.alpha()];
    }
    Ok(out)
}

/// How strongly a colour wash covers an opaque image.
pub const WASH: f32 = 0.5;

/// Recolour an icon. An image with transparency keeps its shape (alpha) and
/// becomes `color`; an opaque one (a photo, any JPEG) gets a wash of `color`
/// over the whole picture, so its detail still shows.
pub fn tint(img: &RgbaImage, color: Color) -> RgbaImage {
    let shape = tint_effect(img) == TintEffect::Shape;
    let c = color.0.map(f32::from);
    let mut out = img.clone();
    for p in out.pixels_mut() {
        let [r, g, b, a] = p.0;
        p.0 = if shape {
            [color.0[0], color.0[1], color.0[2], a]
        } else {
            let mix = |v: u8, c: f32| (f32::from(v) * (1.0 - WASH) + c * WASH).round() as u8;
            [mix(r, c[0]), mix(g, c[1]), mix(b, c[2]), a]
        };
    }
    out
}

/// What [`tint`] will do to an image, so an editor can say so up front.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TintEffect {
    /// It has transparency: the shape is filled with the colour, and a
    /// background colour shows around it.
    Shape,
    /// It's opaque: the colour is washed over the whole picture, and it
    /// covers whatever background is behind it.
    Wash,
}

pub fn tint_effect(img: &RgbaImage) -> TintEffect {
    if img.pixels().any(|p| p.0[3] < 250) {
        TintEffect::Shape
    } else {
        TintEffect::Wash
    }
}

/// Whether a transparent image's visible pixels are all close to `bg`, so it
/// can't be seen on it (a black icon on a black key).
pub fn blends_in(img: &RgbaImage, bg: Color) -> bool {
    let b = bg.0.map(i32::from);
    let mut seen = false;
    for p in img.pixels() {
        let [r, g, bl, a] = p.0;
        if a < 128 {
            continue;
        }
        seen = true;
        let d = (i32::from(r) - b[0]).abs()
            + (i32::from(g) - b[1]).abs()
            + (i32::from(bl) - b[2]).abs();
        if d > 90 {
            return false;
        }
    }
    seen
}

/// Black or white, whichever stands out on `bg`: the colour an icon gets by
/// default.
pub fn contrast(bg: Color) -> Color {
    let [r, g, b] = bg.0.map(|c| f32::from(c) / 255.0);
    if 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.5 {
        Color::BLACK
    } else {
        Color::WHITE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_black_icon_blends_into_black_and_contrast_picks_the_other() {
        let icon = rasterize(crate::icons::get("check").unwrap().as_bytes(), 32).unwrap();
        assert!(blends_in(&icon, Color::BLACK));
        assert!(!blends_in(&icon, Color::WHITE));
        assert!(!blends_in(&tint(&icon, Color::WHITE), Color::BLACK));
        // Nothing visible: nothing to say.
        assert!(!blends_in(&RgbaImage::new(4, 4), Color::BLACK));
        assert_eq!(contrast(Color::BLACK), Color::WHITE);
        assert_eq!(contrast(Color([0x20, 0x40, 0xa0])), Color::WHITE);
        assert_eq!(contrast(Color([0xf0, 0xe0, 0x60])), Color::BLACK);
    }

    const CIRCLE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="20" viewBox="0 0 10 20">
        <circle cx="5" cy="10" r="5" fill="#ff0000"/></svg>"##;

    #[test]
    fn detects_svg() {
        assert!(looks_like_svg(CIRCLE.as_bytes()));
        assert!(looks_like_svg(
            b"<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\"/>"
        ));
        assert!(!looks_like_svg(b"\x89PNG\r\n\x1a\n"));
        assert!(!looks_like_svg(b"<html><body>no</body></html>"));
    }

    #[test]
    fn rasterizes_to_fit_keeping_aspect() {
        let img = rasterize(CIRCLE.as_bytes(), 100).unwrap();
        assert_eq!(img.dimensions(), (50, 100));
        assert_eq!(img.get_pixel(25, 50).0, [255, 0, 0, 255]);
        assert_eq!(
            img.get_pixel(0, 0).0[3],
            0,
            "outside the circle is transparent"
        );
        assert!(rasterize(b"<svg", 100).is_err());
    }

    #[test]
    fn file_references_are_never_followed() {
        // A readable image on disk, referenced by absolute path.
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("secret.png");
        image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 255, 0, 255]))
            .save(&png)
            .unwrap();
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="4" height="4">
               <image width="4" height="4" xlink:href="{}"/></svg>"#,
            png.display()
        );
        let img = rasterize(svg.as_bytes(), 4).unwrap();
        assert!(
            img.pixels().all(|p| p.0[3] == 0),
            "nothing drawn from the file"
        );

        // The same image embedded as a data: URL is drawn, so the check above
        // is meaningful (raster images do render in this build).
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD.encode(std::fs::read(&png).unwrap());
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="4" height="4">
               <image width="4" height="4" xlink:href="data:image/png;base64,{b64}"/></svg>"#
        );
        let img = rasterize(svg.as_bytes(), 4).unwrap();
        assert_eq!(img.get_pixel(2, 2).0, [0, 255, 0, 255]);
    }

    #[test]
    fn tint_effect_is_predicted() {
        let shape = rasterize(CIRCLE.as_bytes(), 20).unwrap();
        assert_eq!(tint_effect(&shape), TintEffect::Shape);
        let photo = RgbaImage::from_pixel(4, 4, image::Rgba([20, 20, 30, 255]));
        assert_eq!(tint_effect(&photo), TintEffect::Wash);
    }

    #[test]
    fn tint_recolours_shapes_and_opaque_images() {
        let shape = rasterize(CIRCLE.as_bytes(), 100).unwrap();
        let t = tint(&shape, Color([0, 200, 0]));
        assert_eq!(t.get_pixel(25, 50).0, [0, 200, 0, 255]);
        assert_eq!(t.get_pixel(0, 0).0[3], 0);

        let opaque = RgbaImage::from_fn(2, 1, |x, _| {
            image::Rgba(if x == 0 { [255; 4] } else { [0, 0, 0, 255] })
        });
        let t = tint(&opaque, Color([200, 100, 0]));
        assert_eq!(t.get_pixel(0, 0).0, [228, 178, 128, 255], "white, washed");
        assert_eq!(
            t.get_pixel(1, 0).0,
            [100, 50, 0, 255],
            "black takes the colour too: a dark photo never tints to black"
        );
    }
}
