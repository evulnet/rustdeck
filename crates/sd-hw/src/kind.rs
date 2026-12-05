//! Device models and their geometry / protocol parameters.

/// Elgato's USB vendor id.
pub const ELGATO_VID: u16 = 0x0fd9;

/// Encoding the device expects for key images.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Jpeg,
    /// 24-bit uncompressed BMP (bottom-up rows, BGR).
    Bmp,
}

/// How a rendered (upright) key image must be transformed before encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    /// Flipped on both axes.
    Rotate180,
    /// Pixel (x, y) goes to (y, x): rotate 90° counter-clockwise, then flip
    /// top-to-bottom.
    Transpose,
}

/// Report layout family. Gen 2 is the MK.2 / XL family; Gen 1 is the Mini's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Gen1,
    Gen2,
}

/// Supported Stream Deck models. Add a variant only with a protocol note in
/// `docs/` (PLAN.md §9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    /// Stream Deck MK.2 (15 keys, 5×3, 72×72 px). Verified on hardware.
    #[default]
    Mk2,
    /// Stream Deck XL (32 keys, 8×4, 96×96 px). Same protocol family as the
    /// MK.2; **not yet run on hardware**.
    Xl,
    /// Stream Deck Mini (6 keys, 3×2, 80×80 px, BMP). **Not yet run on hardware.**
    Mini,
}

/// Product ids per model, from our hardware and the MIT-licensed
/// python-elgato-streamdeck id table (docs/protocol-models.md).
/// `0x00a5` ("MK.2 scissor") is the one seen on our MK.2 (2026-12-04).
const MK2_PIDS: &[u16] = &[0x0080, 0x00a5, 0x00b9];
const XL_PIDS: &[u16] = &[0x006c, 0x008f, 0x00ba];
const MINI_PIDS: &[u16] = &[0x0063, 0x0090, 0x00b3, 0x00b8];

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Mk2, Kind::Xl, Kind::Mini];

    /// Short lowercase name (`mk2`, `xl`, `mini`), as used by `--mock-model`.
    pub fn slug(self) -> &'static str {
        match self {
            Kind::Mk2 => "mk2",
            Kind::Xl => "xl",
            Kind::Mini => "mini",
        }
    }

    /// Product name, for people.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Mk2 => "Stream Deck MK.2",
            Kind::Xl => "Stream Deck XL",
            Kind::Mini => "Stream Deck Mini",
        }
    }

    pub fn from_slug(s: &str) -> Option<Kind> {
        Kind::ALL
            .into_iter()
            .find(|k| k.slug().eq_ignore_ascii_case(s))
    }

    /// Identify a model from USB ids. The product string is a fallback for
    /// unknown revisions of a known model (Elgato reuses names across PIDs).
    pub fn detect(vendor_id: u16, product_id: u16, product_name: &str) -> Option<Kind> {
        if vendor_id != ELGATO_VID {
            return None;
        }
        for (pids, kind) in [
            (MK2_PIDS, Kind::Mk2),
            (XL_PIDS, Kind::Xl),
            (MINI_PIDS, Kind::Mini),
        ] {
            if pids.contains(&product_id) {
                return Some(kind);
            }
        }
        match product_name.trim() {
            "Stream Deck MK.2" => Some(Kind::Mk2),
            "Stream Deck XL" => Some(Kind::Xl),
            "Stream Deck Mini" => Some(Kind::Mini),
            _ => None,
        }
    }

    /// Whether this model has been run on real hardware by this project.
    pub fn verified_on_hardware(self) -> bool {
        matches!(self, Kind::Mk2)
    }

    pub fn protocol(self) -> Protocol {
        match self {
            Kind::Mk2 | Kind::Xl => Protocol::Gen2,
            Kind::Mini => Protocol::Gen1,
        }
    }

    pub fn rows(self) -> u8 {
        match self {
            Kind::Mk2 => 3,
            Kind::Xl => 4,
            Kind::Mini => 2,
        }
    }

    pub fn cols(self) -> u8 {
        match self {
            Kind::Mk2 => 5,
            Kind::Xl => 8,
            Kind::Mini => 3,
        }
    }

    pub fn key_count(self) -> u8 {
        self.rows() * self.cols()
    }

    /// Square key image side, pixels.
    pub fn key_px(self) -> u32 {
        match self {
            Kind::Mk2 => 72,
            Kind::Xl => 96,
            Kind::Mini => 80,
        }
    }

    pub fn image_format(self) -> ImageFormat {
        match self {
            Kind::Mk2 | Kind::Xl => ImageFormat::Jpeg,
            Kind::Mini => ImageFormat::Bmp,
        }
    }

    pub fn orientation(self) -> Orientation {
        match self {
            Kind::Mk2 | Kind::Xl => Orientation::Rotate180,
            Kind::Mini => Orientation::Transpose,
        }
    }

    /// Total size of one image output report, report id included.
    pub fn image_report_len(self) -> usize {
        1024
    }

    /// Size of feature reports, report id included.
    pub fn feature_report_len(self) -> usize {
        match self.protocol() {
            Protocol::Gen2 => 32,
            Protocol::Gen1 => 17,
        }
    }

    /// Buffer big enough for one input report.
    pub fn input_report_len(self) -> usize {
        512
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_observed_mk2() {
        assert_eq!(
            Kind::detect(0x0fd9, 0x00a5, "Stream Deck MK.2"),
            Some(Kind::Mk2)
        );
        assert_eq!(Kind::detect(0x0fd9, 0x0080, ""), Some(Kind::Mk2));
    }

    #[test]
    fn unknown_pid_falls_back_to_product_name() {
        assert_eq!(
            Kind::detect(0x0fd9, 0x7777, "Stream Deck MK.2 "),
            Some(Kind::Mk2)
        );
        assert_eq!(
            Kind::detect(0x0fd9, 0x7777, "Stream Deck XL"),
            Some(Kind::Xl)
        );
        assert_eq!(Kind::detect(0x0fd9, 0x7777, "Stream Deck Pedal"), None);
    }

    #[test]
    fn rejects_other_vendors_and_elgato_cameras() {
        assert_eq!(Kind::detect(0x1234, 0x00a5, "Stream Deck MK.2"), None);
        // Nick's Facecam MK.2 is also VID 0x0fd9 (PID 0x0094).
        assert_eq!(Kind::detect(0x0fd9, 0x0094, "Elgato Facecam MK.2"), None);
    }

    #[test]
    fn geometry_and_ids() {
        assert_eq!(Kind::Mk2.key_count(), 15);
        assert_eq!(Kind::Mk2.key_px(), 72);
        assert_eq!((Kind::Xl.key_count(), Kind::Xl.key_px()), (32, 96));
        assert_eq!((Kind::Mini.key_count(), Kind::Mini.key_px()), (6, 80));
        assert_eq!(Kind::detect(0x0fd9, 0x008f, ""), Some(Kind::Xl));
        assert_eq!(Kind::detect(0x0fd9, 0x0063, ""), Some(Kind::Mini));
        assert_eq!(Kind::detect(0x0fd9, 0x0090, ""), Some(Kind::Mini));
        assert!(Kind::Mk2.verified_on_hardware() && !Kind::Xl.verified_on_hardware());
        // No PID belongs to two models.
        for a in [MK2_PIDS, XL_PIDS, MINI_PIDS] {
            for b in [MK2_PIDS, XL_PIDS, MINI_PIDS] {
                if !std::ptr::eq(a, b) {
                    assert!(a.iter().all(|p| !b.contains(p)));
                }
            }
        }
    }
}
