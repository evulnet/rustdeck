//! Real-device [`Transport`] over the OS HID class driver via `async-hid`
//! (pure Rust: Win32 HID API, Linux hidraw, macOS IOHIDManager). On Windows the
//! deck stays on its inbox `HidUsb` driver — no WinUSB rebinding.
//!
//! Input reports are read on a dedicated thread and handed over a channel, so
//! `read_input` timeouts never cancel an in-flight OS read.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use async_hid::{
    AsyncHidFeatureHandle, AsyncHidRead, AsyncHidWrite, Device, DeviceFeatureHandle, DeviceWriter,
    HidBackend,
};
use futures_lite::{future::block_on, StreamExt};

use crate::kind::Kind;
use crate::transport::{Transport, TransportError};

/// A deck found during enumeration, not yet opened.
#[derive(Debug)]
pub struct FoundDeck {
    /// Stable hardware id: the USB serial number, or the OS device path when
    /// the deck reports none (then it changes if the deck moves port).
    pub id: String,
    pub kind: Kind,
    pub name: String,
    pub vendor_id: u16,
    pub product_id: u16,
    pub usage_page: u16,
    pub usage_id: u16,
    pub serial_number: Option<String>,
    /// The OS device path, stable while it stays on the same port.
    pub path: String,
    /// The id came from a serial that looks garbled (see [`plausible_serial`]):
    /// worth reading again before trusting it.
    pub doubtful: bool,
    device: Device,
}

/// Whether `s` looks like a real Stream Deck serial: ASCII letters, digits,
/// `-` or `_`. Seen on Windows: a read while the deck was waking up gave
/// every other character as garbage (`A7FϸA4͈1…`), which would otherwise
/// register the deck again as a new one.
pub fn plausible_serial(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn io(e: impl std::fmt::Display) -> TransportError {
    TransportError::Io(e.to_string())
}

/// List every attached, supported Stream Deck.
pub fn enumerate() -> Result<Vec<FoundDeck>, TransportError> {
    block_on(async {
        let backend = HidBackend::default();
        let devices: Vec<Device> = backend.enumerate().await.map_err(io)?.collect().await;
        Ok(devices
            .into_iter()
            .filter_map(|d| {
                let kind = Kind::detect(d.vendor_id, d.product_id, &d.name)?;
                let serial = d
                    .serial_number
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let path = format!("{:?}", d.id);
                let doubtful = serial.is_some_and(|s| !plausible_serial(s));
                let id = match serial {
                    Some(s) => s.to_string(),
                    None => format!("path:{path}"),
                };
                Some(FoundDeck {
                    id,
                    kind,
                    name: d.name.clone(),
                    vendor_id: d.vendor_id,
                    product_id: d.product_id,
                    usage_page: d.usage_page,
                    usage_id: d.usage_id,
                    serial_number: d.serial_number.clone(),
                    path,
                    doubtful,
                    device: d,
                })
            })
            // One entry per deck, even if it exposes several HID collections.
            .fold(Vec::<FoundDeck>::new(), |mut v, d| {
                if !v.iter().any(|x| x.id == d.id) {
                    v.push(d);
                }
                v
            }))
    })
}

pub struct HidTransport {
    writer: DeviceWriter,
    feature: DeviceFeatureHandle,
    input: Receiver<Result<Vec<u8>, TransportError>>,
}

impl FoundDeck {
    pub fn open(&self) -> Result<HidTransport, TransportError> {
        let input_len = self.kind.input_report_len();
        let (mut reader, writer, feature) = block_on(async {
            let (r, w) = self.device.open().await.map_err(io)?;
            let f = self.device.open_feature_handle().await.map_err(io)?;
            Ok::<_, TransportError>((r, w, f))
        })?;
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("sd-hw-input".into())
            .spawn(move || {
                let mut buf = vec![0u8; input_len];
                loop {
                    let msg = match block_on(reader.read_input_report(&mut buf)) {
                        Ok(n) => Ok(buf[..n].to_vec()),
                        Err(e) => Err(io(e)),
                    };
                    let failed = msg.is_err();
                    // Receiver gone (transport dropped) or read failed: stop.
                    if tx.send(msg).is_err() || failed {
                        return;
                    }
                }
            })
            .map_err(io)?;
        Ok(HidTransport {
            writer,
            feature,
            input: rx,
        })
    }
}

impl Transport for HidTransport {
    fn write_output(&mut self, report: &[u8]) -> Result<(), TransportError> {
        block_on(self.writer.write_output_report(report)).map_err(io)
    }

    fn write_feature(&mut self, report: &[u8]) -> Result<(), TransportError> {
        block_on(self.feature.write_feature_report(report)).map_err(io)
    }

    fn read_feature(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
        block_on(self.feature.read_feature_report(buf)).map_err(io)
    }

    fn read_input(
        &mut self,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<Option<usize>, TransportError> {
        match self.input.recv_timeout(timeout) {
            Ok(Ok(r)) => {
                let n = r.len().min(buf.len());
                buf[..n].copy_from_slice(&r[..n]);
                Ok(Some(n))
            }
            Ok(Err(e)) => Err(e),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(TransportError::Disconnected),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::plausible_serial;

    #[test]
    fn garbled_serials_are_spotted() {
        assert!(plausible_serial("A7FZA6421J34P8"));
        assert!(plausible_serial("CL12-K_3"));
        assert!(!plausible_serial("A7F\u{3f8}A4\u{348}1\u{203}3"));
        assert!(!plausible_serial(""));
        assert!(!plausible_serial("has space"));
    }
}
