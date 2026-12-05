//! Final encoding: key image → bytes the device (or a preview) wants.

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::{ImageFormat, RgbImage};
use sd_hw::{ImageFormat as DeviceFormat, Kind, Orientation};

const JPEG_QUALITY: u8 = 90;

/// Orient and encode a rendered key for `kind`. The image must be `key_px` square.
pub fn encode_for_device(kind: Kind, img: &RgbImage) -> Vec<u8> {
    debug_assert_eq!((img.width(), img.height()), (kind.key_px(), kind.key_px()));
    let img = orient(kind.orientation(), img);
    let img = &img;
    match kind.image_format() {
        DeviceFormat::Jpeg => {
            let mut out = Vec::with_capacity(4096);
            JpegEncoder::new_with_quality(Cursor::new(&mut out), JPEG_QUALITY)
                .encode_image(img)
                .expect("encoding an in-memory RGB image to JPEG cannot fail");
            out
        }
        DeviceFormat::Bmp => encode_bmp(img),
    }
}

/// The key's picture as the panel wants it: the panel is mounted rotated
/// (MK.2, XL) or transposed (Mini) relative to what the user sees.
pub fn orient(o: Orientation, img: &RgbImage) -> RgbImage {
    match o {
        Orientation::Rotate180 => image::imageops::rotate180(img),
        Orientation::Transpose => {
            RgbImage::from_fn(img.height(), img.width(), |x, y| *img.get_pixel(y, x))
        }
    }
}

/// An uncompressed 24-bit Windows bitmap: 54-byte header (BITMAPINFOHEADER),
/// rows bottom-up, BGR, each row padded to 4 bytes.
pub fn encode_bmp(img: &RgbImage) -> Vec<u8> {
    let (w, h) = img.dimensions();
    let stride = (w as usize * 3).div_ceil(4) * 4;
    let pixels = stride * h as usize;
    let mut out = Vec::with_capacity(54 + pixels);
    let u32le = |o: &mut Vec<u8>, v: u32| o.extend_from_slice(&v.to_le_bytes());
    out.extend_from_slice(b"BM");
    u32le(&mut out, (54 + pixels) as u32); // file size
    u32le(&mut out, 0); // reserved
    u32le(&mut out, 54); // pixel data offset
    u32le(&mut out, 40); // BITMAPINFOHEADER size
    u32le(&mut out, w);
    u32le(&mut out, h); // positive: bottom-up
    out.extend_from_slice(&1u16.to_le_bytes()); // planes
    out.extend_from_slice(&24u16.to_le_bytes()); // bits per pixel
    u32le(&mut out, 0); // BI_RGB
    u32le(&mut out, pixels as u32);
    u32le(&mut out, 2835); // 72 dpi
    u32le(&mut out, 2835);
    u32le(&mut out, 0);
    u32le(&mut out, 0);
    for y in (0..h).rev() {
        let start = out.len();
        for x in 0..w {
            let [r, g, b] = img.get_pixel(x, y).0;
            out.extend_from_slice(&[b, g, r]);
        }
        out.resize(start + stride, 0);
    }
    out
}

/// PNG, for GUI previews.
pub fn encode_png(img: &RgbImage) -> Vec<u8> {
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .expect("encoding an in-memory RGB image to PNG cannot fail");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: u32, h: u32) -> RgbImage {
        RgbImage::from_fn(w, h, |x, y| image::Rgb([x as u8, y as u8, 7]))
    }

    #[test]
    fn orientation_moves_pixels_as_documented() {
        let img = gradient(3, 2);
        let r = orient(Orientation::Rotate180, &img);
        assert_eq!(r.get_pixel(0, 0), img.get_pixel(2, 1));
        let t = orient(Orientation::Transpose, &img);
        assert_eq!(t.dimensions(), (2, 3));
        assert_eq!(t.get_pixel(1, 2), img.get_pixel(2, 1));
        assert_eq!(t.get_pixel(0, 1), img.get_pixel(1, 0));
    }

    #[test]
    fn bmp_layout_golden_and_decodable() {
        // 3 px wide: 9 bytes per row, padded to 12.
        let img = gradient(3, 2);
        let bmp = encode_bmp(&img);
        assert_eq!(bmp.len(), 54 + 24);
        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(u32::from_le_bytes(bmp[2..6].try_into().unwrap()), 78);
        assert_eq!(&bmp[28..30], &[24, 0]);
        // First stored row is the bottom one (y = 1), BGR.
        assert_eq!(&bmp[54..57], &[7, 1, 0]);
        assert_eq!(&bmp[63..66], &[0, 0, 0], "row padding");
        assert_eq!(&bmp[66..69], &[7, 0, 0]);
        // A real decoder agrees.
        let back = image::load_from_memory_with_format(&bmp, ImageFormat::Bmp)
            .unwrap()
            .to_rgb8();
        assert_eq!(back, img);
    }

    #[test]
    fn mini_gets_a_transposed_bmp() {
        let img = gradient(80, 80);
        let out = encode_for_device(Kind::Mini, &img);
        assert_eq!(out.len(), 54 + 80 * 80 * 3);
        let back = image::load_from_memory_with_format(&out, ImageFormat::Bmp)
            .unwrap()
            .to_rgb8();
        assert_eq!(back, orient(Orientation::Transpose, &img));
        assert_eq!(
            &encode_for_device(Kind::Xl, &gradient(96, 96))[..2],
            &[0xff, 0xd8]
        );
    }
}
