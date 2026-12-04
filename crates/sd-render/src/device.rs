//! Final encoding: key image → bytes the device (or a preview) wants.

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::{ImageFormat, RgbImage};
use sd_hw::{ImageFormat as DeviceFormat, Kind};

const JPEG_QUALITY: u8 = 90;

/// Orient and encode a rendered key for `kind`. The image must be `key_px` square.
pub fn encode_for_device(kind: Kind, img: &RgbImage) -> Vec<u8> {
    debug_assert_eq!((img.width(), img.height()), (kind.key_px(), kind.key_px()));
    let oriented;
    let img = if kind.image_rotated_180() {
        oriented = image::imageops::rotate180(img);
        &oriented
    } else {
        img
    };
    match kind.image_format() {
        DeviceFormat::Jpeg => {
            let mut out = Vec::with_capacity(4096);
            JpegEncoder::new_with_quality(Cursor::new(&mut out), JPEG_QUALITY)
                .encode_image(img)
                .expect("encoding an in-memory RGB image to JPEG cannot fail");
            out
        }
    }
}

/// PNG, for GUI previews.
pub fn encode_png(img: &RgbImage) -> Vec<u8> {
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .expect("encoding an in-memory RGB image to PNG cannot fail");
    out
}
