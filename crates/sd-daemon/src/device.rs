//! The device thread: sole owner of the HID handle. Reconnects on its own,
//! plays per-key animations, and reports key events and (dis)connects.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use sd_hw::mock::MockTransport;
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
    Connected {
        deck: String,
        kind: Kind,
        status: DeviceStatus,
    },
    Disconnected {
        deck: String,
        why: String,
    },
    Key {
        deck: String,
        event: KeyEvent,
    },
}

/// Finds and opens decks.
pub trait Connector: Send + 'static {
    /// Decks attached right now: hardware id and model.
    fn scan(&mut self) -> Vec<(String, Kind)>;
    /// Open a deck the last scan found.
    fn open(&mut self, id: &str) -> Option<Box<dyn Transport>>;
}

/// Real hardware via `sd-hw`'s HID transport.
#[derive(Default)]
pub struct HidConnector {
    found: Vec<sd_hw::hid::FoundDeck>,
    /// Scans in a row that saw a garbled serial, by OS path.
    doubts: std::collections::HashMap<String, u32>,
}

/// Scans (2 s apart) a garbled-looking serial is re-read before it's
/// accepted anyway (a deck may really have an odd serial).
const DOUBT_SCANS: u32 = 5;

impl Connector for HidConnector {
    fn scan(&mut self) -> Vec<(String, Kind)> {
        self.found = sd_hw::hid::enumerate().unwrap_or_default();
        let found = std::mem::take(&mut self.found);
        let (keep, doubts) = admit(found, &self.doubts, |f| (f.path.clone(), f.doubtful));
        for (path, n) in &doubts {
            if *n == 1 {
                eprintln!("deck at {path}: serial looks garbled; reading it again");
            }
        }
        self.doubts = doubts;
        self.found = keep;
        self.found.iter().map(|f| (f.id.clone(), f.kind)).collect()
    }

    fn open(&mut self, id: &str) -> Option<Box<dyn Transport>> {
        let f = self.found.iter().find(|f| f.id == id)?;
        match f.open() {
            Ok(t) => Some(Box::new(t)),
            Err(e) => {
                eprintln!("deck {id}: cannot open: {e}");
                None
            }
        }
    }
}

/// Which of `found` to use this scan: a deck whose serial looks garbled
/// waits up to [`DOUBT_SCANS`] scans for a clean read. Returns them and the
/// new per-path doubt counts.
fn admit<T>(
    found: Vec<T>,
    doubts: &std::collections::HashMap<String, u32>,
    info: impl Fn(&T) -> (String, bool),
) -> (Vec<T>, std::collections::HashMap<String, u32>) {
    let mut next = std::collections::HashMap::new();
    let keep = found
        .into_iter()
        .filter(|f| {
            let (path, doubtful) = info(f);
            if !doubtful {
                return true;
            }
            let n = doubts.get(&path).copied().unwrap_or(0) + 1;
            next.insert(path, n);
            n > DOUBT_SCANS
        })
        .collect();
    (keep, next)
}

/// Simulated decks (tests, `--mock`), attached while not
/// [`MockTransport::disconnect`]ed.
pub struct MockConnector(pub Vec<(String, MockTransport)>);

impl Connector for MockConnector {
    fn scan(&mut self) -> Vec<(String, Kind)> {
        self.0
            .iter()
            .filter(|(_, m)| !m.is_disconnected())
            .map(|(id, m)| (id.clone(), m.kind()))
            .collect()
    }

    fn open(&mut self, id: &str) -> Option<Box<dyn Transport>> {
        self.0
            .iter()
            .find(|(i, _)| i == id)
            .map(|(_, m)| Box::new(m.clone()) as Box<dyn Transport>)
    }
}

/// Command channels to the attached decks' threads, by hardware id.
#[derive(Clone, Default)]
pub struct DeviceHub {
    decks: Arc<Mutex<HashMap<String, Sender<Command>>>>,
    stop: Arc<AtomicBool>,
    wake: Arc<Mutex<Option<Sender<()>>>>,
}

impl DeviceHub {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Sender<Command>>> {
        self.decks.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Send to one deck; dropped if it isn't attached (it is repainted in
    /// full when it connects).
    pub fn send(&self, deck: &str, c: Command) {
        if let Some(tx) = self.lock().get(deck) {
            let _ = tx.send(c);
        }
    }

    pub fn attached(&self) -> Vec<String> {
        self.lock().keys().cloned().collect()
    }

    /// Stop looking for decks and reset every attached one to its logo.
    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::SeqCst);
        for tx in self.lock().values() {
            let _ = tx.send(Command::Shutdown);
        }
        self.poke();
    }

    fn poke(&self) {
        if let Some(w) = self.wake.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
            let _ = w.send(());
        }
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

/// Start the device manager: it scans for decks every
/// [`RECONNECT_EVERY`] (and straight away when one drops out), and runs each
/// attached deck on its own thread, the sole owner of that deck's handle.
pub fn spawn(mut connector: impl Connector, events: UnboundedSender<Event>) -> DeviceHub {
    let hub = DeviceHub::default();
    let (wake_tx, wake_rx) = mpsc::channel::<()>();
    *hub.wake.lock().unwrap_or_else(|p| p.into_inner()) = Some(wake_tx.clone());
    let h = hub.clone();
    thread::Builder::new()
        .name("streamdeck-devices".into())
        .spawn(move || loop {
            if h.stop.load(Ordering::SeqCst) {
                return;
            }
            for (id, kind) in connector.scan() {
                if h.lock().contains_key(&id) {
                    continue;
                }
                let Some(t) = connector.open(&id) else {
                    continue;
                };
                let (tx, rx) = mpsc::channel();
                h.lock().insert(id.clone(), tx.clone());
                // A shutdown that came while this deck was opening didn't see
                // it: stop it here (it still resets the deck).
                if h.stop.load(Ordering::SeqCst) {
                    let _ = tx.send(Command::Shutdown);
                }
                let (h2, ev, wake) = (h.clone(), events.clone(), wake_tx.clone());
                let spawned =
                    thread::Builder::new()
                        .name("streamdeck-deck".into())
                        .spawn(move || {
                            let exit = run_connected(&id, Deck::new(kind, t), &rx, &ev);
                            h2.lock().remove(&id);
                            if let Exit::Lost(why) = exit {
                                let _ = ev.send(Event::Disconnected { deck: id, why });
                                // Look again now: after a sleep the deck is usually still there.
                                let _ = wake.send(());
                            }
                        });
                if spawned.is_err() {
                    eprintln!("cannot start a deck thread");
                }
            }
            match wake_rx.recv_timeout(RECONNECT_EVERY) {
                Ok(()) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        })
        .expect("spawn device manager");
    hub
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
    id: &str,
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
    let _ = events.send(Event::Connected {
        deck: id.to_string(),
        kind,
        status,
    });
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
                    let _ = events.send(Event::Key {
                        deck: id.to_string(),
                        event: e,
                    });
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

    #[test]
    fn a_garbled_serial_waits_for_a_clean_read_then_is_accepted_anyway() {
        let mut doubts = std::collections::HashMap::new();
        let scan = |doubts: &std::collections::HashMap<String, u32>, garbled: bool| {
            admit(vec![("good", false), ("odd", garbled)], doubts, |(p, d)| {
                (p.to_string(), *d)
            })
        };
        for _ in 0..DOUBT_SCANS {
            let (keep, next) = scan(&doubts, true);
            assert_eq!(keep.len(), 1, "only the clean deck");
            doubts = next;
        }
        let (keep, _) = scan(&doubts, true);
        assert_eq!(keep.len(), 2, "a deck that always reads odd still connects");
        let (keep, next) = scan(&doubts, false);
        assert_eq!(keep.len(), 2);
        assert!(next.is_empty(), "a clean read resets the count");
    }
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
        let dev = spawn(MockConnector(vec![("mock-1".into(), mock.clone())]), etx);
        wait_until(|| dev.attached().contains(&"mock-1".to_string()));
        dev.send(
            "mock-1",
            Command::SetKey {
                key: 3,
                frames: anim(b'N'),
                resume: false,
            },
        );
        // Let it play into the loop: frame 2 or later.
        wait_until(|| last_image(&mock, 3).is_some_and(|f| f[0] == b'N' && f[1] >= 2));

        // A press swaps in the pressed variant: same frame, not frame 0.
        dev.send(
            "mock-1",
            Command::SetKey {
                key: 3,
                frames: anim(b'P'),
                resume: true,
            },
        );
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
        dev.send(
            "mock-1",
            Command::SetKey {
                key: 3,
                frames: anim(b'X'),
                resume: false,
            },
        );
        wait_until(|| last_image(&mock, 3).is_some_and(|f| f[0] == b'X'));
        let first_new = mock
            .images_for_key(3)
            .into_iter()
            .find(|f| f[0] == b'X')
            .unwrap();
        assert_eq!(first_new[1], 0);
        dev.shutdown();
    }
}
