//! Device models and their geometry / protocol parameters.

/// Elgato's USB vendor id.
pub const ELGATO_VID: u16 = 0x0fd9;

/// Encoding the device expects for key images.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Jpeg,
}

/// Supported Stream Deck models. Other models are reserved for later milestones
/// (PLAN.md §9); add a variant only with a protocol note in `docs/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Stream Deck MK.2 (15 keys, 5×3, 72×72 px).
    Mk2,
}

/// Product ids known to be an MK.2.
/// `0x00a5` was seen on real hardware (product string "Stream Deck MK.2", 2026-12-04).
/// `0x0080` is the commonly documented MK.2 id and has NOT been seen on our hardware.
const MK2_PIDS: &[u16] = &[0x0080, 0x00a5];

impl Kind {
    /// Identify a model from USB ids. The product string is a fallback for
    /// unknown revisions of a known model (Elgato reuses names across PIDs).
    pub fn detect(vendor_id: u16, product_id: u16, product_name: &str) -> Option<Kind> {
        if vendor_id != ELGATO_VID {
            return None;
        }
        if MK2_PIDS.contains(&product_id) || product_name.trim() == "Stream Deck MK.2" {
            return Some(Kind::Mk2);
        }
        None
    }

    pub fn rows(self) -> u8 {
        match self {
            Kind::Mk2 => 3,
        }
    }

    pub fn cols(self) -> u8 {
        match self {
            Kind::Mk2 => 5,
        }
    }

    pub fn key_count(self) -> u8 {
        self.rows() * self.cols()
    }

    /// Square key image side, pixels.
    pub fn key_px(self) -> u32 {
        match self {
            Kind::Mk2 => 72,
        }
    }

    pub fn image_format(self) -> ImageFormat {
        match self {
            Kind::Mk2 => ImageFormat::Jpeg,
        }
    }

    /// The image must be rotated 180° (flipped on both axes) before encoding.
    pub fn image_rotated_180(self) -> bool {
        match self {
            Kind::Mk2 => true,
        }
    }

    /// Total size of one image output report, report id included.
    pub fn image_report_len(self) -> usize {
        match self {
            Kind::Mk2 => 1024,
        }
    }

    /// Size of feature reports, report id included.
    pub fn feature_report_len(self) -> usize {
        match self {
            Kind::Mk2 => 32,
        }
    }

    /// Buffer big enough for one input report.
    pub fn input_report_len(self) -> usize {
        match self {
            Kind::Mk2 => 512,
        }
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
        assert_eq!(Kind::detect(0x0fd9, 0x7777, "Stream Deck XL"), None);
    }

    #[test]
    fn rejects_other_vendors_and_elgato_cameras() {
        assert_eq!(Kind::detect(0x1234, 0x00a5, "Stream Deck MK.2"), None);
        // Nick's Facecam MK.2 is also VID 0x0fd9 (PID 0x0094).
        assert_eq!(Kind::detect(0x0fd9, 0x0094, "Elgato Facecam MK.2"), None);
    }

    #[test]
    fn mk2_geometry() {
        assert_eq!(Kind::Mk2.key_count(), 15);
        assert_eq!(Kind::Mk2.key_px(), 72);
    }
}
