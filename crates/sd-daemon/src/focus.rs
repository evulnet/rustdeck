//! Switching profiles by the focused app (`[focus]` in settings): a thread
//! asks the OS once a second which app has the focus (sd-focus), and when
//! that changes the daemon shows each deck the profile its rules name.

use std::sync::Arc;
use std::time::{Duration, Instant};

use sd_proto::focus::is_own_app;
use sd_proto::ProfileName;

use crate::core::Daemon;

/// How many recently focused apps `GetFocus` lists.
pub const RECENT: usize = 20;

#[derive(Debug, Default)]
pub struct FocusState {
    pub supported: bool,
    pub current: Option<String>,
    /// Most recent first, without rustdeck's own programs.
    pub recent: Vec<String>,
}

enum Seen {
    Supported(bool),
    App(Option<String>),
}

/// Start watching the focus. The thread ends when the daemon does.
pub fn spawn(d: Arc<Daemon>) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let thread = std::thread::Builder::new()
        .name("focus".into())
        .spawn(move || {
            let mut watcher = None;
            let mut tried: Option<Instant> = None;
            let mut prev: Option<String> = None;
            loop {
                // No display yet (a daemon started before the desktop):
                // try again now and then.
                if watcher.is_none() && tried.is_none_or(|t| t.elapsed() > Duration::from_secs(30))
                {
                    watcher = sd_focus::Watcher::new();
                    tried = Some(Instant::now());
                    if tx.send(Seen::Supported(watcher.is_some())).is_err() {
                        return;
                    }
                }
                let app = watcher.as_mut().and_then(|w| w.focused());
                if app != prev {
                    prev = app.clone();
                    if tx.send(Seen::App(app)).is_err() {
                        return;
                    }
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        });
    if let Err(e) = thread {
        eprintln!("focus: can't start the watcher: {e}");
        return;
    }
    tokio::spawn(async move {
        while let Some(seen) = rx.recv().await {
            match seen {
                Seen::Supported(s) => d.core().focus.supported = s,
                Seen::App(app) => d.on_focus(app),
            }
        }
    });
}

impl Daemon {
    /// `app` has the focus now (`None`: nothing, or it can't be told).
    pub fn on_focus(&self, app: Option<String>) {
        let mut c = self.core();
        c.focus.current = app.clone();
        let Some(app) = app.filter(|a| !is_own_app(a)) else {
            return;
        };
        let recent = &mut c.focus.recent;
        recent.retain(|a| a != &app);
        recent.insert(0, app.clone());
        recent.truncate(RECENT);
        let wanted: Vec<(usize, ProfileName)> = c
            .decks
            .iter()
            .enumerate()
            .filter(|(_, d)| !d.id.is_empty())
            .filter_map(|(i, d)| {
                let name = c.settings.decks.get(&d.id).and_then(|s| s.name.as_deref());
                let t = c.settings.focus.target(&app, &d.id, name)?;
                (*t != d.profile.name).then(|| (i, t.clone()))
            })
            .collect();
        if wanted.is_empty() {
            return;
        }
        for (i, name) in wanted {
            if let Err(e) = c.focus_switch(i, &name) {
                eprintln!("focus: {app}: {e}");
            }
            self.send_brightness(&mut c.decks[i]);
        }
        drop(c);
        self.refresh.notify_one();
    }
}
