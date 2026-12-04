//! The device thread: sole owner of the HID handle. Reconnects on its own,
//! plays per-key animations, and reports key events and (dis)connects.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use sd_hw::{Deck, KeyEvent, Kind, Transport};
use sd_proto::ipc::DeviceStatus;
use tokio::sync::mpsc::UnboundedSender;

/// One key's content: device-encoded frames with delays (one frame = still).
pub type KeyFrames = Arc<Vec<(Vec<u8>, Duration)>>;

pub enum Command {
    SetKey { key: u8, frames: KeyFrames },
    Brightness(u8),
    Shutdown,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Connected { kind: Kind, status: DeviceStatus },
    Disconnected(String),
    Key(KeyEvent),
}

/// Finds and opens a device. `None` = nothing attached right now.
pub trait Connector: Send + 'static {
    fn connect(&mut self) -> Option<(Kind, Box<dyn Transport>)>;
}

/// Real hardware via `sd-hw`'s HID transport.
pub struct HidConnector;

impl Connector for HidConnector {
    fn connect(&mut self) -> Option<(Kind, Box<dyn Transport>)> {
        let found = sd_hw::hid::enumerate().ok()?.into_iter().next()?;
        let t = found.open().ok()?;
        Some((found.kind, Box::new(t)))
    }
}

/// A [`sd_hw::mock::MockTransport`] that is always attached (tests, `--mock`).
pub struct MockConnector(pub sd_hw::mock::MockTransport);

impl Connector for MockConnector {
    fn connect(&mut self) -> Option<(Kind, Box<dyn Transport>)> {
        Some((Kind::Mk2, Box::new(self.0.clone())))
    }
}

#[derive(Clone)]
pub struct DeviceHandle {
    tx: Sender<Command>,
}

impl DeviceHandle {
    pub fn send(&self, c: Command) {
        let _ = self.tx.send(c);
    }
}

const RECONNECT_EVERY: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(8);

pub fn spawn(mut connector: impl Connector, events: UnboundedSender<Event>) -> DeviceHandle {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("streamdeck-device".into())
        .spawn(move || loop {
            match connector.connect() {
                Some((kind, t)) => {
                    let reason = run_connected(Deck::new(kind, t), &rx, &events);
                    match reason {
                        Exit::Shutdown => return,
                        Exit::Lost(why) => {
                            let _ = events.send(Event::Disconnected(why));
                        }
                    }
                }
                None => {
                    // Discard queued commands while detached: the daemon
                    // repaints everything on the next Connected event.
                    let deadline = Instant::now() + RECONNECT_EVERY;
                    loop {
                        let left = deadline.saturating_duration_since(Instant::now());
                        match rx.recv_timeout(left) {
                            Ok(Command::Shutdown) | Err(RecvTimeoutError::Disconnected) => return,
                            Ok(_) => continue,
                            Err(RecvTimeoutError::Timeout) => break,
                        }
                    }
                }
            }
        })
        .expect("spawn device thread");
    DeviceHandle { tx }
}

enum Exit {
    Shutdown,
    Lost(String),
}

struct Anim {
    frames: KeyFrames,
    idx: usize,
    due: Instant,
}

fn run_connected(
    mut deck: Deck<Box<dyn Transport>>,
    rx: &Receiver<Command>,
    events: &UnboundedSender<Event>,
) -> Exit {
    let kind = deck.kind();
    let firmware = deck.firmware_version().ok().flatten();
    let status = DeviceStatus {
        model: format!("{kind:?}"),
        key_count: kind.key_count(),
        firmware,
    };
    let _ = events.send(Event::Connected { kind, status });
    let mut anims: Vec<Option<Anim>> = (0..kind.key_count()).map(|_| None).collect();
    let lost = |e: sd_hw::deck::DeckError| Exit::Lost(e.to_string());
    loop {
        // 1. Input (bounded wait doubles as the loop's tick).
        match deck.poll(POLL) {
            Ok(evs) => {
                for e in evs {
                    let _ = events.send(Event::Key(e));
                }
            }
            Err(e) => return lost(e),
        }
        // 2. Commands.
        loop {
            match rx.try_recv() {
                Ok(Command::Shutdown) | Err(mpsc::TryRecvError::Disconnected) => {
                    // Leave the deck on its idle screen rather than stale tiles.
                    let _ = deck.reset();
                    return Exit::Shutdown;
                }
                Ok(Command::Brightness(p)) => {
                    if let Err(e) = deck.set_brightness(p) {
                        return lost(e);
                    }
                }
                Ok(Command::SetKey { key, frames }) => {
                    let Some(slot) = anims.get_mut(usize::from(key)) else {
                        continue;
                    };
                    let Some((first, delay)) = frames.first() else {
                        continue;
                    };
                    if let Err(e) = deck.set_key_image(key, first) {
                        return lost(e);
                    }
                    *slot = (frames.len() > 1).then(|| Anim {
                        due: Instant::now() + *delay,
                        frames: frames.clone(),
                        idx: 0,
                    });
                }
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        // 3. Animation frames that are due.
        let now = Instant::now();
        for (key, slot) in anims.iter_mut().enumerate() {
            let Some(a) = slot else { continue };
            if now < a.due {
                continue;
            }
            a.idx = (a.idx + 1) % a.frames.len();
            let (jpeg, delay) = &a.frames[a.idx];
            if let Err(e) = deck.set_key_image(key as u8, jpeg) {
                return lost(e);
            }
            // Schedule from the previous due time so playback doesn't drift,
            // but never try to catch up on more than one missed frame.
            a.due = (a.due + *delay).max(now);
        }
    }
}
