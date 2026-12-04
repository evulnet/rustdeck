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
