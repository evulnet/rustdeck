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
    /// Show `frames` on `key`. With `resume`, an animation already playing
    /// there with as many frames carries on from its current frame (a press
    /// or release swapping in the other variant of the same animation).
    SetKey {
        key: u8,
        frames: KeyFrames,
        resume: bool,
    },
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
        Some((self.0.kind(), Box::new(self.0.clone())))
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
/// A wall-clock gap this long between loop ticks (normally ~8 ms) means the
/// machine slept. The deck may have reset its screen without the handle
/// failing, so reconnect, which repaints every key and restores brightness.
const SLEPT_AFTER: Duration = Duration::from_secs(5);

/// Whether the wall clock jumped by more than [`SLEPT_AFTER`]. Uses
/// `SystemTime`, because `Instant` doesn't count suspended time on every OS.
fn slept(prev: std::time::SystemTime, now: std::time::SystemTime) -> bool {
    now.duration_since(prev).is_ok_and(|gap| gap > SLEPT_AFTER)
}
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
        model: kind.name().into(),
        key_count: kind.key_count(),
        firmware,
    };
    let _ = events.send(Event::Connected { kind, status });
    let mut anims: Vec<Option<Anim>> = (0..kind.key_count()).map(|_| None).collect();
    let lost = |e: sd_hw::deck::DeckError| Exit::Lost(e.to_string());
    let mut last_tick = std::time::SystemTime::now();
    loop {
        let now = std::time::SystemTime::now();
        if slept(last_tick, now) {
            return Exit::Lost("system resumed from sleep; reconnecting".into());
        }
        last_tick = now;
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
                Ok(Command::SetKey {
                    key,
                    frames,
                    resume,
                }) => {
                    let Some(slot) = anims.get_mut(usize::from(key)) else {
                        continue;
                    };
                    if frames.is_empty() {
                        continue;
                    }
                    let (idx, due) = match slot {
                        Some(a) if resume && a.frames.len() == frames.len() => (a.idx, a.due),
                        _ => (0, Instant::now() + frames[0].1),
                    };
                    if let Err(e) = deck.set_key_image(key, &frames[idx].0) {
                        return lost(e);
                    }
                    *slot = (frames.len() > 1).then_some(Anim { frames, idx, due });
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

#[cfg(test)]
mod tests {
    use super::*;
    use sd_hw::mock::MockTransport;

    /// Ten distinct fake frames (the device thread only frames the bytes).
    fn anim(tag: u8) -> KeyFrames {
        Arc::new(
            (0..10u8)
                .map(|i| (vec![tag, i, 0xAA], Duration::from_millis(40)))
                .collect(),
        )
    }

    fn last_image(mock: &MockTransport, key: u8) -> Option<Vec<u8>> {
        mock.images_for_key(key).pop()
    }

    fn wait_until(mut f: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !f() {
            assert!(Instant::now() < deadline, "timed out");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_long_wall_clock_gap_means_the_machine_slept() {
        let t = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        assert!(!slept(t, t + Duration::from_millis(8)));
        assert!(!slept(t, t + Duration::from_secs(2)));
        assert!(slept(t, t + Duration::from_secs(3600)));
        // The clock going backwards (NTP step) is not a sleep.
        assert!(!slept(t, t - Duration::from_secs(60)));
    }

    #[test]
    fn resume_keeps_the_animation_phase_and_a_new_animation_restarts() {
        let mock = MockTransport::default();
        let (etx, _erx) = tokio::sync::mpsc::unbounded_channel();
        let dev = spawn(MockConnector(mock.clone()), etx);
        dev.send(Command::SetKey {
            key: 3,
            frames: anim(b'N'),
            resume: false,
        });
        // Let it play into the loop: frame 2 or later.
        wait_until(|| last_image(&mock, 3).is_some_and(|f| f[0] == b'N' && f[1] >= 2));

        // A press swaps in the pressed variant: same frame, not frame 0.
        dev.send(Command::SetKey {
            key: 3,
            frames: anim(b'P'),
            resume: true,
        });
        wait_until(|| last_image(&mock, 3).is_some_and(|f| f[0] == b'P'));
        let first_pressed = mock
            .images_for_key(3)
            .into_iter()
            .find(|f| f[0] == b'P')
            .unwrap();
        assert!(
            first_pressed[1] >= 2,
            "restarted at frame {}",
            first_pressed[1]
        );

        // New content (resume: false) starts from frame 0.
        dev.send(Command::SetKey {
            key: 3,
            frames: anim(b'X'),
            resume: false,
        });
        wait_until(|| last_image(&mock, 3).is_some_and(|f| f[0] == b'X'));
        let first_new = mock
            .images_for_key(3)
            .into_iter()
            .find(|f| f[0] == b'X')
            .unwrap();
        assert_eq!(first_new[1], 0);
        dev.send(Command::Shutdown);
    }
}
