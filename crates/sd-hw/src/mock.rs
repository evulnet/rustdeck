//! In-memory [`Transport`] for hermetic tests. Clones share state, so a test can
//! keep a handle while the [`crate::Deck`] owns another.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::transport::{Transport, TransportError};

#[derive(Default)]
struct State {
    outputs: Vec<Vec<u8>>,
    features: Vec<Vec<u8>>,
    feature_replies: HashMap<u8, Vec<u8>>,
    inputs: VecDeque<Vec<u8>>,
    disconnected: bool,
}

#[derive(Clone, Default)]
pub struct MockTransport(Arc<Mutex<State>>);

impl MockTransport {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn push_input(&self, report: Vec<u8>) {
        self.state().inputs.push_back(report);
    }

    pub fn set_feature(&self, report_id: u8, reply: Vec<u8>) {
        self.state().feature_replies.insert(report_id, reply);
    }

    pub fn disconnect(&self) {
        self.state().disconnected = true;
    }

    /// Queue a key-state report with exactly `pressed` keys down (MK.2 layout).
    pub fn push_keys(&self, pressed: &[u8]) {
        let mut r = vec![0u8; 512];
        r[..4].copy_from_slice(&[0x01, 0x00, 15, 0]);
        for &k in pressed {
            if let Some(b) = r.get_mut(4 + usize::from(k)) {
                *b = 1;
            }
        }
        self.push_input(r);
    }

    /// Image reports per key since the last [`MockTransport::clear`].
    pub fn image_writes_per_key(&self) -> std::collections::BTreeMap<u8, usize> {
        let mut m = std::collections::BTreeMap::new();
        for r in self
            .state()
            .outputs
            .iter()
            .filter(|r| r.first() == Some(&0x02))
        {
            if r[3] == 1 {
                *m.entry(r[2]).or_insert(0) += 1;
            }
        }
        m
    }

    /// The images written to `key`, reassembled from their pages, oldest first.
    pub fn images_for_key(&self, key: u8) -> Vec<Vec<u8>> {
        let mut done = Vec::new();
        let mut cur = Vec::new();
        for r in self.state().outputs.iter() {
            if r.first() != Some(&0x02) || r.get(2) != Some(&key) || r.len() < 8 {
                continue;
            }
            let len = usize::from(u16::from_le_bytes([r[4], r[5]]));
            cur.extend_from_slice(&r[8..8 + len.min(r.len() - 8)]);
            if r[3] == 1 {
                done.push(std::mem::take(&mut cur));
            }
        }
        done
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
