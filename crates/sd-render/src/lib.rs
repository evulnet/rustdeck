//! All image math for rustdeck, as pure functions: fit/crop geometry, decoding
//! (including animated GIFs), labels and live-tile layout, GIF limit checks and
//! loop trimming, press feedback, and encoding to the device's native format.
//!
//! The daemon calls these and does no image math of its own (AGENTS.md).

pub mod decode;
pub mod device;
pub mod geometry;
pub mod gif;
pub mod icons;
pub mod look;
pub mod press;
pub mod svg;
pub mod text;
pub mod tile;

pub use decode::{decode, Decoded, Frame};
pub use device::{encode_for_device, encode_png};
pub use geometry::{crop_rect, fit_plan, slice_aspect, slice_crop, FitPlan, Rect, KEY_GAP};
pub use look::{render_look, LookInput};
pub use press::{press_frame, press_tile};
pub use tile::{
    fit_image, grey_out, render_live, render_live_tile, render_visual, LiveLook, RenderedTile,
    WAITING_FG,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderError(pub String);

impl std::fmt::Display for RenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RenderError {}

impl From<image::ImageError> for RenderError {
    fn from(e: image::ImageError) -> Self {
        RenderError(e.to_string())
    }
}
