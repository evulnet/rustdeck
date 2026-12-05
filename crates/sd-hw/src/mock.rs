//! In-memory [`Transport`] for hermetic tests. Clones share state, so a test can
//! keep a handle while the [`crate::Deck`] owns another.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::codec;
use crate::kind::{Kind, Protocol};
use crate::transport::{Transport, TransportError};

#[derive(Default)]
struct State {
    outputs: Vec<Vec<u8>>,
    features: Vec<Vec<u8>>,
    feature_replies: HashMap<u8, Vec<u8>>,
    inputs: VecDeque<Vec<u8>>,
    disconnected: bool,
    kind: Kind,
}

/// A simulated deck. [`MockTransport::default`] is an MK.2; use
/// [`MockTransport::new`] for another model. Key and image helpers speak
/// that model's report layout.
#[derive(Clone, Default)]
pub struct MockTransport(Arc<Mutex<State>>);

impl MockTransport {
    pub fn new(kind: Kind) -> MockTransport {
        let m = MockTransport::default();
        m.state().kind = kind;
        m
    }

    pub fn kind(&self) -> Kind {
        self.state().kind
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn push_input(&self, report: Vec<u8>) {
        self.state().inputs.push_back(report);
    }

    pub fn set_feature(&self, report_id: u8, reply: Vec<u8>) {
        self.state().feature_replies.insert(report_id, reply);
    }

    /// Simulate unplugging: every call fails until [`MockTransport::reconnect`].
    pub fn disconnect(&self) {
        self.state().disconnected = true;
    }

    /// Simulate plugging it back in (queued input is dropped, as on hardware).
    pub fn reconnect(&self) {
        let mut st = self.state();
        st.disconnected = false;
        st.inputs.clear();
    }

    pub fn is_disconnected(&self) -> bool {
        self.state().disconnected
    }

    /// Queue a key-state report with exactly `pressed` keys down.
    pub fn push_keys(&self, pressed: &[u8]) {
        let kind = self.kind();
        let n = kind.key_count();
        let mut r = vec![0u8; kind.input_report_len()];
        let offset = match kind.protocol() {
            Protocol::Gen2 => {
                r[..4].copy_from_slice(&[0x01, 0x00, n, 0]);
                4
            }
            Protocol::Gen1 => {
                r[0] = 0x01;
                1
            }
        };
        for &k in pressed.iter().filter(|&&k| k < n) {
            r[offset + usize::from(k)] = 1;
        }
        self.push_input(r);
    }

    /// `(key, is_last, payload)` of an image report, in this model's layout.
    fn image_page(kind: Kind, r: &[u8]) -> Option<(u8, bool, &[u8])> {
        match kind.protocol() {
            Protocol::Gen2 => {
                if r.first() != Some(&0x02) || r.get(1) != Some(&0x07) || r.len() < 8 {
                    return None;
                }
                let len = usize::from(u16::from_le_bytes([r[4], r[5]]));
                Some((r[2], r[3] == 1, &r[8..8 + len.min(r.len() - 8)]))
            }
            // Gen 1 pages carry no length: the last page is zero padded.
            Protocol::Gen1 => {
                if r.first() != Some(&0x02) || r.get(1) != Some(&0x01) || r.len() < 16 {
                    return None;
                }
                let last = r[4] == 1;
                let mut body = &r[16..];
                if last {
                    let end = body.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
                    body = &body[..end];
                }
                Some((r[5].checked_sub(1)?, last, body))
            }
        }
    }

    /// Image reports per key since the last [`MockTransport::clear`].
    pub fn image_writes_per_key(&self) -> std::collections::BTreeMap<u8, usize> {
        let st = self.state();
        let mut m = std::collections::BTreeMap::new();
        for (key, last, _) in st
            .outputs
            .iter()
            .filter_map(|r| Self::image_page(st.kind, r))
        {
            if last {
                *m.entry(key).or_insert(0) += 1;
            }
        }
        m
    }

    /// The images written to `key`, reassembled from their pages, oldest first.
    /// (Gen 1 images lose trailing zero bytes; a BMP's last pixels may be black.)
    pub fn images_for_key(&self, key: u8) -> Vec<Vec<u8>> {
        let st = self.state();
        let mut done = Vec::new();
        let mut cur = Vec::new();
        for (k, last, body) in st
            .outputs
            .iter()
            .filter_map(|r| Self::image_page(st.kind, r))
        {
            if k != key {
                continue;
            }
            cur.extend_from_slice(body);
            if last {
                done.push(std::mem::take(&mut cur));
            }
        }
        done
    }

    /// Answer the firmware/serial feature reads the way this model does.
    pub fn with_identity(self, firmware: &str, serial: &str) -> MockTransport {
        let kind = self.kind();
        let (fw_id, sn_id) = codec::string_reports(kind);
        for (id, text) in [(fw_id, firmware), (sn_id, serial)] {
            let mut r = vec![0u8; 32];
            r[0] = id;
            let at = codec::string_offset(kind, id);
            r[at..at + text.len()].copy_from_slice(text.as_bytes());
            self.set_feature(id, r);
        }
        self
    }

    pub fn clear(&self) {
        let mut st = self.state();
        st.outputs.clear();
        st.features.clear();
    }

    /// Output reports written so far.
    pub fn outputs(&self) -> Vec<Vec<u8>> {
        self.state().outputs.clone()
    }

    /// Feature reports written so far.
    pub fn features(&self) -> Vec<Vec<u8>> {
        self.state().features.clone()
    }

    fn check(&self) -> Result<(), TransportError> {
        if self.state().disconnected {
            Err(TransportError::Disconnected)
        } else {
            Ok(())
        }
    }
}

impl Transport for MockTransport {
    fn write_output(&mut self, report: &[u8]) -> Result<(), TransportError> {
        self.check()?;
        self.state().outputs.push(report.to_vec());
        Ok(())
    }

    fn write_feature(&mut self, report: &[u8]) -> Result<(), TransportError> {
        self.check()?;
        self.state().features.push(report.to_vec());
        Ok(())
    }

    fn read_feature(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
        self.check()?;
        let st = self.state();
        let reply = st
            .feature_replies
            .get(&buf[0])
            .ok_or_else(|| TransportError::Io(format!("no feature report {:#04x}", buf[0])))?;
        let n = reply.len().min(buf.len());
        buf[..n].copy_from_slice(&reply[..n]);
        Ok(n)
    }

    fn read_input(
        &mut self,
        buf: &mut [u8],
        _timeout: Duration,
    ) -> Result<Option<usize>, TransportError> {
        self.check()?;
        let Some(r) = self.state().inputs.pop_front() else {
            return Ok(None);
        };
        let n = r.len().min(buf.len());
        buf[..n].copy_from_slice(&r[..n]);
        Ok(Some(n))
    }
}
