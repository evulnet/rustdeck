//! M0 hardware spike: `cargo run -p sd-hw --example m0_spike -- [listen_secs]`
//!
//! 1. enumerate decks, 2. dump firmware/serial feature reports (raw + decoded),
//! 3. sweep brightness, 4. paint an orientation/index test pattern and time it,
//! 5. log key presses for `listen_secs` (default 120, max 900), lighting pressed
//!    keys white, 6. reset the deck and leave brightness at 70%.
//!
//! Test pattern per key: a hue that steps with the key index, a WHITE square in
//! the top-left corner (if you see it bottom-right, the rotation is wrong), and
//! `index + 1` white dots along the bottom (reads the key numbering).

use std::io::{Cursor, Write};
use std::time::{Duration, Instant};

use image::{codecs::jpeg::JpegEncoder, ImageBuffer, Rgb, RgbImage};
use sd_hw::{hid, Deck, KeyEvent, Kind};

fn hex(b: &[u8]) -> String {
    b.iter()
        .map(|x| format!("{x:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn hue(i: u8, n: u8) -> Rgb<u8> {
    let h = f32::from(i) / f32::from(n) * 6.0;
    let x = (1.0 - (h % 2.0 - 1.0).abs()) * 200.0;
    let (r, g, b) = match h as u32 {
        0 => (200.0, x, 0.0),
        1 => (x, 200.0, 0.0),
        2 => (0.0, 200.0, x),
        3 => (0.0, x, 200.0),
        4 => (x, 0.0, 200.0),
        _ => (200.0, 0.0, x),
    };
    Rgb([r as u8, g as u8, b as u8])
}

fn pattern(kind: Kind, key: u8) -> RgbImage {
    let px = kind.key_px();
    let white = Rgb([255, 255, 255]);
    let mut img: RgbImage = ImageBuffer::from_pixel(px, px, hue(key, kind.key_count()));
    for y in 0..18 {
        for x in 0..18 {
            img.put_pixel(x, y, white);
        }
    }
    // index+1 dots, 5 per row, bottom-up rows, 8px dots on a 13px pitch
    for d in 0..=u32::from(key) {
        let (cx, row) = (4 + (d % 5) * 13, d / 5);
        let cy = px - 12 - row * 13;
        for y in cy..cy + 8 {
            for x in cx..cx + 8 {
                img.put_pixel(x, y, white);
            }
        }
    }
    img
}

fn solid(kind: Kind, c: Rgb<u8>) -> RgbImage {
    ImageBuffer::from_pixel(kind.key_px(), kind.key_px(), c)
}

fn to_device(kind: Kind, img: &RgbImage) -> Vec<u8> {
    let img = match kind.orientation() {
        sd_hw::Orientation::Rotate180 => image::imageops::rotate180(img),
        sd_hw::Orientation::Transpose => {
            ImageBuffer::from_fn(img.height(), img.width(), |x, y| *img.get_pixel(y, x))
        }
    };
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(Cursor::new(&mut out), 90)
        .encode_image(&img)
        .expect("jpeg encode");
    out
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let listen = std::env::args()
        .nth(1)
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(120)
        .min(900);
    let t0 = Instant::now();
    let log = |msg: String| {
        println!("[{:7.2}s] {msg}", t0.elapsed().as_secs_f32());
        let _ = std::io::stdout().flush();
    };

    let found = hid::enumerate()?;
    log(format!("found {} deck(s)", found.len()));
    for f in &found {
        log(format!(
            "  {:?} {:04x}:{:04x} name={:?} usage={:04x}:{:04x} serial={:?}",
            f.kind, f.vendor_id, f.product_id, f.name, f.usage_page, f.usage_id, f.serial_number
        ));
    }
    let Some(found) = found.into_iter().next() else {
        return Err("no Stream Deck found".into());
    };
    let kind = found.kind;
    let mut deck = Deck::new(kind, found.open()?);
    log("opened".into());

    for (id, name) in [(0x05u8, "firmware"), (0x06, "serial")] {
        match deck.read_string_report_raw(id) {
            Ok(raw) => log(format!(
                "{name} report {id:#04x} ({} bytes): {} -> {:?}",
                raw.len(),
                hex(&raw),
                sd_hw::codec::decode_string_report(kind, id, &raw)
            )),
            Err(e) => log(format!("{name} report {id:#04x} failed: {e}")),
        }
    }

    log("brightness sweep 100 -> 10 -> 100".into());
    for p in [100u8, 75, 50, 25, 10, 25, 50, 75, 100] {
        deck.set_brightness(p)?;
        std::thread::sleep(Duration::from_millis(250));
    }
    deck.set_brightness(70)?;
    log("brightness 70".into());

    let images: Vec<Vec<u8>> = (0..kind.key_count())
        .map(|k| to_device(kind, &pattern(kind, k)))
        .collect();
    let pressed = to_device(kind, &solid(kind, Rgb([255, 255, 255])));
    let sizes: Vec<usize> = images.iter().map(Vec::len).collect();
    log(format!("jpeg sizes: {sizes:?}"));
    let t = Instant::now();
    for (k, img) in images.iter().enumerate() {
        deck.set_key_image(k as u8, img)?;
    }
    log(format!(
        "full-grid paint took {:.1} ms",
        t.elapsed().as_secs_f64() * 1e3
    ));

    log(format!("listening for key presses for {listen}s"));
    let deadline = Instant::now() + Duration::from_secs(listen);
    while Instant::now() < deadline {
        for ev in deck.poll(Duration::from_millis(200))? {
            log(format!("{ev:?}"));
            match ev {
                KeyEvent::Down(k) => deck.set_key_image(k, &pressed)?,
                KeyEvent::Up(k) => deck.set_key_image(k, &images[usize::from(k)])?,
            }
        }
    }

    deck.reset()?;
    log("reset; done".into());
    Ok(())
}
