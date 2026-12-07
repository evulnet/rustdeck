//! End-to-end daemon tests over MockTransport: real IPC (Unix socket or TCP
//! + key), real LAN HTTP on an ephemeral loopback port, real rendering.

use std::time::{Duration, Instant};

use base64::Engine;
use sd_config::ipc::IpcClient;
use sd_config::Paths;
use sd_daemon::{start, IpcMode, Options, Running};
use sd_hw::mock::MockTransport;
use sd_proto::ipc::{DaemonSettings, IpcRequest as Q, IpcResponse as R};
use sd_proto::Action;
use sd_proto::{Color, Content, Label, Profile, ProfileName, Tile, TileId, TileState};

struct Harness {
    _dir: tempfile::TempDir,
    paths: Paths,
    mock: MockTransport,
    running: Option<Running>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        if let Some(r) = self.running.take() {
            r.shutdown();
        }
    }
}

async fn harness_with(mode: IpcMode, settings: Option<DaemonSettings>) -> Harness {
    harness_full(mode, settings, sd_hw::Kind::Mk2).await
}

async fn harness_full(
    mode: IpcMode,
    settings: Option<DaemonSettings>,
    kind: sd_hw::Kind,
) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::under(dir.path());
    let mut s = settings.unwrap_or_default();
    s.lan.listen = "127.0.0.1:0".into();
    sd_config::settings::save(&paths.settings_file(), &s).unwrap();
    let mock = MockTransport::new(kind);
    let running = start(Options {
        paths: paths.clone(),
        mock: vec![mock.clone()],
        mock_dump: None,
        ipc: mode,
    })
    .await
    .unwrap();
    let h = Harness {
        _dir: dir,
        paths,
        mock,
        running: Some(running),
    };
    // Initial paint of every key after connect.
    let n = usize::from(kind.key_count());
    h.wait_for(|| h.mock.image_writes_per_key().len() == n, "initial paint")
        .await;
    h
}

async fn harness() -> Harness {
    harness_with(IpcMode::platform_default(), None).await
}

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

impl Harness {
    /// Key `key`'s current preview PNG (base64), as the GUI sees it.
    async fn preview(&self, key: usize) -> String {
        match self.ipc(Q::Previews).await {
            R::Previews { keys, .. } => keys[key].clone().unwrap_or_default(),
            other => panic!("{other:?}"),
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

    async fn ok(&self, q: Q) {
        let r = self.ipc(q).await;
        assert_eq!(r, R::Ok);
    }

    async fn wait_for(&self, mut f: impl FnMut() -> bool, what: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !f() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn lan(&self) -> String {
        let addr = self
            .running
            .as_ref()
            .unwrap()
            .daemon
            .core()
            .lan_bound
            .expect("lan bound");
        format!("http://{addr}/api/v1")
    }

    async fn token(&self, label: &str, scopes: &[&str]) -> String {
        match self
            .ipc(Q::CreateToken {
                label: label.into(),
                scopes: scopes.iter().map(|s| s.to_string()).collect(),
            })
            .await
        {
            R::TokenCreated { token, .. } => token,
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
        label: None,
        action: None,
        press_feedback: None,
        cooldown_ms: None,
        long_press: None,
        toggle: None,
    }
}

#[tokio::test]
async fn status_and_profile_round_trip() {
    let h = harness().await;
    let R::Status { status } = h.ipc(Q::Status).await else {
        panic!()
    };
    assert_eq!((status.rows, status.cols), (3, 5));
    assert_eq!(status.device.unwrap().key_count, 15);
    assert!(status.lan_listen.unwrap().starts_with("127.0.0.1:"));

    let mut p = Profile::new(ProfileName::default());
    p.set_tile(labelled(3, "Hi"));
    h.ok(Q::PutProfile { profile: p.clone() }).await;
    let R::Profile { profile } = h.ipc(Q::GetProfile { name: None }).await else {
        panic!()
    };
    assert_eq!(profile, p);
    // Persisted by the daemon (single writer).
    let disk = sd_config::ProfileStore::new(h.paths.profiles_dir())
        .load(&p.name)
        .unwrap();
    assert_eq!(disk, p);
}

#[tokio::test]
async fn only_changed_keys_are_repainted() {
    let h = harness().await;
    h.mock.clear();
    let mut p = Profile::new(ProfileName::default());
    p.set_tile(labelled(4, "One"));
    h.ok(Q::PutProfile { profile: p.clone() }).await;
    h.wait_for(|| !h.mock.image_writes_per_key().is_empty(), "repaint")
        .await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(
        h.mock
            .image_writes_per_key()
            .keys()
            .copied()
            .collect::<Vec<_>>(),
        vec![4]
    );

    // Re-sending the same profile repaints nothing.
    h.mock.clear();
    h.ok(Q::PutProfile { profile: p }).await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(h.mock.image_writes_per_key().is_empty());
}

#[tokio::test]
async fn brightness_is_sent_and_persisted() {
    let h = harness().await;
    h.mock.clear();
    h.ok(Q::SetBrightness { percent: 33 }).await;
    h.wait_for(
        || h.mock.features().iter().any(|f| f[..3] == [0x03, 0x08, 33]),
        "brightness report",
    )
    .await;
    let R::Profile { profile } = h.ipc(Q::GetProfile { name: None }).await else {
        panic!()
    };
    assert_eq!(profile.brightness, 33);
    assert!(matches!(
        h.ipc(Q::SetBrightness { percent: 101 }).await,
        R::Error { .. }
    ));
}

#[tokio::test]
async fn profiles_switch_and_protect_active() {
    let h = harness().await;
    let mut work = Profile::new(ProfileName::new("work").unwrap());
    work.brightness = 20;
    h.ok(Q::PutProfile { profile: work }).await;
    h.ok(Q::SwitchProfile {
        name: ProfileName::new("work").unwrap(),
    })
    .await;
    let R::Profiles { names, active } = h.ipc(Q::ListProfiles).await else {
        panic!()
    };
    assert_eq!(active.as_str(), "work");
    assert_eq!(names.len(), 2);
    assert!(matches!(
        h.ipc(Q::DeleteProfile {
            name: ProfileName::new("work").unwrap()
        })
        .await,
        R::Error { .. }
    ));
    h.ok(Q::DeleteProfile {
        name: ProfileName::default(),
    })
    .await;
    let s = sd_config::settings::load(&h.paths.settings_file()).unwrap();
    assert_eq!(s.active_profile.as_str(), "work");
}

#[tokio::test]
async fn press_feedback_shows_while_held() {
    let h = harness().await;
    let mut p = Profile::new(ProfileName::default());
    p.set_tile(labelled(3, "Go")); // profile default: dim
    let mut quiet = labelled(4, "Quiet");
    quiet.press_feedback = Some(sd_proto::PressFeedback::None);
    p.set_tile(quiet);
    h.ok(Q::PutProfile { profile: p }).await;
    h.wait_for(
        || h.mock.image_writes_per_key().contains_key(&3),
        "repaint key 3",
    )
    .await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let normal = h.mock.images_for_key(3).pop().unwrap();
    h.mock.clear();

    h.mock.push_keys(&[3]);
    h.wait_for(|| !h.mock.images_for_key(3).is_empty(), "pressed image")
        .await;
    let pressed = h.mock.images_for_key(3).pop().unwrap();
    assert_ne!(pressed, normal, "held key should look different");

    h.mock.push_keys(&[]);
    h.wait_for(|| h.mock.images_for_key(3).len() >= 2, "released image")
        .await;
    assert_eq!(h.mock.images_for_key(3).pop().unwrap(), normal);

    // A key whose tile turns feedback off is not repainted on press.
    h.mock.clear();
    h.mock.push_keys(&[4]);
    h.mock.push_keys(&[]);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(h.mock.images_for_key(4).is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn physical_press_runs_command_action() {
    let h = harness().await;
    let marker = h._dir.path().join("pressed");
    let mut p = Profile::new(ProfileName::default());
    let mut t = labelled(2, "Go");
    t.action = Some(Action::Command {
        argv: vec!["touch".into(), marker.to_string_lossy().into_owned()],
        shell: false,
        cwd: None,
        env: Default::default(),
        timeout_secs: 5,
    });
    p.set_tile(t);
    h.ok(Q::PutProfile { profile: p }).await;
    h.mock.push_keys(&[2]);
    h.mock.push_keys(&[]);
    h.wait_for(|| marker.exists(), "action side effect").await;

    // TestAction (the GUI button) reports the outcome.
    let R::ActionResult { outcome } = h.ipc(Q::TestAction { key: 2 }).await else {
        panic!()
    };
    assert!(outcome.ok, "{outcome:?}");
    assert!(matches!(
        h.ipc(Q::TestAction { key: 9 }).await,
        R::Error { .. }
    ));
}

#[tokio::test]
async fn the_focused_app_picks_the_profile() {
    use sd_proto::focus::{FocusRule, FocusSettings};
    let h = harness().await;
    let active = || async {
        match h.ipc(Q::Status).await {
            R::Status { status } => status.active_profile.to_string(),
            r => panic!("{r:?}"),
        }
    };
    let name = |n: &str| ProfileName::new(n).unwrap();
    h.ok(Q::PutProfile {
        profile: Profile::new(ProfileName::default()),
    })
    .await;
    h.ok(Q::PutProfile {
        profile: Profile::new(name("stream")),
    })
    .await;
    let R::Settings { mut settings } = h.ipc(Q::GetSettings).await else {
        panic!()
    };
    settings.focus = FocusSettings {
        rules: vec![FocusRule {
            app: "OBS64.exe".into(),
            profile: name("stream"),
            deck: None,
        }],
        fallback: Some(name("nope")),
    };
    let R::Error { message } = h
        .ipc(Q::PutSettings {
            settings: settings.clone(),
        })
        .await
    else {
        panic!("a missing profile was taken")
    };
    assert!(message.contains("nope"), "{message}");
    settings.focus.fallback = Some(ProfileName::default());
    h.ok(Q::PutSettings { settings }).await;

    let focus = |app: &str| Q::SimulateFocus { app: app.into() };
    h.ok(focus("obs64")).await;
    assert_eq!(active().await, "stream");
    // Editing in rustdeck's own window leaves it.
    h.ok(focus("streamdeck-ui")).await;
    assert_eq!(active().await, "stream");
    h.ok(focus("firefox")).await;
    assert_eq!(active().await, ProfileName::default().to_string());
    let R::Focus {
        current, recent, ..
    } = h.ipc(Q::GetFocus).await
    else {
        panic!()
    };
    assert_eq!(current.as_deref(), Some("firefox"));
    assert_eq!(recent, ["firefox", "obs64"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn page_back_and_brightness_keys() {
    let h = harness().await;
    let press = |k: u8| {
        h.mock.push_keys(&[k]);
        h.mock.push_keys(&[]);
    };
    let active = || async {
        match h.ipc(Q::Status).await {
            R::Status { status } => status.active_profile.to_string(),
            r => panic!("{r:?}"),
        }
    };
    let mut home = Profile::new(ProfileName::default());
    home.brightness = 60;
    let mut go = labelled(0, "Media");
    go.action = Some(Action::Page {
        profile: ProfileName::new("media").unwrap(),
    });
    let mut up = labelled(1, "+");
    up.action = Some(Action::Brightness { step: 15 });
    home.set_tile(go);
    home.set_tile(up);
    let mut media = Profile::new(ProfileName::new("media").unwrap());
    media.brightness = 20;
    let mut back = labelled(4, "Back");
    back.action = Some(Action::Back);
    media.set_tile(back);
    h.ok(Q::PutProfile { profile: media }).await;
    h.ok(Q::PutProfile { profile: home }).await;
    h.ok(Q::SetBrightness { percent: 60 }).await;

    h.mock.clear();
    press(0);
    let deadline = Instant::now() + Duration::from_secs(5);
    while active().await != "media" {
        assert!(Instant::now() < deadline, "never paged");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // A page keeps the deck's brightness (60), not the page's own (20).
    h.wait_for(
        || h.mock.features().iter().any(|f| f[..3] == [0x03, 0x08, 60]),
        "brightness kept",
    )
    .await;
    assert!(!h.mock.features().iter().any(|f| f[..3] == [0x03, 0x08, 20]));
    tokio::time::sleep(Duration::from_millis(300)).await; // cooldown
    press(4);
    let deadline = Instant::now() + Duration::from_secs(5);
    while active().await != "default" {
        assert!(Instant::now() < deadline, "never came back");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Back with nothing to go back to is harmless.
    let R::ActionResult { outcome } = h.ipc(Q::TestAction { key: 1 }).await else {
        panic!()
    };
    assert!(outcome.ok && outcome.summary.contains("75"), "{outcome:?}");
    let R::Profile { profile } = h.ipc(Q::GetProfile { name: None }).await else {
        panic!()
    };
    assert_eq!(profile.brightness, 75, "saved");
}

/// Last brightness report the mock deck got.
fn last_brightness(h: &Harness) -> Option<u8> {
    h.mock
        .features()
        .iter()
        .rev()
        .find(|f| f[..2] == [0x03, 0x08])
        .map(|f| f[2])
}

#[tokio::test]
async fn a_long_press_runs_its_own_action_and_a_tap_the_other() {
    let h = harness().await;
    let mut p = Profile::new(ProfileName::default());
    p.long_press_ms = 300;
    let mut t = labelled(0, "Dim");
    t.action = Some(Action::Brightness { step: 10 });
    t.long_press = Some(Action::Brightness { step: -30 });
    t.cooldown_ms = Some(0);
    p.set_tile(t);
    h.ok(Q::PutProfile { profile: p }).await;
    h.ok(Q::SetBrightness { percent: 50 }).await;
    h.wait_for(|| last_brightness(&h) == Some(50), "50%").await;

    // A tap: nothing until release, then the short action.
    h.mock.push_keys(&[0]);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(last_brightness(&h), Some(50), "decided on release");
    h.mock.push_keys(&[]);
    h.wait_for(|| last_brightness(&h) == Some(60), "tap").await;

    // A hold: the long action fires while held, and release adds nothing.
    h.mock.push_keys(&[0]);
    h.wait_for(|| last_brightness(&h) == Some(30), "hold").await;
    h.mock.push_keys(&[]);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(last_brightness(&h), Some(30), "release after a long press");
}

#[tokio::test]
async fn a_toggle_key_flips_its_look_and_action() {
    let h = harness().await;
    let corner = || async {
        let R::Previews { keys, .. } = h.ipc(Q::Previews).await else {
            panic!()
        };
        let png = base64::engine::general_purpose::STANDARD
            .decode(keys[2].as_ref().unwrap())
            .unwrap();
        image::load_from_memory(&png)
            .unwrap()
            .into_rgb8()
            .get_pixel(3, 3)
            .0
    };
    let mut p = Profile::new(ProfileName::default());
    let mut t = Tile::visual(2);
    if let Content::Visual { bg, .. } = &mut t.content {
        *bg = Color([0, 0, 200]);
    }
    t.action = Some(Action::Brightness { step: -20 });
    t.cooldown_ms = Some(0);
    t.toggle = Some(Box::new(sd_proto::Toggle {
        bg: Some(Color([200, 0, 0])),
        action: Some(Action::Brightness { step: 20 }),
        ..Default::default()
    }));
    p.set_tile(t);
    h.ok(Q::PutProfile { profile: p }).await;
    h.ok(Q::SetBrightness { percent: 70 }).await;
    let press = || {
        h.mock.push_keys(&[2]);
        h.mock.push_keys(&[]);
    };
    let until = |want: [u8; 3]| async move {
        let deadline = Instant::now() + Duration::from_secs(5);
        while corner().await != want {
            assert!(Instant::now() < deadline, "never showed {want:?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    until([0, 0, 200]).await;
    press();
    h.wait_for(|| last_brightness(&h) == Some(50), "first action")
        .await;
    until([200, 0, 0]).await;
    press();
    h.wait_for(|| last_brightness(&h) == Some(70), "second action")
        .await;
    until([0, 0, 200]).await;
    press();
    until([200, 0, 0]).await;

    // Moving the key (here, swapping it with key 7's) keeps it toggled.
    let R::Profile { mut profile } = h.ipc(Q::GetProfile { name: None }).await else {
        panic!()
    };
    profile.set_tile(labelled(7, "seven"));
    h.ok(Q::PutProfile { profile }).await;
    h.ok(Q::MoveKey {
        profile: ProfileName::default(),
        from: 2,
        to: 7,
    })
    .await;
    let R::Profile { profile } = h.ipc(Q::GetProfile { name: None }).await else {
        panic!()
    };
    assert!(profile.tile(7).unwrap().toggle.is_some());
    assert!(profile.tile(2).unwrap().label.is_some());
    let core = h.running.as_ref().unwrap().daemon.clone();
    let toggled: Vec<u8> = core.core().toggled.iter().map(|(_, _, k)| *k).collect();
    assert_eq!(toggled, vec![7]);
    assert!(matches!(
        h.ipc(Q::MoveKey {
            profile: ProfileName::default(),
            from: 2,
            to: 15,
        })
        .await,
        R::Error { .. }
    ));
}

#[tokio::test]
async fn an_idle_deck_dims_and_the_waking_press_does_nothing_else() {
    let settings = DaemonSettings {
        idle: sd_proto::ipc::IdleSettings {
            dim_after_secs: Some(5),
            dim_to: 10,
            sleep_after_secs: 0,
        },
        ..Default::default()
    };
    let h = harness_with(IpcMode::platform_default(), Some(settings)).await;
    let mut p = Profile::new(ProfileName::default());
    let mut t = labelled(0, "+");
    t.action = Some(Action::Brightness { step: 10 });
    t.cooldown_ms = Some(0);
    p.set_tile(t);
    h.ok(Q::PutProfile { profile: p }).await;
    h.ok(Q::SetBrightness { percent: 60 }).await;
    h.wait_for(|| last_brightness(&h) == Some(60), "60%").await;
    // A live push isn't activity.
    h.ok(Q::SimulatePush {
        id: TileId::new("x").unwrap(),
        state: TileState::default(),
    })
    .await;
    h.wait_for(|| last_brightness(&h) == Some(10), "dimmed")
        .await;
    // The waking press restores the brightness and runs nothing.
    h.mock.push_keys(&[0]);
    h.mock.push_keys(&[]);
    h.wait_for(|| last_brightness(&h) == Some(60), "woken")
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        last_brightness(&h),
        Some(60),
        "the waking press ran its action"
    );
    h.mock.push_keys(&[0]);
    h.mock.push_keys(&[]);
    h.wait_for(|| last_brightness(&h) == Some(70), "next press runs")
        .await;
    // Bad settings are refused.
    let R::Settings { mut settings } = h.ipc(Q::GetSettings).await else {
        panic!()
    };
    settings.idle.dim_after_secs = Some(1);
    assert!(matches!(
        h.ipc(Q::PutSettings { settings }).await,
        R::Error { .. }
    ));
}

#[tokio::test]
async fn an_idle_deck_sleeps_dark_and_still_and_one_press_wakes_it() {
    let settings = DaemonSettings {
        idle: sd_proto::ipc::IdleSettings {
            dim_after_secs: None,
            dim_to: 10,
            sleep_after_secs: 5,
        },
        ..Default::default()
    };
    let h = harness_with(IpcMode::platform_default(), Some(settings)).await;
    // An animated key, and a key whose action would show if the waking press ran it.
    let frames = (0..20).map(|k| {
        (
            image::RgbaImage::from_pixel(8, 8, image::Rgba([k * 10, 0, 0, 255])),
            Duration::from_millis(40),
        )
    });
    let gif = sd_render::gif::encode_gif(frames).unwrap();
    let R::Asset { id } = h
        .ipc(Q::PutAsset {
            data_b64: b64(&gif),
        })
        .await
    else {
        panic!()
    };
    let mut p = Profile::new(ProfileName::default());
    p.set_tile(Tile {
        key: 7,
        content: Content::Visual {
            image: Some(id),
            fit: sd_proto::Fit::Cover,
            bg: Color::BLACK,
            crop: None,
            tint: None,
        },
        label: None,
        action: None,
        press_feedback: None,
        cooldown_ms: None,
        long_press: None,
        toggle: None,
    });
    let mut t = labelled(0, "+");
    t.action = Some(Action::Brightness { step: 10 });
    t.cooldown_ms = Some(0);
    p.set_tile(t);
    h.ok(Q::PutProfile { profile: p }).await;
    h.ok(Q::SetBrightness { percent: 60 }).await;
    h.wait_for(|| last_brightness(&h) == Some(60), "60%").await;
    let frames_on_7 = || h.mock.image_writes_per_key().get(&7).copied().unwrap_or(0);
    h.wait_for(|| frames_on_7() >= 5, "animating").await;
    // Asleep: the screen is off and the animation stops.
    h.wait_for(|| last_brightness(&h) == Some(0), "asleep")
        .await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let still = frames_on_7();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(frames_on_7(), still, "animation paused while asleep");
    // The waking press brings the brightness and the animation back, and
    // runs nothing.
    h.mock.push_keys(&[0]);
    h.mock.push_keys(&[]);
    h.wait_for(|| last_brightness(&h) == Some(60), "woken")
        .await;
    h.wait_for(|| frames_on_7() > still + 3, "animating again")
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        last_brightness(&h),
        Some(60),
        "the waking press ran its action"
    );
    // Sleep can't come sooner than dimming.
    let R::Settings { mut settings } = h.ipc(Q::GetSettings).await else {
        panic!()
    };
    settings.idle.dim_after_secs = Some(600);
    settings.idle.sleep_after_secs = 300;
    let R::Error { message } = h.ipc(Q::PutSettings { settings }).await else {
        panic!("sleep before dim was accepted")
    };
    assert!(message.contains("sooner than dim"), "{message}");
}

#[tokio::test]
async fn a_sequence_runs_its_steps_in_order_and_stops_at_a_failure() {
    let h = harness().await;
    let mut p = Profile::new(ProfileName::default());
    let mut t = labelled(0, "Go");
    t.action = Some(Action::Sequence {
        steps: vec![
            Action::Brightness { step: 10 },
            Action::Wait { ms: 200 },
            Action::Brightness { step: 10 },
        ],
    });
    p.set_tile(t);
    let mut t = labelled(1, "Fails");
    t.action = Some(Action::Sequence {
        steps: vec![
            Action::Command {
                argv: vec!["rustdeck-no-such-program".into()],
                shell: false,
                cwd: None,
                env: Default::default(),
                timeout_secs: 5,
            },
            Action::Brightness { step: 30 },
        ],
    });
    p.set_tile(t);
    h.ok(Q::PutProfile { profile: p }).await;
    h.ok(Q::SetBrightness { percent: 50 }).await;
    h.wait_for(|| last_brightness(&h) == Some(50), "50%").await;

    let started = Instant::now();
    h.mock.push_keys(&[0]);
    h.mock.push_keys(&[]);
    h.wait_for(|| last_brightness(&h) == Some(60), "first step")
        .await;
    h.wait_for(|| last_brightness(&h) == Some(70), "third step")
        .await;
    assert!(started.elapsed() >= Duration::from_millis(200), "waited");

    let R::ActionResult { outcome } = h.ipc(Q::TestAction { key: 1 }).await else {
        panic!()
    };
    assert!(
        !outcome.ok && outcome.summary.contains("stopped"),
        "{outcome:?}"
    );
    assert!(outcome.output.starts_with("1. "), "{}", outcome.output);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        last_brightness(&h),
        Some(70),
        "the step after the failure didn't run"
    );
}

#[tokio::test]
async fn invalid_profile_is_rejected_and_not_written() {
    let h = harness().await;
    let mut p = Profile::new(ProfileName::new("bad").unwrap());
    p.set_tile(Tile::visual(15));
    assert!(matches!(
        h.ipc(Q::PutProfile { profile: p }).await,
        R::Error { .. }
    ));
    assert!(!h.paths.profiles_dir().join("bad.toml").exists());
}

#[tokio::test]
async fn lan_push_requires_token_and_scope() {
    let h = harness().await;
    let mut p = Profile::new(ProfileName::default());
    p.set_tile(live(4, "nas.disk"));
    p.set_tile(live(5, "backup.status"));
    h.ok(Q::PutProfile { profile: p }).await;
    let tok = h.token("nas", &["nas.*"]).await;
    let c = reqwest::Client::new();
    let url = format!("{}/tiles/nas.disk/state", h.lan());
    let body = r##"{"title":"NAS","progress":0.5,"bg":"#002200"}"##;

    // No/invalid token: 401. Out of scope: 403.
    let r = c.post(&url).body(body).send().await.unwrap();
    assert_eq!(r.status(), 401);
    let r = c
        .post(&url)
        .bearer_auth("sd1_nope")
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    let r = c
        .post(format!("{}/tiles/backup.status/state", h.lan()))
        .bearer_auth(&tok)
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);

    // Good push: stored and rendered on key 4 only.
    h.mock.clear();
    let r = c
        .post(&url)
        .bearer_auth(&tok)
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    h.wait_for(
        || h.mock.image_writes_per_key().contains_key(&4),
        "live repaint",
    )
    .await;
    assert!(h
        .running
        .as_ref()
        .unwrap()
        .daemon
        .core()
        .live
        .contains_key(&TileId::new("nas.disk").unwrap()));

    // The X-StreamDeck-Token header works too; bad state is 422.
    let r = c
        .post(&url)
        .header("x-streamdeck-token", &tok)
        .body(r#"{"progress":7}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 422);
    let r = c
        .post(&url)
        .header("x-streamdeck-token", &tok)
        .body(r#"{"action":"x"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 422, "unknown fields are refused");

    // Listing shows only in-scope tiles; status needs no token.
    let r: serde_json::Value = c
        .get(format!("{}/tiles", h.lan()))
        .bearer_auth(&tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r, serde_json::json!([{"id": "nas.disk", "key": 4}]));
    let r = c.get(format!("{}/status", h.lan())).send().await.unwrap();
    assert_eq!(r.status(), 200);

    // Revoked tokens stop working.
    h.ok(Q::RevokeToken {
        label: "nas".into(),
    })
    .await;
    let r = c
        .post(&url)
        .bearer_auth(&tok)
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
}

#[tokio::test]
async fn lan_rate_limit_and_body_cap() {
    let h = harness().await;
    let tok = h.token("all", &["*"]).await;
    let c = reqwest::Client::new();
    let url = format!("{}/tiles/spam/state", h.lan());
    let mut codes = Vec::new();
    for _ in 0..12 {
        codes.push(
            c.post(&url)
                .bearer_auth(&tok)
                .body(r#"{"title":"x"}"#)
                .send()
                .await
                .unwrap()
                .status()
                .as_u16(),
        );
    }
    assert!(codes[..8].iter().all(|&s| s == 204), "{codes:?}");
    assert!(codes.contains(&429), "{codes:?}");

    // Declare a 3 MiB body but send only the headers: the body limit rejects on
    // Content-Length before reading anything. Actually streaming the body races
    // the server's close (Windows turns unread inbound data into an RST that
    // discards the 413 before the client can read it).
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let addr = h.running.as_ref().unwrap().daemon.core().lan_bound.unwrap();
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    let len = 3 * 1024 * 1024;
    let head = format!(
        "POST /api/v1/tiles/big/state HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {tok}\r\nContent-Type: application/json\r\nContent-Length: {len}\r\n\r\n"
    );
    s.write_all(head.as_bytes()).await.unwrap();
    let mut buf = vec![0u8; 256];
    let n = tokio::time::timeout(Duration::from_secs(10), s.read(&mut buf))
        .await
        .unwrap()
        .unwrap();
    let reply = String::from_utf8_lossy(&buf[..n]);
    assert!(reply.starts_with("HTTP/1.1 413"), "{reply}");
}

#[tokio::test(flavor = "multi_thread")]
async fn lan_https_with_a_self_signed_certificate() {
    let h = harness().await;
    let mut p = Profile::new(ProfileName::default());
    p.set_tile(live(4, "nas.disk"));
    h.ok(Q::PutProfile { profile: p }).await;
    let tok = h.token("nas", &["nas.*"]).await;
    let R::Settings { mut settings } = h.ipc(Q::GetSettings).await else {
        panic!()
    };
    settings.lan.tls = true;
    h.ok(Q::PutSettings { settings }).await;
    let status = || async {
        match h.ipc(Q::Status).await {
            R::Status { status } => status,
            r => panic!("{r:?}"),
        }
    };
    let mut st = status().await;
    for _ in 0..100 {
        if st.lan_tls {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        st = status().await;
    }
    assert!(st.lan_tls, "HTTPS never came up");
    let pin = st.lan_tls_pin.expect("a self-signed pin");
    assert!(pin.starts_with("sha256//") && pin.len() == 52, "{pin}");
    let crt = std::fs::read(h.paths.tls_dir().join("tls.crt")).unwrap();
    let addr = st.lan_listen.unwrap();
    let body = r#"{"title":"NAS"}"#;

    // HTTPS, trusting the certificate.
    let _ = sd_daemon::actions::http_client(); // installs the ring provider
    let c = reqwest::Client::builder()
        .add_root_certificate(reqwest::Certificate::from_pem(&crt).unwrap())
        .build()
        .unwrap();
    let r = c
        .post(format!("https://{addr}/api/v1/tiles/nas.disk/state"))
        .bearer_auth(&tok)
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    // Plain HTTP still works from this machine (the CLI has no TLS).
    let r = reqwest::Client::new()
        .post(format!("http://{addr}/api/v1/tiles/nas.disk/state"))
        .bearer_auth(&tok)
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    // sysmon.sh over HTTPS: curl checks the key by the pin we report.
    #[cfg(unix)]
    {
        let tok = h.token("sysmon", &["sys.tls.*"]).await;
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../integrations/sysmon/sysmon.sh");
        let run = |pin: &str| {
            tokio::process::Command::new("sh")
                .arg(&script)
                .env("RUSTDECK_URL", format!("https://{addr}"))
                .env("RUSTDECK_TOKEN", &tok)
                .env("RUSTDECK_PIN", pin)
                .env("SYSMON_PREFIX", "sys.tls")
                .output()
        };
        let out = run(&pin).await.unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let wrong = format!("sha256//{}", "A".repeat(43) + "=");
        assert!(!run(&wrong).await.unwrap().status.success(), "a wrong pin");
    }
    // The certificate is kept: the same pin after the listener restarts.
    let R::Settings { mut settings } = h.ipc(Q::GetSettings).await else {
        panic!()
    };
    settings.lan.allow = vec!["192.0.2.1".into()];
    h.ok(Q::PutSettings { settings }).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(status().await.lan_tls_pin.as_deref(), Some(pin.as_str()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(h.paths.tls_dir().join("tls.key")).unwrap();
        assert_eq!(m.permissions().mode() & 0o077, 0, "the key is private");
    }
}

/// The security invariant: nothing on the LAN listener can trigger an action
/// or touch config, with or without a valid token.
#[tokio::test]
async fn lan_has_no_action_or_config_routes() {
    let h = harness().await;
    let tok = h.token("all", &["*"]).await;
    let c = reqwest::Client::new();
    let attempts = [
        ("POST", "/tiles/x/press"),
        ("POST", "/tiles/x/action"),
        ("POST", "/keys/0/press"),
        ("POST", "/actions/run"),
        ("POST", "/ipc"),
        ("PUT", "/profiles/default"),
        ("POST", "/profiles"),
        ("POST", "/tokens"),
        ("POST", "/brightness"),
        ("PUT", "/settings"),
        ("PUT", "/tiles/x/state"),
        ("DELETE", "/tiles/x/state"),
        ("POST", "/status"),
    ];
    for (m, path) in attempts {
        let req = c
            .request(m.parse().unwrap(), format!("{}{path}", h.lan()))
            .bearer_auth(&tok)
            .body(r#"{"op":"test_action","key":0}"#);
        let code = req.send().await.unwrap().status().as_u16();
        assert!(code == 404 || code == 405, "{m} {path} -> {code}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn lan_allow_list_is_checked_before_the_token() {
    use axum::body::Body;
    use axum::extract::connect_info::MockConnectInfo;
    use sd_proto::ipc::AllowNet;
    use tower::ServiceExt;
    let h = harness().await;
    let d = h.running.as_ref().unwrap().daemon.clone();
    let allow = vec![AllowNet::parse("192.0.2.0/28").unwrap()];
    let call = |from: &str, path: &str| {
        let app = sd_daemon::lan::router(d.clone(), allow.clone()).layer(MockConnectInfo(
            from.parse::<std::net::SocketAddr>().unwrap(),
        ));
        let req = axum::http::Request::post(path)
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap();
        async move { app.oneshot(req).await.unwrap().status().as_u16() }
    };
    let push = "/api/v1/tiles/x/state";
    assert_eq!(
        call("192.0.2.5:4000", push).await,
        401,
        "allowed: on to the token check"
    );
    assert_eq!(
        call("192.0.2.99:4000", push).await,
        403,
        "outside the range"
    );
    assert_eq!(
        call("127.0.0.1:4000", push).await,
        401,
        "loopback always passes"
    );

    // Saved through IPC: bad entries are refused, good ones kept.
    let mut s = match h.ipc(Q::GetSettings).await {
        R::Settings { settings } => settings,
        r => panic!("{r:?}"),
    };
    s.lan.allow = vec!["192.0.2.300".into()];
    assert!(matches!(
        h.ipc(Q::PutSettings {
            settings: s.clone()
        })
        .await,
        R::Error { .. }
    ));
    s.lan.allow = vec![" 192.0.2.45 ".into()];
    assert!(matches!(h.ipc(Q::PutSettings { settings: s }).await, R::Ok));
    let saved = sd_config::settings::load(&h.paths.settings_file()).unwrap();
    assert_eq!(saved.lan.allow, vec!["192.0.2.45".to_string()]);
}

#[tokio::test]
async fn lan_rebinds_on_settings_change_and_can_be_disabled() {
    let h = harness().await;
    let R::Settings { settings: mut s } = h.ipc(Q::GetSettings).await else {
        panic!()
    };
    s.lan.enabled = false;
    h.ok(Q::PutSettings {
        settings: s.clone(),
    })
    .await;
    h.wait_for(
        || {
            h.running
                .as_ref()
                .unwrap()
                .daemon
                .core()
                .lan_bound
                .is_none()
        },
        "lan off",
    )
    .await;
    s.lan.enabled = true;
    h.ok(Q::PutSettings {
        settings: s.clone(),
    })
    .await;
    h.wait_for(
        || {
            h.running
                .as_ref()
                .unwrap()
                .daemon
                .core()
                .lan_bound
                .is_some()
        },
        "lan on",
    )
    .await;
    s.lan.listen = "not an address".into();
    assert!(matches!(
        h.ipc(Q::PutSettings { settings: s }).await,
        R::Error { .. }
    ));
}

#[tokio::test]
async fn simulate_push_and_previews() {
    let h = harness().await;
    let mut p = Profile::new(ProfileName::default());
    p.set_tile(live(0, "sim"));
    h.ok(Q::PutProfile { profile: p }).await;
    let state = sd_proto::TileState {
        bg: Some(Color([200, 0, 0])),
        ..Default::default()
    };
    h.ok(Q::SimulatePush {
        id: TileId::new("sim").unwrap(),
        state,
    })
    .await;
    let mut red = false;
    for _ in 0..100 {
        let R::Previews { keys, .. } = h.ipc(Q::Previews).await else {
            panic!()
        };
        assert_eq!(keys.len(), 15);
        let png = base64::engine::general_purpose::STANDARD
            .decode(keys[0].as_ref().unwrap())
            .unwrap();
        let img = image::load_from_memory(&png).unwrap().into_rgb8();
        if img.get_pixel(36, 36).0 == [200, 0, 0] {
            red = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(red, "preview shows the simulated state");
}

#[tokio::test]
async fn assets_and_gif_limits() {
    let h = harness().await;
    // A still PNG is stored.
    let mut png = Vec::new();
    image::RgbImage::from_pixel(10, 10, image::Rgb([1, 2, 3]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let R::Asset { id } = h
        .ipc(Q::PutAsset {
            data_b64: b64(&png),
        })
        .await
    else {
        panic!()
    };
    let R::AssetData { data_b64 } = h.ipc(Q::GetAsset { id }).await else {
        panic!()
    };
    assert_eq!(data_b64, b64(&png));
    // Garbage is refused.
    assert!(matches!(
        h.ipc(Q::PutAsset {
            data_b64: b64(b"\x89PNG\r\n\x1a\nnope")
        })
        .await,
        R::Error { .. }
    ));

    // A 320-frame GIF is over the limit: the daemon suggests a loop instead.
    let frames = (0..320).map(|k| {
        let v = ((k % 32) * 8) as u8;
        (
            image::RgbaImage::from_pixel(8, 8, image::Rgba([v, 0, 0, 255])),
            Duration::from_millis(40),
        )
    });
    let gif = sd_render::gif::encode_gif(frames).unwrap();
    let R::GifOverLimit { limit } = h
        .ipc(Q::PutAsset {
            data_b64: b64(&gif),
        })
        .await
    else {
        panic!()
    };
    assert_eq!((limit.frames, limit.max_frames), (320, 300));
    assert!(limit.suggested_end - limit.suggested_start <= 300);
    let R::Asset { id } = h
        .ipc(Q::PutAssetTrimmed {
            data_b64: b64(&gif),
            start: limit.suggested_start,
            end: limit.suggested_end,
        })
        .await
    else {
        panic!()
    };
    assert!(id.is_gif());

    // An animated tile keeps repainting its key (the device thread plays it).
    let mut p = Profile::new(ProfileName::default());
    p.set_tile(Tile {
        key: 7,
        content: Content::Visual {
            image: Some(id),
            fit: sd_proto::Fit::Cover,
            bg: Color::BLACK,
            crop: None,
            tint: None,
        },
        label: None,
        action: None,
        press_feedback: None,
        cooldown_ms: None,
        long_press: None,
        toggle: None,
    });
    h.ok(Q::PutProfile { profile: p }).await;
    h.wait_for(
        || h.mock.image_writes_per_key().get(&7).copied().unwrap_or(0) >= 5,
        "animation frames",
    )
    .await;

    // The GUI sees it's animated and can fetch every frame for its preview.
    let R::Previews { frame_counts, .. } = h.ipc(Q::Previews).await else {
        panic!()
    };
    let n = frame_counts[7];
    assert!(n > 1, "{frame_counts:?}");
    assert_eq!(frame_counts[0], 1);
    let R::KeyFrames { key, frames } = h.ipc(Q::KeyFrames { key: 7 }).await else {
        panic!()
    };
    assert_eq!((key, frames.len()), (7, n as usize));
    assert!(frames.iter().all(|f| f.delay_ms > 0));
    let png = base64::engine::general_purpose::STANDARD
        .decode(&frames[0].png_b64)
        .unwrap();
    assert_eq!(image::load_from_memory(&png).unwrap().width(), 72);
    assert!(matches!(
        h.ipc(Q::KeyFrames { key: 99 }).await,
        R::Error { .. }
    ));
}

#[tokio::test]
async fn tcp_ipc_requires_the_key() {
    let h = harness_with(IpcMode::Tcp, None).await;
    // Works with the key from the endpoint file.
    assert!(matches!(h.ipc(Q::Status).await, R::Status { .. }));
    // A client without the key gets nothing.
    let ep = sd_config::ipc::read_tcp_endpoint(&sd_config::ipc::endpoint_file(&h.paths)).unwrap();
    let bad = sd_config::ipc::Endpoint::Tcp {
        addr: ([127, 0, 0, 1], ep.port).into(),
        key: "0".repeat(64),
    };
    let r = tokio::task::spawn_blocking(move || {
        IpcClient::connect_to(&bad).unwrap().request(&Q::Status)
    })
    .await
    .unwrap();
    assert!(r.is_err(), "{r:?}");
}

#[tokio::test]
async fn a_backup_with_command_sources_needs_consent_to_restore() {
    let h = harness().await;
    let R::Settings { mut settings } = h.ipc(Q::GetSettings).await else {
        panic!()
    };
    let src: sd_proto::Source = serde_json::from_value(serde_json::json!({
        "tile": "cmd.check",
        "type": "command",
        "argv": ["echo", "C:\\Program Files\\x"],
        "every_secs": 3600,
    }))
    .unwrap();
    settings.sources.push(src);
    h.ok(Q::PutSettings { settings }).await;
    let file = h._dir.path().join("cmd.zip");
    let R::BackupInfo { info } = h
        .ipc(Q::Backup {
            path: file.clone(),
            include_tokens: false,
        })
        .await
    else {
        panic!()
    };
    assert_eq!(info.commands, [r#"cmd.check: echo "C:\Program Files\x""#]);
    let R::Error { message } = h
        .ipc(Q::Restore {
            path: file.clone(),
            allow_commands: false,
        })
        .await
    else {
        panic!("restored without consent")
    };
    assert!(message.contains("runs commands"), "{message}");
    assert!(
        !h._dir.path().join("data/backups").exists()
            || std::fs::read_dir(h._dir.path().join("data/backups"))
                .unwrap()
                .next()
                .is_none(),
        "refused before the safety backup"
    );
    assert!(matches!(
        h.ipc(Q::Restore {
            path: file,
            allow_commands: true,
        })
        .await,
        R::Restored { .. }
    ));
}

#[tokio::test]
async fn backup_and_restore_round_trip() {
    let h = harness().await;
    let tok = h.token("nas", &["nas.*"]).await;
    let mut p = Profile::new(ProfileName::default());
    p.set_tile(labelled(2, "Before"));
    h.ok(Q::PutProfile { profile: p }).await;
    let file = h._dir.path().join("b.zip");
    let R::BackupInfo { info } = h
        .ipc(Q::Backup {
            path: file.clone(),
            include_tokens: true,
        })
        .await
    else {
        panic!()
    };
    assert!(info.tokens && file.is_file());
    assert_eq!(info.profiles.len(), 1);

    // Change everything, then restore.
    let mut p = Profile::new(ProfileName::default());
    p.set_tile(labelled(2, "After"));
    h.ok(Q::PutProfile { profile: p }).await;
    h.ok(Q::RevokeToken {
        label: "nas".into(),
    })
    .await;
    let R::BackupInfo { info: seen } = h.ipc(Q::InspectBackup { path: file.clone() }).await else {
        panic!()
    };
    assert_eq!(seen.profiles, info.profiles);
    let R::Restored { safety_backup, .. } = h
        .ipc(Q::Restore {
            path: file.clone(),
            allow_commands: false,
        })
        .await
    else {
        panic!()
    };
    assert!(safety_backup.is_file(), "{}", safety_backup.display());

    let R::Profile { profile } = h.ipc(Q::GetProfile { name: None }).await else {
        panic!()
    };
    assert_eq!(
        profile.tile(2).unwrap().label.as_ref().unwrap().text,
        "Before"
    );
    // The token works again over the LAN API.
    let addr = h.running.as_ref().unwrap().daemon.core().lan_bound.unwrap();
    let r = reqwest::Client::new()
        .post(format!("http://{addr}/api/v1/tiles/nas.disk/state"))
        .bearer_auth(&tok)
        .json(&serde_json::json!({"title": "x"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);

    // A broken file is refused and changes nothing.
    let junk = h._dir.path().join("junk.zip");
    std::fs::write(&junk, b"not a zip").unwrap();
    assert!(matches!(
        h.ipc(Q::Restore {
            path: junk,
            allow_commands: false
        })
        .await,
        R::Error { .. }
    ));
}

#[tokio::test]
async fn a_profile_exports_with_its_images_and_imports_beside_the_others() {
    let h = harness().await;
    let mut png = Vec::new();
    image::RgbImage::from_pixel(4, 4, image::Rgb([10, 200, 30]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let R::Asset { id } = h
        .ipc(Q::PutAsset {
            data_b64: b64(&png),
        })
        .await
    else {
        panic!()
    };
    let mut media = Profile::new(ProfileName::new("media").unwrap());
    let mut t = labelled(1, "Play");
    t.content = Content::Visual {
        image: Some(id.clone()),
        fit: sd_proto::Fit::Cover,
        bg: Color::BLACK,
        crop: None,
        tint: None,
    };
    media.set_tile(t);
    h.ok(Q::PutProfile { profile: media }).await;
    let file = h._dir.path().join("media.zip");
    let R::BackupInfo { info } = h
        .ipc(Q::ExportProfile {
            name: ProfileName::new("media").unwrap(),
            path: file.clone(),
        })
        .await
    else {
        panic!()
    };
    assert_eq!((info.profiles.len(), info.assets), (1, 1));
    assert_eq!(info.lan_listen, None, "no settings in an export");

    // "media" exists, so the import gets a new name, with the same image.
    let R::Imported { name } = h
        .ipc(Q::ImportProfile {
            path: file.clone(),
            name: None,
            replace: false,
        })
        .await
    else {
        panic!()
    };
    assert_eq!(name.as_str(), "media-2");
    let R::Profile { profile } = h.ipc(Q::GetProfile { name: Some(name) }).await else {
        panic!()
    };
    assert!(matches!(&profile.tile(1).unwrap().content,
        Content::Visual { image: Some(i), .. } if *i == id));
    // A chosen name that's taken is refused unless replacing.
    let taken = Q::ImportProfile {
        path: file.clone(),
        name: Some(ProfileName::new("media").unwrap()),
        replace: false,
    };
    assert!(matches!(h.ipc(taken).await, R::Error { .. }));
    assert!(matches!(
        h.ipc(Q::ImportProfile {
            path: file.clone(),
            name: Some(ProfileName::new("media").unwrap()),
            replace: true,
        })
        .await,
        R::Imported { .. }
    ));
    // An export isn't a backup: restoring it would wipe the other profiles.
    let R::Error { message } = h
        .ipc(Q::Restore {
            path: file,
            allow_commands: false,
        })
        .await
    else {
        panic!()
    };
    assert!(message.contains("import it as a profile"), "{message}");
    let R::Profiles { names, .. } = h.ipc(Q::ListProfiles).await else {
        panic!()
    };
    assert_eq!(names.len(), 3, "{names:?}");
}

#[tokio::test]
async fn live_tile_rules_follow_the_pushed_value() {
    let h = harness().await;
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><rect x="2" y="2" width="4" height="4" fill="#000"/></svg>"##;
    let R::Asset { id: icon } = h.ipc(Q::PutAsset { data_b64: b64(svg) }).await else {
        panic!("SVG upload refused")
    };
    assert!(icon.as_str().ends_with(".svg"));
    let rule = |v: &str, bg: Color| sd_proto::Rule {
        equals: Some(sd_proto::StateValue::Text(v.into())),
        bg: Some(bg),
        ..sd_proto::Rule::default()
    };
    let mut p = Profile::new(ProfileName::default());
    p.set_tile(Tile {
        content: Content::Live {
            look: None,
            id: TileId::new("svc").unwrap(),
            icon: None,
            bg: None,
            stale_after_secs: None,
            rules: vec![
                rule("ok", Color([0, 160, 0])),
                sd_proto::Rule {
                    min: Some(0.0),
                    max: Some(10.0),
                    icon: Some(icon.clone()),
                    tint: Some(Color([255, 0, 0])),
                    ..sd_proto::Rule::default()
                },
                sd_proto::Rule {
                    bg: Some(Color([90, 90, 90])),
                    ..sd_proto::Rule::default()
                },
            ],
            tint: None,
        },
        ..live(4, "svc")
    });
    h.ok(Q::PutProfile { profile: p.clone() }).await;
    // A backup now has to carry the rule's icon.
    let zip = h._dir.path().join("rules.zip");
    let R::BackupInfo { info } = h
        .ipc(Q::Backup {
            path: zip,
            include_tokens: false,
        })
        .await
    else {
        panic!()
    };
    assert_eq!(info.assets, 1);

    let preview_after = |v: sd_proto::StateValue| {
        let h = &h;
        async move {
            let before = h.preview(4).await;
            h.ok(Q::SimulatePush {
                id: TileId::new("svc").unwrap(),
                state: TileState {
                    value: Some(v),
                    ..TileState::default()
                },
            })
            .await;
            let mut now = h.preview(4).await;
            let deadline = Instant::now() + Duration::from_secs(5);
            while now == before && Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(20)).await;
                now = h.preview(4).await;
            }
            now
        }
    };
    let ok = preview_after(sd_proto::StateValue::Text("ok".into())).await;
    let low = preview_after(sd_proto::StateValue::Number(3.0)).await;
    let other = preview_after(sd_proto::StateValue::Text("??".into())).await;
    assert!(ok != low && low != other && ok != other);
    let px = |png_b64: &str, x: u32, y: u32| {
        let png = base64::engine::general_purpose::STANDARD
            .decode(png_b64)
            .unwrap();
        image::load_from_memory(&png)
            .unwrap()
            .to_rgb8()
            .get_pixel(x, y)
            .0
    };
    assert_eq!(px(&ok, 2, 36), [0, 160, 0], "ok: green background");
    assert_eq!(
        px(&low, 36, 36),
        [255, 0, 0],
        "3: tinted icon in the middle"
    );
    assert_eq!(px(&other, 2, 36), [90, 90, 90], "anything else: catch-all");
}

#[tokio::test]
async fn other_models_get_their_own_layout() {
    use sd_hw::Kind;
    for kind in [Kind::Xl, Kind::Mini] {
        let h = harness_full(IpcMode::platform_default(), None, kind).await;
        let last = kind.key_count() - 1;
        let R::Status { status } = h.ipc(Q::Status).await else {
            panic!()
        };
        assert_eq!((status.rows, status.cols), (kind.rows(), kind.cols()));
        assert_eq!(status.device.unwrap().key_count, kind.key_count());

        // A tile on the last key paints there, in the model's image format.
        let mut p = Profile::new(ProfileName::default());
        p.set_tile(labelled(last, "End"));
        h.mock.clear();
        h.ok(Q::PutProfile { profile: p.clone() }).await;
        h.wait_for(|| !h.mock.images_for_key(last).is_empty(), "last key")
            .await;
        let img = h.mock.images_for_key(last).pop().unwrap();
        match kind {
            Kind::Mini => assert_eq!(&img[..2], b"BM", "Mini takes BMP"),
            _ => assert_eq!(&img[..2], &[0xff, 0xd8], "XL takes JPEG"),
        }

        // Its press arrives in the model's input layout (press feedback repaints it).
        h.mock.clear();
        h.mock.push_keys(&[last]);
        h.wait_for(|| !h.mock.images_for_key(last).is_empty(), "pressed frame")
            .await;
        h.mock.push_keys(&[]);

        // A key beyond the model is refused.
        p.set_tile(labelled(kind.key_count(), "X"));
        assert!(matches!(
            h.ipc(Q::PutProfile { profile: p }).await,
            R::Error { .. }
        ));
    }
}

#[tokio::test]
async fn lan_listener_retries_until_the_port_frees() {
    let squatter = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = squatter.local_addr().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::under(dir.path());
    let mut s = DaemonSettings::default();
    s.lan.listen = addr.to_string();
    sd_config::settings::save(&paths.settings_file(), &s).unwrap();
    let running = start(Options {
        paths,
        mock: vec![MockTransport::default()],
        mock_dump: None,
        ipc: IpcMode::platform_default(),
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(running.daemon.core().lan_bound, None, "port is taken");
    drop(squatter);
    let deadline = Instant::now() + Duration::from_secs(10);
    while running.daemon.core().lan_bound != Some(addr) {
        assert!(Instant::now() < deadline, "LAN listener never came up");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    running.shutdown();
}

#[tokio::test]
async fn a_second_daemon_on_the_same_config_is_refused() {
    let h = harness().await;
    let err = start(Options {
        paths: h.paths.clone(),
        mock: vec![MockTransport::default()],
        mock_dump: None,
        ipc: IpcMode::platform_default(),
    })
    .await
    .err()
    .expect("second daemon must not start");
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
    // The first one still answers.
    assert!(matches!(h.ipc(Q::Status).await, R::Status { .. }));
}

/// Hosts like the tray app call `shutdown` from their own (non-tokio) thread.
#[test]
fn shutdown_works_outside_the_runtime() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::under(dir.path());
    let mut s = DaemonSettings::default();
    s.lan.listen = "127.0.0.1:0".into();
    sd_config::settings::save(&paths.settings_file(), &s).unwrap();
    let mock = MockTransport::default();
    let running = rt
        .block_on(start(Options {
            paths,
            mock: vec![mock.clone()],
            mock_dump: None,
            ipc: IpcMode::platform_default(),
        }))
        .unwrap();
    // Wait until the deck is open (its brightness is set) so it's there to reset.
    let deadline = Instant::now() + Duration::from_secs(10);
    while mock.features().is_empty() {
        assert!(Instant::now() < deadline, "deck never opened");
        std::thread::sleep(Duration::from_millis(20));
    }
    running.shutdown();
    // The device thread resets the deck (Gen 2 reset report `03 02`).
    let deadline = Instant::now() + Duration::from_secs(5);
    while !mock.features().iter().any(|f| f[..2] == [0x03, 0x02]) {
        assert!(Instant::now() < deadline, "deck was not reset");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[tokio::test]
async fn built_in_sources_feed_live_tiles_and_own_them() {
    use sd_proto::{Source, SourceKind, StateValue};
    // A local "service" to poll.
    let app = axum::Router::new().route(
        "/stats",
        axum::routing::get(|| async { r#"{"data": {"n": 7}}"# }),
    );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });

    let h = harness().await;
    let mut p = Profile::new(ProfileName::default());
    p.set_tile(live(0, "web.n"));
    p.set_tile(live(1, "sys.cpu"));
    h.ok(Q::PutProfile { profile: p }).await;
    let mut s = match h.ipc(Q::GetSettings).await {
        R::Settings { settings } => settings,
        other => panic!("{other:?}"),
    };
    let source = |tile: &str, kind| Source {
        tile: TileId::new(tile).unwrap(),
        kind,
        title: None,
        every_secs: None,
    };
    s.sources = vec![
        source(
            "web.n",
            SourceKind::Http {
                url: format!("http://127.0.0.1:{port}/stats"),
                value: Some("/data/n".into()),
                headers: Default::default(),
                line: None,
                max: None,
                fields: [("n".to_string(), "/data/n".to_string())].into(),
            },
        ),
        source("sys.cpu", SourceKind::Cpu),
    ];
    // A bad clock format is refused before anything is saved.
    let mut bad = s.clone();
    bad.sources.push(source(
        "clock",
        SourceKind::Clock {
            time: Some("%H:%".into()),
            date: None,
        },
    ));
    assert!(matches!(
        h.ipc(Q::PutSettings { settings: bad }).await,
        R::Error { .. }
    ));
    h.ok(Q::PutSettings { settings: s }).await;

    let daemon = h.running.as_ref().unwrap().daemon.clone();
    let value = |id: &str| {
        daemon
            .core()
            .live
            .get(&TileId::new(id).unwrap())
            .and_then(|st| st.value.clone())
    };
    h.wait_for(
        || value("web.n") == Some(StateValue::Number(7.0)) && value("sys.cpu").is_some(),
        "sources to push",
    )
    .await;
    let field = |id: &str, f: &str| {
        daemon
            .core()
            .live
            .get(&TileId::new(id).unwrap())
            .and_then(|st| st.fields.get(f).cloned())
    };
    assert_eq!(field("web.n", "n"), Some(StateValue::Number(7.0)));
    assert!(field("sys.cpu", "percent").is_some());

    // A LAN client can't overwrite a tile a source feeds.
    let tok = h.token("any", &["*"]).await;
    let r = reqwest::Client::new()
        .post(format!("{}/tiles/web.n/state", h.lan()))
        .bearer_auth(&tok)
        .body(r#"{"value": 99}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 409);
    assert_eq!(value("web.n"), Some(StateValue::Number(7.0)));
}

/// A look saved over IPC draws a live tile; editing it repaints the key,
/// and deleting it falls back to the classic layout.
#[tokio::test]
async fn a_library_look_draws_the_tile_and_edits_repaint_it() {
    use sd_proto::look::{Element, Look, TileLook};
    let h = harness().await;
    let bar = |c: &str| Look {
        bg: Some("#000000".into()),
        elements: vec![Element::Bar {
            value: "load".into(),
            min: 0.0,
            max: 100.0,
            y: 0.0,
            height: 100.0,
            color: Some(c.into()),
            track: Some("#0000ff".into()),
        }],
        ..Default::default()
    };
    h.ok(Q::PutLook {
        name: "solid".into(),
        look: bar("#ff0000"),
    })
    .await;
    let R::Looks { looks, builtin, .. } = h.ipc(Q::ListLooks).await else {
        panic!()
    };
    assert!(looks.contains_key("solid") && looks.contains_key("meter"));
    assert!(builtin.contains(&"meter".to_string()) && !builtin.contains(&"solid".to_string()));
    assert!(matches!(
        h.ipc(Q::PutLook {
            name: "Bad Name".into(),
            look: bar("#ff0000"),
        })
        .await,
        R::Error { .. }
    ));

    let mut p = Profile::new(ProfileName::default());
    let mut t = live(3, "cpu");
    if let Content::Live { look, .. } = &mut t.content {
        *look = Some(TileLook {
            name: Some("solid".into()),
            ..Default::default()
        });
    }
    p.set_tile(t);
    h.ok(Q::PutProfile { profile: p }).await;
    let mut st = TileState::default();
    st.fields
        .insert("load".into(), sd_proto::StateValue::Number(100.0));
    h.ok(Q::SimulatePush {
        id: TileId::new("cpu").unwrap(),
        state: st.clone(),
    })
    .await;
    let R::LiveState { state, history } = h
        .ipc(Q::GetLiveState {
            id: TileId::new("cpu").unwrap(),
        })
        .await
    else {
        panic!()
    };
    assert_eq!(state.unwrap().fields, st.fields);
    // Each push adds its numbers to the tile's history (for graphs).
    assert_eq!(history["load"], vec![100.0]);
    let mut st2 = st.clone();
    st2.fields
        .insert("load".into(), sd_proto::StateValue::Number(40.0));
    h.ok(Q::SimulatePush {
        id: TileId::new("cpu").unwrap(),
        state: st2,
    })
    .await;
    let R::LiveState { history, .. } = h
        .ipc(Q::GetLiveState {
            id: TileId::new("cpu").unwrap(),
        })
        .await
    else {
        panic!()
    };
    assert_eq!(history["load"], vec![100.0, 40.0]);
    h.ok(Q::SimulatePush {
        id: TileId::new("cpu").unwrap(),
        state: st.clone(),
    })
    .await;

    let px = |png_b64: String| {
        let png = base64::engine::general_purpose::STANDARD
            .decode(png_b64)
            .unwrap();
        image::load_from_memory(&png)
            .unwrap()
            .to_rgb8()
            .get_pixel(36, 36)
            .0
    };
    let wait_px = |want: [u8; 3]| {
        let h = &h;
        async move {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let got = px(h.preview(3).await);
                if got == want {
                    return;
                }
                assert!(Instant::now() < deadline, "key 3 is {got:?}, want {want:?}");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    };
    wait_px([255, 0, 0]).await;
    h.ok(Q::PutLook {
        name: "solid".into(),
        look: bar("#00ff00"),
    })
    .await;
    wait_px([0, 255, 0]).await;
    h.ok(Q::DeleteLook {
        name: "solid".into(),
    })
    .await;
    // Classic layout with no title or value: the middle is background.
    wait_px([0, 0, 0]).await;
}

/// integrations/sysmon/sysmon.sh pushes over the real LAN API, with the same
/// field names (and lines) the built-in CPU, memory and disk sources send.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn the_sysmon_script_pushes_what_the_builtin_sources_do() {
    use sd_daemon::sources::{system_state, Reading};
    let h = harness().await;
    let token = h.token("sysmon", &["sys.test.*"]).await;
    let tok_file = h._dir.path().join("sysmon.token");
    std::fs::write(&tok_file, format!("{token}\n")).unwrap();
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../integrations/sysmon/sysmon.sh");
    let url = h.lan().trim_end_matches("/api/v1").to_string();
    let out = tokio::process::Command::new("sh")
        .arg(&script)
        .env("RUSTDECK_URL", &url)
        .env("RUSTDECK_TOKEN_FILE", &tok_file)
        .env("SYSMON_PREFIX", "sys.test")
        .env("SYSMON_DISKS", "/ /tmp")
        .output()
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "sysmon.sh failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let core = h.running.as_ref().unwrap().daemon.clone();
    let got = |id: &str| {
        core.core()
            .live
            .get(&TileId::new(id).unwrap())
            .cloned()
            .unwrap_or_else(|| panic!("{id} wasn't pushed"))
    };
    let builtin = |kind: sd_proto::SourceKind, r: Reading| {
        system_state(
            &sd_proto::Source {
                tile: TileId::new("x").unwrap(),
                kind,
                title: None,
                every_secs: None,
            },
            r,
        )
    };
    let names = |s: &TileState| s.fields.keys().cloned().collect::<Vec<_>>();
    for (id, want) in [
        (
            "sys.test.cpu",
            builtin(sd_proto::SourceKind::Cpu, Reading::Cpu { percent: 50.0 }),
        ),
        (
            "sys.test.mem",
            builtin(
                sd_proto::SourceKind::Memory,
                Reading::Memory {
                    used: 1 << 30,
                    total: 1 << 32,
                },
            ),
        ),
        (
            "sys.test.disk",
            builtin(
                sd_proto::SourceKind::Disk { path: None },
                Reading::Disk {
                    free: 1 << 30,
                    total: 1 << 32,
                },
            ),
        ),
        (
            "sys.test.disk-tmp",
            builtin(
                sd_proto::SourceKind::Disk { path: None },
                Reading::Disk {
                    free: 1 << 30,
                    total: 1 << 32,
                },
            ),
        ),
    ] {
        let s = got(id);
        assert_eq!(names(&s), names(&want), "{id}: field names");
        assert_eq!(s.lines.len(), want.lines.len(), "{id}: lines");
        assert!(
            s.value.as_ref().and_then(|v| v.as_number()).is_some(),
            "{id}: value"
        );
        assert!(s.progress.is_some(), "{id}: progress");
        if id != "sys.test.disk-tmp" {
            assert_eq!(s.title, want.title, "{id}: title");
        }
    }
    // A token scoped elsewhere is refused, and the script says why.
    let other = h.token("other", &["nas.*"]).await;
    let out = tokio::process::Command::new("sh")
        .arg(&script)
        .env("RUSTDECK_URL", &url)
        .env("RUSTDECK_TOKEN", &other)
        .env("SYSMON_PREFIX", "sys.test")
        .output()
        .await
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("scope"), "{err}");
}

/// A directory holding fake programs (`name` → shell script), to put first
/// on PATH.
#[cfg(unix)]
fn fake_bin(dir: &std::path::Path, progs: &[(&str, &str)]) -> std::ffi::OsString {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for (name, script) in progs {
        let p = bin.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{script}")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut path = bin.into_os_string();
    path.push(":");
    path.push(std::env::var_os("PATH").unwrap_or_default());
    path
}

/// The tiles a script printed with `--print`: (tile id, state).
#[cfg(unix)]
fn printed(out: &std::process::Output) -> Vec<(String, TileState)> {
    assert!(
        out.status.success(),
        "script failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| {
            let (id, body) = l.split_once(' ').unwrap();
            let st: TileState =
                serde_json::from_str(body).unwrap_or_else(|e| panic!("{id}: {e}: {body}"));
            st.validate().unwrap_or_else(|e| panic!("{id}: {e}"));
            (id.to_string(), st)
        })
        .collect()
}

#[cfg(unix)]
#[test]
fn the_gpu_script_shows_what_the_builtin_gpu_sources_do() {
    use sd_daemon::sources::{system_state, Reading};
    let builtin = |kind: sd_proto::SourceKind, r: Reading| {
        let s = sd_proto::Source {
            tile: TileId::new("x").unwrap(),
            kind,
            title: None,
            every_secs: None,
        };
        system_state(&s, r)
    };
    let script =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../integrations/gpu/gpu.sh");
    let run = |cards: &str, apps: &str| {
        let dir = tempfile::tempdir().unwrap();
        let fake = format!(
            "case \"$*\" in\n*--query-gpu*) printf '%s\\n' '{cards}' ;;\n*--query-compute-apps*) printf '%s\\n' '{apps}' ;;\nesac\n"
        );
        let path = fake_bin(dir.path(), &[("nvidia-smi", &fake)]);
        let out = std::process::Command::new("sh")
            .arg(&script)
            .arg("--print")
            .env("PATH", path)
            .env("GPU_PREFIX", "gpu.test")
            .output()
            .unwrap();
        printed(&out)
    };
    let same = |got: &TileState, want: &TileState, what: &str| {
        assert_eq!(got.title, want.title, "{what}: title");
        assert_eq!(got.value, want.value, "{what}: value");
        assert_eq!(got.lines, want.lines, "{what}: lines");
        assert_eq!(got.fields, want.fields, "{what}: fields");
        let (g, w) = (got.progress.unwrap(), want.progress.unwrap());
        assert!((g - w).abs() < 0.006, "{what}: progress {g} vs {w}");
    };
    let mib = 1u64 << 20;
    // A 16 GB card (it reports 16303 MiB), and a second one.
    let tiles = run(
        "GPU-a, 37, 15927, 16303, Test RTX\nGPU-b, 5, 512, 8192, Small Card",
        "",
    );
    let ids: Vec<_> = tiles.iter().map(|(i, _)| i.as_str()).collect();
    assert_eq!(
        ids,
        [
            "gpu.test.gpu",
            "gpu.test.vram",
            "gpu.test.gpu-1",
            "gpu.test.vram-1"
        ]
    );
    let gpu = |p: f32, n: &str| {
        builtin(
            sd_proto::SourceKind::Gpu,
            Reading::Gpu {
                percent: p,
                name: n.into(),
            },
        )
    };
    let vram = |used: u64, total: u64, n: &str| {
        builtin(
            sd_proto::SourceKind::GpuMemory,
            Reading::GpuMemory {
                used,
                total,
                name: n.into(),
            },
        )
    };
    same(&tiles[0].1, &gpu(37.0, "Test RTX"), "gpu");
    same(
        &tiles[1].1,
        &vram(15927 * mib, 16303 * mib, "Test RTX"),
        "vram",
    );
    assert_eq!(tiles[1].1.lines[1].text, "16 GB of 16 GB");
    same(&tiles[2].1, &gpu(5.0, "Small Card"), "gpu-1");
    same(
        &tiles[3].1,
        &vram(512 * mib, 8192 * mib, "Small Card"),
        "vram-1",
    );
    // A board sharing the system's memory (GB10): no memory of its own, so
    // its processes' share of the machine's.
    let tiles = run(
        "GPU-u, 12, [N/A], [N/A], NVIDIA GB10",
        "GPU-u, 94352\nGPU-other, 999\nGPU-u, 1000",
    );
    let total = std::fs::read_to_string("/proc/meminfo")
        .unwrap()
        .lines()
        .find_map(|l| l.strip_prefix("MemTotal:"))
        .map(|v| v.trim().trim_end_matches(" kB").parse::<u64>().unwrap() * 1024)
        .unwrap();
    same(&tiles[0].1, &gpu(12.0, "NVIDIA GB10"), "unified gpu");
    let used = 95352 * mib;
    same(
        &tiles[1].1,
        &vram(used, total, "NVIDIA GB10"),
        "unified vram",
    );
}

#[cfg(unix)]
#[tokio::test]
async fn the_vllm_script_pushes_tokens_per_second() {
    let h = harness().await;
    let token = h.token("vllm", &["vllm.*"]).await;
    let dir = tempfile::tempdir().unwrap();
    let tok_file = dir.path().join("vllm.token");
    std::fs::write(&tok_file, format!("{token}\n")).unwrap();
    // vLLM's /metrics through a fake curl: 500 more generated tokens and
    // 2000 more prompt tokens at each reading. Everything else goes to the
    // real curl (the push).
    let real = String::from_utf8(
        std::process::Command::new("sh")
            .args(["-c", "command -v curl"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let n = dir.path().join("n");
    let fake = format!(
        r#"case "$*" in
*/metrics*)
  n=$(cat '{n}' 2>/dev/null || echo 0); echo $((n + 1)) > '{n}'
  cat <<M
# HELP vllm:generation_tokens_total Number of generation tokens processed.
vllm:num_requests_running{{engine="0",model_name="test-model"}} 2.0
vllm:num_requests_waiting{{engine="0",model_name="test-model"}} 1.0
vllm:kv_cache_usage_perc{{engine="0",model_name="test-model"}} 0.25
vllm:prompt_tokens_total{{engine="0",model_name="test-model"}} $((10000 + n * 2000)).0
vllm:generation_tokens_total{{engine="0",model_name="test-model"}} $((1000 + n * 500)).0
M
  ;;
*) exec {real} "$@" ;;
esac
"#,
        n = n.display(),
        real = real.trim()
    );
    let path = fake_bin(dir.path(), &[("curl", &fake)]);
    let script =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../integrations/vllm/vllm.sh");
    let url = h.lan().trim_end_matches("/api/v1").to_string();
    let out = tokio::process::Command::new("sh")
        .arg(&script)
        .env("PATH", &path)
        .env("RUSTDECK_URL", &url)
        .env("RUSTDECK_TOKEN_FILE", &tok_file)
        .env("VLLM_URL", "http://vllm.invalid:8000")
        .env("VLLM_TILE", "vllm.test")
        .env("VLLM_SAMPLE", "1")
        .output()
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "vllm.sh failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let core = h.running.as_ref().unwrap().daemon.clone();
    let st = core
        .core()
        .live
        .get(&TileId::new("vllm.test").unwrap())
        .cloned()
        .expect("vllm.test wasn't pushed");
    let num = |k: &str| st.fields.get(k).and_then(|v| v.as_number()).unwrap();
    // 500 tokens over the ~1 s between the readings.
    let tok_s = num("tok_s");
    assert!((250.0..=520.0).contains(&tok_s), "tok/s {tok_s}");
    assert_eq!(st.value.as_ref().and_then(|v| v.as_number()), Some(tok_s));
    assert!((4.0 * tok_s - num("prompt_tok_s")).abs() < 4.0);
    assert_eq!(num("running"), 2.0);
    assert_eq!(num("waiting"), 1.0);
    assert_eq!(num("kv_cache"), 25.0);
    assert_eq!(
        st.fields.get("model"),
        Some(&sd_proto::StateValue::Text("test-model".into()))
    );
    assert_eq!(st.lines[1].text, "2 running, 1 waiting");
    // The look shipped beside it loads into a library as the daemon reads one.
    let looks = dir.path().join("looks");
    std::fs::create_dir(&looks).unwrap();
    std::fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../integrations/vllm/llm.toml"),
        looks.join("llm.toml"),
    )
    .unwrap();
    let (lib, problems) = sd_config::looks::load(&looks);
    assert!(problems.is_empty(), "{problems:?}");
    assert!(lib.contains_key("llm"));
    // A server that isn't vLLM: a clear error, nothing pushed.
    let out = tokio::process::Command::new("sh")
        .arg(&script)
        .arg("--print")
        .env("VLLM_URL", format!("{url}/api/v1/status"))
        .output()
        .await
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("vllm:"));
}
