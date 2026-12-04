//! Blocking transport abstraction. The daemon runs the device on its own thread,
//! so a blocking interface keeps `sd-hw` free of any async runtime choice.

use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    /// The device went away (unplugged, handle closed).
    Disconnected,
    /// Any other OS-level failure, with the backend's message.
    Io(String),
}

impl std::fmt::Display for TransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TransportError::Disconnected => write!(f, "device disconnected"),
            TransportError::Io(m) => write!(f, "hid i/o error: {m}"),
        }
    }
}

impl std::error::Error for TransportError {}

/// One open device. Every report passed in or out starts with its report id.
pub trait Transport: Send {
    fn write_output(&mut self, report: &[u8]) -> Result<(), TransportError>;
    fn write_feature(&mut self, report: &[u8]) -> Result<(), TransportError>;
    /// `buf[0]` must hold the report id to fetch. Returns bytes read.
    fn read_feature(&mut self, buf: &mut [u8]) -> Result<usize, TransportError>;
    /// Wait up to `timeout` for one input report. `Ok(None)` on timeout.
    fn read_input(
        &mut self,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<Option<usize>, TransportError>;
}

impl<T: Transport + ?Sized> Transport for Box<T> {
    fn write_output(&mut self, report: &[u8]) -> Result<(), TransportError> {
        (**self).write_output(report)
    }
    fn write_feature(&mut self, report: &[u8]) -> Result<(), TransportError> {
        (**self).write_feature(report)
    }
    fn read_feature(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
        (**self).read_feature(buf)
    }
    fn read_input(
        &mut self,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<Option<usize>, TransportError> {
        (**self).read_input(buf, timeout)
    }
}
