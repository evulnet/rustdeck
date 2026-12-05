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

/// Recolour an icon. An image with transparency keeps its shape (alpha) and
/// becomes `color`; an opaque one keeps its brightness, in `color`.
pub fn tint(img: &RgbaImage, color: Color) -> RgbaImage {
    let [r, g, b] = color.0;
    let has_alpha = has_transparency(img);
    let mut out = img.clone();
    for p in out.pixels_mut() {
        let [pr, pg, pb, a] = p.0;
        p.0 = if has_alpha {
            [r, g, b, a]
        } else {
            let lum =
                (0.2126 * f32::from(pr) + 0.7152 * f32::from(pg) + 0.0722 * f32::from(pb)) / 255.0;
            let s = |c: u8| (f32::from(c) * lum).round() as u8;
            [s(r), s(g), s(b), a]
        };
    }
    out
}

fn has_transparency(img: &RgbaImage) -> bool {
    img.pixels().any(|p| p.0[3] < 250)
}

/// What [`tint`] will do to an image, so an editor can say so up front.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TintEffect {
    /// It has transparency: the shape is filled with the colour.
    Shape,
    /// It's opaque: its light and dark are kept, in the colour. `dark` means
    /// it's mostly dark, so the result will look nearly black.
    Brightness { dark: bool },
}

pub fn tint_effect(img: &RgbaImage) -> TintEffect {
    if has_transparency(img) {
        return TintEffect::Shape;
    }
    let n = (img.width() as f64 * img.height() as f64).max(1.0);
    let mean = img
        .pixels()
        .map(|p| {
            let [r, g, b, _] = p.0.map(f64::from);
            (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255.0
        })
        .sum::<f64>()
        / n;
    TintEffect::Brightness { dark: mean < 0.3 }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let dark = RgbaImage::from_pixel(4, 4, image::Rgba([20, 20, 30, 255]));
        assert_eq!(tint_effect(&dark), TintEffect::Brightness { dark: true });
        let light = RgbaImage::from_pixel(4, 4, image::Rgba([220, 210, 200, 255]));
        assert_eq!(tint_effect(&light), TintEffect::Brightness { dark: false });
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
        assert_eq!(
            t.get_pixel(0, 0).0,
            [200, 100, 0, 255],
            "white takes the colour"
        );
        assert_eq!(t.get_pixel(1, 0).0, [0, 0, 0, 255], "black stays black");
    }
}
