//! The tray icon, drawn in code: a dark rounded deck with 3 × 2 keys. Keys
//! are blue while a deck is connected and grey while none is.

#![cfg_attr(not(windows), allow(dead_code))]

pub const SIZE: u32 = 32;

const BODY: [u8; 3] = [0x26, 0x28, 0x2c];
const KEY_ON: [u8; 3] = [0x4f, 0x8c, 0xff];
const KEY_OFF: [u8; 3] = [0x70, 0x72, 0x78];

/// RGBA pixels, `SIZE` × `SIZE`, row-major.
pub fn rgba(connected: bool) -> Vec<u8> {
    let key = if connected { KEY_ON } else { KEY_OFF };
    let mut out = vec![0u8; (SIZE * SIZE * 4) as usize];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let px = if in_key(x, y) {
                Some(key)
            } else if in_body(x, y) {
                Some(BODY)
            } else {
                None
            };
            if let Some([r, g, b]) = px {
                let i = ((y * SIZE + x) * 4) as usize;
                out[i..i + 4].copy_from_slice(&[r, g, b, 255]);
            }
        }
    }
    out
}

/// The body: a 32 × 24 rounded rectangle, vertically centred.
fn in_body(x: u32, y: u32) -> bool {
    const TOP: i32 = 4;
    const BOTTOM: i32 = 27;
    const R: i32 = 5;
    let (x, y) = (x as i32, y as i32);
    if !(TOP..=BOTTOM).contains(&y) {
        return false;
    }
    // Distance into the nearest corner square.
    let cx = if x < R {
        R - x
    } else if x > 31 - R {
        x - (31 - R)
    } else {
        0
    };
    let cy = if y < TOP + R {
        TOP + R - y
    } else if y > BOTTOM - R {
        y - (BOTTOM - R)
    } else {
        0
    };
    cx * cx + cy * cy <= R * R
}

/// Keys: 8 × 7 px, 2 px apart, 3 across and 2 down, centred.
fn in_key(x: u32, y: u32) -> bool {
    const LEFT: u32 = 2;
    const TOP: u32 = 8;
    let col = x.checked_sub(LEFT).map(|d| (d / 10, d % 10));
    let row = y.checked_sub(TOP).map(|d| (d / 9, d % 9));
    matches!((col, row), (Some((c, cx)), Some((r, ry))) if c < 3 && r < 2 && cx < 8 && ry < 7)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(img: &[u8], x: u32, y: u32) -> [u8; 4] {
        let i = ((y * SIZE + x) * 4) as usize;
        img[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn draws_a_deck_with_six_keys() {
        let on = rgba(true);
        assert_eq!(on.len(), (SIZE * SIZE * 4) as usize);
        assert_eq!(at(&on, 0, 0)[3], 0, "corners are transparent");
        assert_eq!(at(&on, 0, 4)[3], 0, "rounded corner");
        assert_eq!(at(&on, 16, 2)[3], 0, "above the body");
        assert_eq!(at(&on, 1, 16), [0x26, 0x28, 0x2c, 255], "body");
        let keys = (0..SIZE)
            .flat_map(|y| (0..SIZE).map(move |x| (x, y)))
            .filter(|&(x, y)| at(&on, x, y) == [0x4f, 0x8c, 0xff, 255])
            .count();
        assert_eq!(keys, 6 * 8 * 7);
        // Everything that is a key stays inside the body.
        assert!((0..SIZE).all(|y| (0..SIZE).all(|x| !in_key(x, y) || in_body(x, y))));
        assert_eq!(at(&rgba(false), 3, 9), [0x70, 0x72, 0x78, 255]);
    }
}
