//! Hardware tier. Needs a physical MK.2 attached:
//! `STREAMDECK_HW_TEST=1 cargo test -p sd-hw --test hw -- --nocapture`
//! Without the env var it prints SKIP and passes. A skip is not a pass for `sd-hw`.

#![cfg(feature = "hid")]

use sd_hw::{hid, Deck, Kind};

fn enabled() -> bool {
    if std::env::var_os("STREAMDECK_HW_TEST").is_some() {
        return true;
    }
    eprintln!("SKIP: set STREAMDECK_HW_TEST=1 with a deck attached");
    false
}

#[test]
fn hw_open_read_strings_brightness_paint_reset() {
    if !enabled() {
        return;
    }
    let found = hid::enumerate().expect("enumerate");
    let f = found.into_iter().next().expect("no Stream Deck attached");
    assert_eq!(f.kind, Kind::Mk2);
    let kind = f.kind;
    let mut deck = Deck::new(kind, f.open().expect("open"));

    let fw = deck.firmware_version().expect("firmware report");
    let sn = deck.serial_number().expect("serial report");
    eprintln!("firmware={fw:?} serial={sn:?}");
    assert!(fw.is_some(), "firmware string should decode");
    assert!(sn.is_some(), "serial string should decode");

    for p in [10, 100, 70] {
        deck.set_brightness(p).expect("brightness");
    }
    deck.set_key_image(0, &grey_jpeg(kind)).expect("image");
    deck.reset().expect("reset");
}

fn grey_jpeg(kind: Kind) -> Vec<u8> {
    let px = kind.key_px();
    let img = image::RgbImage::from_pixel(px, px, image::Rgb([128, 128, 128]));
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(std::io::Cursor::new(&mut out))
        .encode_image(&img)
        .expect("jpeg");
    out
}
