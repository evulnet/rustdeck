//! Pure report encoders/decoders. No I/O; every function here has golden tests.
//!
//! Layouts are our own notes in `docs/protocol-mk2.md` (Gen 2: MK.2, XL) and
//! `docs/protocol-models.md` (Gen 1: Mini). Gen 1 is not yet proven on hardware.

use crate::kind::{Kind, Protocol};

/// Output report id for key images.
pub const REPORT_IMAGE: u8 = 0x02;
/// Feature report id for device commands (brightness, reset).
pub const REPORT_COMMAND: u8 = 0x03;
/// Feature report id: firmware version string.
pub const REPORT_FIRMWARE: u8 = 0x05;
/// Feature report id: serial number string.
pub const REPORT_SERIAL: u8 = 0x06;

const IMAGE_CMD: u8 = 0x07;
const IMAGE_HEADER_LEN: usize = 8;
const CMD_RESET: u8 = 0x02;
const CMD_BRIGHTNESS: u8 = 0x08;

// Gen 1 (Mini).
const GEN1_IMAGE_CMD: u8 = 0x01;
const GEN1_IMAGE_HEADER_LEN: usize = 16;
const GEN1_RESET: [u8; 2] = [0x0b, 0x63];
const GEN1_BRIGHTNESS: [u8; 5] = [0x05, 0x55, 0xaa, 0xd1, 0x01];
/// Gen 1 string feature reports: firmware, serial.
pub const GEN1_REPORT_FIRMWARE: u8 = 0x04;
pub const GEN1_REPORT_SERIAL: u8 = 0x03;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodecError {
    KeyOutOfRange { key: u8, key_count: u8 },
    EmptyImage,
    ImageTooLarge { len: usize },
}

impl std::fmt::Display for CodecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CodecError::KeyOutOfRange { key, key_count } => {
                write!(f, "key {key} out of range (device has {key_count})")
            }
            CodecError::EmptyImage => write!(f, "image is empty"),
            CodecError::ImageTooLarge { len } => write!(f, "image too large ({len} bytes)"),
        }
    }
}

impl std::error::Error for CodecError {}

/// Upper bound on an encoded key image. A 72×72 JPEG is a few KiB; this only
/// stops a bad caller from flooding the device with thousands of pages.
pub const MAX_IMAGE_BYTES: usize = 64 * 1024;

/// Split an already-encoded key image into the device's output reports.
///
/// Each report: `[0x02, 0x07, key, is_last, len_lo, len_hi, page_lo, page_hi]`
/// followed by up to `report_len - 8` payload bytes, zero padded.
pub fn encode_key_image(kind: Kind, key: u8, image: &[u8]) -> Result<Vec<Vec<u8>>, CodecError> {
    check_key(kind, key)?;
    if image.is_empty() {
        return Err(CodecError::EmptyImage);
    }
    if image.len() > MAX_IMAGE_BYTES {
        return Err(CodecError::ImageTooLarge { len: image.len() });
    }
    if kind.protocol() == Protocol::Gen1 {
        return Ok(encode_key_image_gen1(kind, key, image));
    }
    let report_len = kind.image_report_len();
    let payload_max = report_len - IMAGE_HEADER_LEN;
    let pages = image.len().div_ceil(payload_max);
    let mut out = Vec::with_capacity(pages);
    for (page, chunk) in image.chunks(payload_max).enumerate() {
        let mut r = vec![0u8; report_len];
        let len = chunk.len() as u16;
        let page = page as u16;
        r[0] = REPORT_IMAGE;
        r[1] = IMAGE_CMD;
        r[2] = key;
        r[3] = u8::from(usize::from(page) + 1 == pages);
        r[4..6].copy_from_slice(&len.to_le_bytes());
        r[6..8].copy_from_slice(&page.to_le_bytes());
        r[IMAGE_HEADER_LEN..IMAGE_HEADER_LEN + chunk.len()].copy_from_slice(chunk);
        out.push(r);
    }
    Ok(out)
}

/// Gen 1: `[0x02, 0x01, page, 0x00, is_last, key + 1, 0 × 10]` then up to
/// `report_len - 16` payload bytes, zero padded. Keys are 1-based here.
fn encode_key_image_gen1(kind: Kind, key: u8, image: &[u8]) -> Vec<Vec<u8>> {
    let report_len = kind.image_report_len();
    let payload_max = report_len - GEN1_IMAGE_HEADER_LEN;
    let pages = image.len().div_ceil(payload_max);
    image
        .chunks(payload_max)
        .enumerate()
        .map(|(page, chunk)| {
            let mut r = vec![0u8; report_len];
            r[0] = REPORT_IMAGE;
            r[1] = GEN1_IMAGE_CMD;
            r[2] = page as u8; // MAX_IMAGE_BYTES keeps this under 256 pages
            r[4] = u8::from(page + 1 == pages);
            r[5] = key + 1;
            r[GEN1_IMAGE_HEADER_LEN..GEN1_IMAGE_HEADER_LEN + chunk.len()].copy_from_slice(chunk);
            r
        })
        .collect()
}

/// Brightness feature report. `percent` is clamped to 0..=100.
pub fn encode_brightness(kind: Kind, percent: u8) -> Vec<u8> {
    match kind.protocol() {
        Protocol::Gen2 => command(kind, &[CMD_BRIGHTNESS, percent.min(100)]),
        Protocol::Gen1 => {
            let mut r = vec![0u8; kind.feature_report_len()];
            r[..5].copy_from_slice(&GEN1_BRIGHTNESS);
            r[5] = percent.min(100);
            r
        }
    }
}

/// Reset feature report: clears all keys to the device's idle (logo) screen.
pub fn encode_reset(kind: Kind) -> Vec<u8> {
    match kind.protocol() {
        Protocol::Gen2 => command(kind, &[CMD_RESET]),
        Protocol::Gen1 => {
            let mut r = vec![0u8; kind.feature_report_len()];
            r[..2].copy_from_slice(&GEN1_RESET);
            r
        }
    }
}

/// Feature report ids for the firmware and serial strings.
pub fn string_reports(kind: Kind) -> (u8, u8) {
    match kind.protocol() {
        Protocol::Gen2 => (REPORT_FIRMWARE, REPORT_SERIAL),
        Protocol::Gen1 => (GEN1_REPORT_FIRMWARE, GEN1_REPORT_SERIAL),
    }
}

fn command(kind: Kind, body: &[u8]) -> Vec<u8> {
    let mut r = vec![0u8; kind.feature_report_len()];
    r[0] = REPORT_COMMAND;
    r[1..1 + body.len()].copy_from_slice(body);
    r
}

/// Decode an input report into per-key pressed states.
///
/// Layout: `[0x01, 0x00, count_lo, count_hi, state_0 .. state_{count-1}]`.
/// Returns `None` for reports that aren't key-state reports or are truncated.
pub fn decode_key_states(kind: Kind, report: &[u8]) -> Option<Vec<bool>> {
    let keys = usize::from(kind.key_count());
    if kind.protocol() == Protocol::Gen1 {
        // Gen 1: `[0x01, state_0 .. state_{n-1}]`.
        if report.first() != Some(&0x01) || report.len() < 1 + keys {
            return None;
        }
        return Some(report[1..1 + keys].iter().map(|&b| b != 0).collect());
    }
    if report.len() < 4 || report[0] != 0x01 || report[1] != 0x00 {
        return None;
    }
    let count = usize::from(u16::from_le_bytes([report[2], report[3]]));
    if count < keys || report.len() < 4 + keys {
        return None;
    }
    Some(report[4..4 + keys].iter().map(|&b| b != 0).collect())
}

/// Offset of the string in a string feature report (firmware/serial).
pub fn string_offset(kind: Kind, report_id: u8) -> usize {
    match (kind.protocol(), report_id) {
        (Protocol::Gen1, _) => 5,
        (Protocol::Gen2, REPORT_FIRMWARE) => 6,
        (Protocol::Gen2, _) => 2,
    }
}

/// Extract the printable ASCII string from a firmware/serial feature report.
pub fn decode_string_report(kind: Kind, report_id: u8, report: &[u8]) -> Option<String> {
    let start = string_offset(kind, report_id);
    let bytes = report.get(start..)?;
    let s: String = bytes
        .iter()
        .take_while(|&&b| b != 0)
        .map(|&b| b as char)
        .collect();
    let printable = !s.is_empty() && s.chars().all(|c| c.is_ascii_graphic() || c == ' ');
    printable.then_some(s)
}

fn check_key(kind: Kind, key: u8) -> Result<(), CodecError> {
    if key >= kind.key_count() {
        return Err(CodecError::KeyOutOfRange {
            key,
            key_count: kind.key_count(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const K: Kind = Kind::Mk2;

    #[test]
    fn small_image_is_one_last_page() {
        let r = encode_key_image(K, 3, &[0xAA, 0xBB, 0xCC]).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].len(), 1024);
        assert_eq!(
            &r[0][..11],
            &[0x02, 0x07, 3, 1, 3, 0, 0, 0, 0xAA, 0xBB, 0xCC]
        );
        assert!(r[0][11..].iter().all(|&b| b == 0));
    }

    #[test]
    fn image_splits_on_1016_byte_payloads() {
        let img: Vec<u8> = (0..2100u32).map(|i| i as u8).collect();
        let r = encode_key_image(K, 14, &img).unwrap();
        assert_eq!(r.len(), 3);
        // page 0: full, not last
        assert_eq!(&r[0][..8], &[0x02, 0x07, 14, 0, 0xF8, 0x03, 0, 0]);
        assert_eq!(r[0][8], 0);
        assert_eq!(r[0][1023], img[1015]);
        // page 1: full, not last
        assert_eq!(&r[1][..8], &[0x02, 0x07, 14, 0, 0xF8, 0x03, 1, 0]);
        assert_eq!(r[1][8], img[1016]);
        // page 2: 68 bytes, last
        assert_eq!(&r[2][..8], &[0x02, 0x07, 14, 1, 68, 0, 2, 0]);
        assert_eq!(r[2][8 + 67], img[2099]);
        assert!(r[2][8 + 68..].iter().all(|&b| b == 0));
    }

    #[test]
    fn exact_multiple_marks_final_full_page_last() {
        let r = encode_key_image(K, 0, &[1u8; 1016 * 2]).unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!(r[0][3], 0);
        assert_eq!(r[1][3], 1);
    }

    #[test]
    fn image_rejects_bad_input() {
        assert_eq!(
            encode_key_image(K, 15, &[1]),
            Err(CodecError::KeyOutOfRange {
                key: 15,
                key_count: 15
            })
        );
        assert_eq!(encode_key_image(K, 0, &[]), Err(CodecError::EmptyImage));
        assert!(matches!(
            encode_key_image(K, 0, &vec![0; MAX_IMAGE_BYTES + 1]),
            Err(CodecError::ImageTooLarge { .. })
        ));
    }

    #[test]
    fn brightness_report_golden_and_clamped() {
        let r = encode_brightness(K, 42);
        assert_eq!(r.len(), 32);
        assert_eq!(&r[..3], &[0x03, 0x08, 42]);
        assert!(r[3..].iter().all(|&b| b == 0));
        assert_eq!(encode_brightness(K, 250)[2], 100);
    }

    #[test]
    fn reset_report_golden() {
        let r = encode_reset(K);
        assert_eq!(r.len(), 32);
        assert_eq!(&r[..2], &[0x03, 0x02]);
        assert!(r[2..].iter().all(|&b| b == 0));
    }

    #[test]
    fn decodes_key_states() {
        let mut rep = vec![0u8; 512];
        rep[..4].copy_from_slice(&[0x01, 0x00, 15, 0]);
        rep[4] = 1;
        rep[4 + 14] = 1;
        let s = decode_key_states(K, &rep).unwrap();
        assert_eq!(s.len(), 15);
        assert!(s[0] && s[14] && !s[1]);
    }

    #[test]
    fn ignores_non_key_or_short_reports() {
        assert_eq!(decode_key_states(K, &[0x01, 0x00, 15]), None);
        assert_eq!(decode_key_states(K, &[0x02, 0x00, 15, 0, 0, 0]), None);
        assert_eq!(decode_key_states(K, &[0x01, 0x00, 15, 0, 1, 1]), None);
        let mut rep = vec![0u8; 19];
        rep[..4].copy_from_slice(&[0x01, 0x00, 3, 0]);
        assert_eq!(
            decode_key_states(K, &rep),
            None,
            "count smaller than key count"
        );
    }

    #[test]
    fn decodes_string_reports() {
        let mut fw = vec![0u8; 32];
        fw[0] = REPORT_FIRMWARE;
        fw[6..12].copy_from_slice(b"1.2.03");
        assert_eq!(
            decode_string_report(K, REPORT_FIRMWARE, &fw).as_deref(),
            Some("1.2.03")
        );
        let mut sn = vec![0u8; 32];
        sn[0] = REPORT_SERIAL;
        sn[2..6].copy_from_slice(b"AB12");
        assert_eq!(
            decode_string_report(K, REPORT_SERIAL, &sn).as_deref(),
            Some("AB12")
        );
        assert_eq!(
            decode_string_report(K, REPORT_SERIAL, &[0x06, 0, 0xFF, 0]),
            None
        );
    }

    const MINI: Kind = Kind::Mini;

    #[test]
    fn gen1_image_pages_golden() {
        let img: Vec<u8> = (0..1100u32).map(|i| i as u8).collect();
        let r = encode_key_image(MINI, 5, &img).unwrap();
        assert_eq!(r.len(), 2);
        assert!(r.iter().all(|p| p.len() == 1024));
        assert_eq!(&r[0][..6], &[0x02, 0x01, 0, 0, 0, 6]);
        assert!(r[0][6..16].iter().all(|&b| b == 0));
        assert_eq!(r[0][16], img[0]);
        assert_eq!(r[0][1023], img[1007]);
        assert_eq!(&r[1][..6], &[0x02, 0x01, 1, 0, 1, 6]);
        assert_eq!(r[1][16], img[1008]);
        assert!(r[1][16 + 92..].iter().all(|&b| b == 0));
        assert!(encode_key_image(MINI, 6, &[1]).is_err());
    }

    #[test]
    fn gen1_feature_reports_golden() {
        let b = encode_brightness(MINI, 130);
        assert_eq!(b.len(), 17);
        assert_eq!(&b[..6], &[0x05, 0x55, 0xaa, 0xd1, 0x01, 100]);
        assert!(b[6..].iter().all(|&x| x == 0));
        let r = encode_reset(MINI);
        assert_eq!(r.len(), 17);
        assert_eq!(&r[..2], &[0x0b, 0x63]);
        assert_eq!(string_reports(MINI), (0x04, 0x03));
        let mut fw = vec![0u8; 17];
        fw[0] = 0x04;
        fw[5..10].copy_from_slice(b"2.0.1");
        assert_eq!(
            decode_string_report(MINI, 0x04, &fw).as_deref(),
            Some("2.0.1")
        );
    }

    #[test]
    fn gen1_key_states() {
        let mut rep = vec![0u8; 17];
        rep[0] = 0x01;
        rep[1] = 1;
        rep[6] = 1;
        let s = decode_key_states(MINI, &rep).unwrap();
        assert_eq!(s, vec![true, false, false, false, false, true]);
        assert_eq!(decode_key_states(MINI, &[0x01, 0, 0]), None);
        assert_eq!(decode_key_states(MINI, &[0x02, 0, 0, 0, 0, 0, 0]), None);
    }

    #[test]
    fn xl_uses_gen2_with_32_keys() {
        let mut rep = vec![0u8; 512];
        rep[..4].copy_from_slice(&[0x01, 0x00, 32, 0]);
        rep[4 + 31] = 1;
        let s = decode_key_states(Kind::Xl, &rep).unwrap();
        assert_eq!(s.len(), 32);
        assert!(s[31]);
        assert_eq!(
            &encode_key_image(Kind::Xl, 31, &[9]).unwrap()[0][..4],
            &[0x02, 0x07, 31, 1]
        );
    }
}
