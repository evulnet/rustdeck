//! Pure-Rust Stream Deck hardware layer: device kinds, report codec, a blocking
//! [`Transport`] abstraction, the [`Deck`] driver on top of it, a [`mock`]
//! transport for hermetic tests, and (feature `hid`) the real HID transport.
//!
//! Image bytes arrive already encoded in the device's native format (JPEG for
//! the MK.2); all image math lives in `sd-render`. See `docs/protocol-mk2.md`.

pub mod codec;
pub mod deck;
pub mod kind;
pub mod mock;
pub mod transport;

#[cfg(feature = "hid")]
pub mod hid;

pub use deck::{Deck, KeyEvent};
pub use kind::{ImageFormat, Kind, Orientation, Protocol};
pub use transport::{Transport, TransportError};
