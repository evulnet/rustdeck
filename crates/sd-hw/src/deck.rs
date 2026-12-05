//! Model-aware driver over any [`Transport`].

use std::time::Duration;

use crate::codec::{self, CodecError};
use crate::kind::Kind;
use crate::transport::{Transport, TransportError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeckError {
    Codec(CodecError),
    Transport(TransportError),
}

impl std::fmt::Display for DeckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DeckError::Codec(e) => e.fmt(f),
            DeckError::Transport(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for DeckError {}

impl From<CodecError> for DeckError {
    fn from(e: CodecError) -> Self {
        DeckError::Codec(e)
    }
}

impl From<TransportError> for DeckError {
    fn from(e: TransportError) -> Self {
        DeckError::Transport(e)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyEvent {
    Down(u8),
    Up(u8),
}

pub struct Deck<T: Transport> {
    kind: Kind,
    transport: T,
    keys: Vec<bool>,
    input_buf: Vec<u8>,
}

impl<T: Transport> Deck<T> {
    pub fn new(kind: Kind, transport: T) -> Self {
        Deck {
            kind,
            transport,
            keys: vec![false; usize::from(kind.key_count())],
            input_buf: vec![0; kind.input_report_len()],
        }
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// Show an image on a key. `image` must already be in the device's format
    /// (see [`Kind::image_format`]) and orientation (see [`Kind::orientation`]).
    pub fn set_key_image(&mut self, key: u8, image: &[u8]) -> Result<(), DeckError> {
        for report in codec::encode_key_image(self.kind, key, image)? {
            self.transport.write_output(&report)?;
        }
        Ok(())
    }

    /// Set backlight brightness, 0..=100 (clamped).
    pub fn set_brightness(&mut self, percent: u8) -> Result<(), DeckError> {
        Ok(self
            .transport
            .write_feature(&codec::encode_brightness(self.kind, percent))?)
    }

    /// Return every key to the device's idle screen.
    pub fn reset(&mut self) -> Result<(), DeckError> {
        Ok(self
            .transport
            .write_feature(&codec::encode_reset(self.kind))?)
    }

    /// Raw string feature report (firmware/serial), for protocol capture.
    pub fn read_string_report_raw(&mut self, report_id: u8) -> Result<Vec<u8>, DeckError> {
        let mut buf = vec![0u8; self.kind.feature_report_len()];
        buf[0] = report_id;
        let n = self.transport.read_feature(&mut buf)?;
        buf.truncate(n);
        Ok(buf)
    }

    pub fn firmware_version(&mut self) -> Result<Option<String>, DeckError> {
        let id = codec::string_reports(self.kind).0;
        let r = self.read_string_report_raw(id)?;
        Ok(codec::decode_string_report(self.kind, id, &r))
    }

    pub fn serial_number(&mut self) -> Result<Option<String>, DeckError> {
        let id = codec::string_reports(self.kind).1;
        let r = self.read_string_report_raw(id)?;
        Ok(codec::decode_string_report(self.kind, id, &r))
    }

    /// Wait up to `timeout` for one input report; return the key transitions it carries.
    pub fn poll(&mut self, timeout: Duration) -> Result<Vec<KeyEvent>, DeckError> {
        let Some(n) = self.transport.read_input(&mut self.input_buf, timeout)? else {
            return Ok(Vec::new());
        };
        let Some(states) = codec::decode_key_states(self.kind, &self.input_buf[..n]) else {
            return Ok(Vec::new());
        };
        let mut events = Vec::new();
        for (i, (old, new)) in self.keys.iter_mut().zip(states).enumerate() {
            if *old != new {
                *old = new;
                let key = i as u8;
                events.push(if new {
                    KeyEvent::Down(key)
                } else {
                    KeyEvent::Up(key)
                });
            }
        }
        Ok(events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::MockTransport;

    fn key_report(pressed: &[u8]) -> Vec<u8> {
        let mut r = vec![0u8; 512];
        r[..4].copy_from_slice(&[0x01, 0x00, 15, 0]);
        for &k in pressed {
            r[4 + usize::from(k)] = 1;
        }
        r
    }

    #[test]
    fn poll_reports_transitions_only() {
        let mock = MockTransport::default();
        mock.push_input(key_report(&[2]));
        mock.push_input(key_report(&[2, 7]));
        mock.push_input(key_report(&[7]));
        let mut d = Deck::new(Kind::Mk2, mock);
        let t = Duration::ZERO;
        assert_eq!(d.poll(t).unwrap(), vec![KeyEvent::Down(2)]);
        assert_eq!(d.poll(t).unwrap(), vec![KeyEvent::Down(7)]);
        assert_eq!(d.poll(t).unwrap(), vec![KeyEvent::Up(2)]);
        assert_eq!(d.poll(t).unwrap(), vec![], "timeout yields no events");
    }

    #[test]
    fn image_and_brightness_hit_the_right_report_kinds() {
        let mock = MockTransport::default();
        let mut d = Deck::new(Kind::Mk2, mock.clone());
        d.set_key_image(1, &[9u8; 1500]).unwrap();
        d.set_brightness(55).unwrap();
        d.reset().unwrap();
        let out = mock.outputs();
        assert_eq!(out.len(), 2);
        assert_eq!(&out[1][..4], &[0x02, 0x07, 1, 1]);
        let feat = mock.features();
        assert_eq!(&feat[0][..3], &[0x03, 0x08, 55]);
        assert_eq!(&feat[1][..2], &[0x03, 0x02]);
    }

    #[test]
    fn bad_key_writes_nothing() {
        let mock = MockTransport::default();
        let mut d = Deck::new(Kind::Mk2, mock.clone());
        assert!(matches!(
            d.set_key_image(99, &[1]),
            Err(DeckError::Codec(_))
        ));
        assert!(mock.outputs().is_empty());
    }

    #[test]
    fn disconnect_surfaces_as_transport_error() {
        let mock = MockTransport::default();
        mock.disconnect();
        let mut d = Deck::new(Kind::Mk2, mock);
        assert_eq!(
            d.set_brightness(10),
            Err(DeckError::Transport(TransportError::Disconnected))
        );
    }

    #[test]
    fn reads_firmware_string() {
        let mock = MockTransport::default();
        let mut fw = vec![0u8; 32];
        fw[0] = 0x05;
        fw[6..11].copy_from_slice(b"1.0.0");
        mock.set_feature(0x05, fw);
        let mut d = Deck::new(Kind::Mk2, mock);
        assert_eq!(d.firmware_version().unwrap().as_deref(), Some("1.0.0"));
    }
}
