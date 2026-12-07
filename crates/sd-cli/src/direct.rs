//! Direct device access for `paint` and `brightness` without a daemon.

use std::time::{Duration, Instant};

use sd_hw::{hid, Deck, Kind};
use sd_proto::{Content, Fit, Label};
use sd_render::{decode, encode_for_device, render_visual};

pub type DirectDeck = Deck<hid::HidTransport>;

pub fn open() -> Result<DirectDeck, String> {
    let found = hid::enumerate().map_err(|e| e.to_string())?;
    let f = found.into_iter().next().ok_or("no Stream Deck found")?;
    let t = f.open().map_err(|e| e.to_string())?;
    Ok(Deck::new(f.kind, t))
}

/// Render `image` (still or GIF) for one key: the device-ready frames + delays.
pub fn prepare(
    kind: Kind,
    image: &[u8],
    fit: Fit,
    label: Option<Label>,
) -> Result<Vec<(Vec<u8>, Duration)>, String> {
    let decoded = decode(image).map_err(|e| e.to_string())?;
    let content = Content::Visual {
        image: None,
        fit,
        bg: sd_proto::Color::BLACK,
        crop: None,
        tint: None,
    };
    let tile = render_visual(kind.key_px(), &content, label.as_ref(), Some(&decoded));
    Ok(tile
        .frames
        .iter()
        .map(|(img, d)| (encode_for_device(kind, img), *d))
        .collect())
}

/// Paint a key; animated images play for `seconds`.
pub fn paint(
    deck: &mut DirectDeck,
    key: u8,
    frames: &[(Vec<u8>, Duration)],
    seconds: u64,
) -> Result<(), String> {
    if key >= deck.kind().key_count() {
        return Err(format!(
            "key {key} out of range (0..{})",
            deck.kind().key_count()
        ));
    }
    let err = |e: sd_hw::deck::DeckError| e.to_string();
    if frames.len() == 1 {
        return deck.set_key_image(key, &frames[0].0).map_err(err);
    }
    let until = Instant::now() + Duration::from_secs(seconds);
    'outer: loop {
        for (jpeg, delay) in frames {
            let t = Instant::now();
            deck.set_key_image(key, jpeg).map_err(err)?;
            if Instant::now() >= until {
                break 'outer;
            }
            std::thread::sleep(delay.saturating_sub(t.elapsed()));
        }
    }
    Ok(())
}
