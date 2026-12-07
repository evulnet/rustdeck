//! Several decks on one daemon (simulated): each remembers its own profile by
//! hardware id, live tiles show everywhere, unplugging one leaves the others
//! alone, and requests can be aimed at a deck by id or name.

use std::time::{Duration, Instant};

use sd_config::ipc::IpcClient;
use sd_config::Paths;
use sd_daemon::{start, IpcMode, Options, Running};
use sd_hw::mock::MockTransport;
use sd_hw::Kind;
use sd_proto::ipc::{DaemonSettings, DeckInfo, IpcRequest as Q, IpcResponse as R};
use sd_proto::{Content, Label, Profile, ProfileName, Tile, TileId, TileState};

struct Decks {
    dir: tempfile::TempDir,
    paths: Paths,
    mocks: Vec<MockTransport>,
    running: Option<Running>,
}

impl Drop for Decks {
    fn drop(&mut self) {
        if let Some(r) = self.running.take() {
            r.shutdown();
        }
    }
}

async fn wait_for(mut f: impl FnMut() -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

impl Decks {
    async fn start(kinds: &[Kind]) -> Decks {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let mut s = DaemonSettings::default();
        s.lan.listen = "127.0.0.1:0".into();
        sd_config::settings::save(&paths.settings_file(), &s).unwrap();
        let mocks = kinds.iter().map(|k| MockTransport::new(*k)).collect();
        let mut d = Decks {
            dir,
            paths,
            mocks,
            running: None,
        };
        d.boot().await;
        d
    }

    /// (Re)start the daemon on the same config and decks; waits for every
    /// deck's first full paint.
    async fn boot(&mut self) {
        if let Some(r) = self.running.take() {
            r.shutdown();
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        for m in &self.mocks {
            m.clear();
        }
        self.running = Some(
            start(Options {
                paths: self.paths.clone(),
                mock: self.mocks.clone(),
                mock_dump: None,
                ipc: IpcMode::platform_default(),
            })
            .await
            .unwrap(),
        );
        for m in &self.mocks {
            let n = usize::from(m.kind().key_count());
            wait_for(|| m.image_writes_per_key().len() == n, "initial paint").await;
        }
    }

    async fn ipc(&self, q: Q) -> R {
        let paths = self.paths.clone();
        tokio::task::spawn_blocking(move || {
            IpcClient::connect(&paths).unwrap().request(&q).unwrap()
        })
        .await
        .unwrap()
    }

    async fn on(&self, deck: &str, q: Q) -> R {
        self.ipc(Q::ForDeck {
            deck: deck.into(),
            request: Box::new(q),
        })
        .await
    }

    async fn ok(&self, q: Q) {
        assert_eq!(self.ipc(q).await, R::Ok);
    }

    async fn decks(&self) -> Vec<DeckInfo> {
        match self.ipc(Q::ListDecks).await {
            R::Decks { decks } => decks,
            other => panic!("{other:?}"),
        }
    }

    /// Wait until deck `id` is listed as (dis)connected.
    async fn wait_connected(&self, id: &str, connected: bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let decks = self.decks().await;
            if decks.iter().any(|x| x.id == id && x.connected == connected) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "deck {id} never became connected={connected}: {decks:?}"
            );
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }

    async fn active_on(&self, deck: &str) -> ProfileName {
        match self.on(deck, Q::Status).await {
            R::Status { status } => status.active_profile,
            other => panic!("{other:?}"),
        }
    }
}

fn labelled(key: u8, text: &str) -> Tile {
    Tile {
        label: Some(Label::new(text)),
        ..Tile::visual(key)
    }
}

fn live(key: u8, id: &str) -> Tile {
    Tile {
        key,
        content: Content::Live {
            look: None,
            id: TileId::new(id).unwrap(),
            icon: None,
            bg: None,
            stale_after_secs: None,
            rules: vec![],
            tint: None,
        },
        ..Tile::visual(key)
    }
}

fn profile(name: &str, tiles: Vec<Tile>) -> Profile {
    let mut p = Profile::new(ProfileName::new(name).unwrap());
    for t in tiles {
        p.set_tile(t);
    }
    p
}

#[tokio::test]
async fn each_deck_keeps_its_own_profile_across_restarts() {
    let mut d = Decks::start(&[Kind::Mk2, Kind::Xl]).await;
    let decks = d.decks().await;
    assert_eq!(decks.len(), 2);
    assert!(decks.iter().all(|x| x.connected));
    let xl = decks.iter().find(|x| x.rows == 4).unwrap().id.clone();
    assert_eq!(xl, "mock-2");

    // The XL gets a profile using its 32nd key; the MK.2 is untouched.
    d.ok(Q::ForDeck {
        deck: xl.clone(),
        request: Box::new(Q::PutProfile {
            profile: profile("big", vec![labelled(31, "End")]),
        }),
    })
    .await;
    d.mocks[0].clear();
    d.mocks[1].clear();
    assert_eq!(
        d.on(
            &xl,
            Q::SwitchProfile {
                name: ProfileName::new("big").unwrap(),
            }
        )
        .await,
        R::Ok
    );
    wait_for(|| !d.mocks[1].images_for_key(31).is_empty(), "XL key 31").await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(
        d.mocks[0].image_writes_per_key().is_empty(),
        "the MK.2 wasn't repainted"
    );
    assert_eq!(d.active_on(&xl).await.as_str(), "big");
    assert_eq!(d.active_on("mock-1").await.as_str(), "default");
    // The default deck (no ForDeck) is the first one attached.
    let R::Status { status } = d.ipc(Q::Status).await else {
        panic!()
    };
    assert_eq!(status.deck.as_deref(), Some("mock-1"));
    assert_eq!((status.rows, status.cols), (3, 5));
    assert_eq!(status.decks.len(), 2);

    // A profile is checked against the deck it's aimed at.
    assert!(matches!(
        d.on(
            "mock-1",
            Q::PutProfile {
                profile: profile("big", vec![labelled(31, "End")]),
            }
        )
        .await,
        R::Error { .. }
    ));

    // Names: set, used to address the deck (any case), unique.
    d.ok(Q::RenameDeck {
        deck: xl.clone(),
        name: Some("  Right ".into()),
    })
    .await;
    assert_eq!(d.active_on("right").await.as_str(), "big");
    assert!(matches!(
        d.ipc(Q::RenameDeck {
            deck: "mock-1".into(),
            name: Some("RIGHT".into()),
        })
        .await,
        R::Error { .. }
    ));
    assert!(matches!(d.on("nope", Q::Status).await, R::Error { .. }));

    // A profile a deck shows can't be deleted.
    let R::Error { message } = d
        .ipc(Q::DeleteProfile {
            name: ProfileName::new("big").unwrap(),
        })
        .await
    else {
        panic!("deleted a profile in use")
    };
    assert!(message.contains("Right"), "{message}");

    // Remembered on disk by hardware id, and restored after a restart.
    let s = sd_config::settings::load(&d.paths.settings_file()).unwrap();
    assert_eq!(s.decks["mock-2"].profile.as_str(), "big");
    assert_eq!(s.decks["mock-2"].name.as_deref(), Some("Right"));
    assert_eq!(s.decks["mock-2"].model.as_deref(), Some("xl"));
    d.boot().await;
    assert_eq!(d.active_on("Right").await.as_str(), "big");
    assert_eq!(d.active_on("mock-1").await.as_str(), "default");
    let _ = &d.dir;
}

#[tokio::test]
async fn a_live_push_shows_on_every_deck_with_that_tile() {
    let d = Decks::start(&[Kind::Mk2, Kind::Mini]).await;
    d.ok(Q::PutProfile {
        profile: profile("default", vec![live(0, "nas.disk")]),
    })
    .await;
    d.ok(Q::PutProfile {
        profile: profile("small", vec![live(5, "nas.disk")]),
    })
    .await;
    assert_eq!(
        d.on(
            "mock-2",
            Q::SwitchProfile {
                name: ProfileName::new("small").unwrap(),
            }
        )
        .await,
        R::Ok
    );
    tokio::time::sleep(Duration::from_millis(150)).await;
    d.mocks[0].clear();
    d.mocks[1].clear();
    d.ok(Q::SimulatePush {
        id: TileId::new("nas.disk").unwrap(),
        state: TileState {
            title: Some("NAS".into()),
            ..TileState::default()
        },
    })
    .await;
    wait_for(
        || !d.mocks[0].images_for_key(0).is_empty() && !d.mocks[1].images_for_key(5).is_empty(),
        "both decks repaint the live tile",
    )
    .await;
}

#[tokio::test]
async fn unplugging_one_deck_leaves_the_other_working() {
    let d = Decks::start(&[Kind::Mk2, Kind::Mk2]).await;
    d.mocks[1].disconnect();
    d.wait_connected("mock-2", false).await;
    d.wait_connected("mock-1", true).await;

    // The first deck still takes changes.
    d.mocks[0].clear();
    d.ok(Q::PutProfile {
        profile: profile("default", vec![labelled(3, "Still")]),
    })
    .await;
    wait_for(
        || !d.mocks[0].images_for_key(3).is_empty(),
        "deck 1 repaint",
    )
    .await;

    // An unplugged deck is still listed, and editable, but can't be forgotten
    // while plugged in.
    assert!(matches!(
        d.ipc(Q::ForgetDeck {
            deck: "mock-1".into()
        })
        .await,
        R::Error { .. }
    ));

    // Plug it back in: it's found again and fully repainted.
    d.mocks[1].clear();
    d.mocks[1].reconnect();
    let n = usize::from(Kind::Mk2.key_count());
    wait_for(
        || d.mocks[1].image_writes_per_key().len() == n,
        "deck 2 repainted after replug",
    )
    .await;
    d.wait_connected("mock-2", true).await;
}

#[tokio::test]
async fn both_decks_come_back_after_a_dock_is_unplugged() {
    let d = Decks::start(&[Kind::Mk2, Kind::Xl]).await;
    for m in &d.mocks {
        m.disconnect();
    }
    // A change while both are away is shown when they return.
    d.ok(Q::PutProfile {
        profile: profile("default", vec![labelled(1, "Back")]),
    })
    .await;
    d.wait_connected("mock-1", false).await;
    d.wait_connected("mock-2", false).await;
    for m in &d.mocks {
        m.clear();
        m.reconnect();
    }
    for m in &d.mocks {
        let n = usize::from(m.kind().key_count());
        wait_for(
            || m.image_writes_per_key().len() == n,
            "full repaint on return",
        )
        .await;
    }
    assert!(d.decks().await.iter().all(|x| x.connected));
}

#[tokio::test]
async fn forgetting_an_unplugged_deck_drops_its_settings() {
    let d = Decks::start(&[Kind::Mk2, Kind::Xl]).await;
    d.ok(Q::RenameDeck {
        deck: "mock-2".into(),
        name: Some("Spare".into()),
    })
    .await;
    d.mocks[1].disconnect();
    d.wait_connected("mock-2", false).await;
    d.ok(Q::ForgetDeck {
        deck: "spare".into(),
    })
    .await;
    let decks = d.decks().await;
    assert_eq!(decks.len(), 1);
    let s = sd_config::settings::load(&d.paths.settings_file()).unwrap();
    assert!(!s.decks.contains_key("mock-2"));
}

#[cfg(unix)]
#[tokio::test]
async fn press_cooldown_stops_a_burst_and_keys_can_override_it() {
    let d = Decks::start(&[Kind::Mk2]).await;
    let log = d.dir.path().join("presses");
    let append = |key: u8| sd_proto::Action::Command {
        argv: vec![
            "sh".into(),
            "-c".into(),
            format!("echo {key} >> '{}'", log.display()),
        ],
        shell: false,
        cwd: None,
        env: Default::default(),
        timeout_secs: 5,
    };
    let mut p = profile("default", vec![]);
    p.cooldown_ms = 60_000; // global: a minute
    let mut slow = labelled(0, "Slow");
    slow.action = Some(append(0));
    let mut fast = labelled(1, "Fast");
    fast.action = Some(append(1));
    fast.cooldown_ms = Some(0); // this key: no cooldown
    p.set_tile(slow);
    p.set_tile(fast);
    d.ok(Q::PutProfile { profile: p }).await;
    for _ in 0..3 {
        for key in [0u8, 1] {
            d.mocks[0].push_keys(&[key]);
            d.mocks[0].push_keys(&[]);
        }
    }
    let count = |k: &str| {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .lines()
            .filter(|l| *l == k)
            .count()
    };
    wait_for(|| count("1") == 3, "the no-cooldown key ran every time").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(count("0"), 1, "the cooldown key ran once");

    // Over an hour is refused.
    let mut bad = profile("default", vec![]);
    bad.cooldown_ms = sd_proto::profile::MAX_COOLDOWN_MS + 1;
    assert!(matches!(
        d.ipc(Q::PutProfile { profile: bad }).await,
        R::Error { .. }
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn live_states_survive_a_restart_greyed_until_pushed_again() {
    let mut d = Decks::start(&[Kind::Mk2]).await;
    let mut t = live(0, "nas.disk");
    if let Content::Live {
        stale_after_secs, ..
    } = &mut t.content
    {
        *stale_after_secs = Some(3600);
    }
    d.ok(Q::PutProfile {
        profile: profile("default", vec![t]),
    })
    .await;
    let push = |title: &str| Q::SimulatePush {
        id: TileId::new("nas.disk").unwrap(),
        state: TileState {
            title: Some(title.into()),
            bg: Some(sd_proto::Color([0, 160, 0])),
            ..TileState::default()
        },
    };
    let last = |r: R| match r {
        R::Live { tiles } => tiles
            .into_iter()
            .find(|t| t.id.as_str() == "nas.disk")
            .and_then(|t| t.last)
            .unwrap(),
        other => panic!("{other:?}"),
    };
    let preview = |r: R| match r {
        R::Previews { keys, .. } => keys[0].clone().unwrap(),
        other => panic!("{other:?}"),
    };
    d.ok(push("one")).await;
    let fresh = last(d.ipc(Q::ListLive).await);
    assert!(!fresh.stale && fresh.source == "simulator", "{fresh:?}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    let fresh_png = preview(d.ipc(Q::Previews).await);

    d.boot().await; // shutdown saves; start loads
    let restored = last(d.ipc(Q::ListLive).await);
    assert!(restored.stale, "restored states are stale: {restored:?}");
    assert_eq!(restored.title.as_deref(), Some("one"));
    assert_eq!(restored.source, "simulator");
    let stale_png = preview(d.ipc(Q::Previews).await);
    assert_ne!(stale_png, fresh_png, "drawn greyed out");

    d.ok(push("one")).await;
    assert!(
        !last(d.ipc(Q::ListLive).await).stale,
        "a fresh push clears it"
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while preview(d.ipc(Q::Previews).await) != fresh_png {
        assert!(
            Instant::now() < deadline,
            "the key never came back to normal"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert!(d.paths.live_state_file().is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_live_state_goes_stale_after_its_tiles_limit() {
    let d = Decks::start(&[Kind::Mk2]).await;
    let mut t = live(0, "job");
    if let Content::Live {
        stale_after_secs, ..
    } = &mut t.content
    {
        *stale_after_secs = Some(1);
    }
    d.ok(Q::PutProfile {
        profile: profile("default", vec![t]),
    })
    .await;
    d.ok(Q::SimulatePush {
        id: TileId::new("job").unwrap(),
        state: TileState::default(),
    })
    .await;
    let stale = || async {
        match d.ipc(Q::ListLive).await {
            R::Live { tiles } => tiles[0].last.as_ref().unwrap().stale,
            other => panic!("{other:?}"),
        }
    };
    assert!(!stale().await);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert!(stale().await);
}
