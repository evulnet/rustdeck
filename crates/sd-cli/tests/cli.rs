//! Drive the real `streamdeck-cli` binary against an in-process mock daemon.

use std::process::Command;

use sd_config::Paths;
use sd_daemon::{start, IpcMode, Options};
use sd_proto::{Content, Profile, ProfileName, Tile, TileId};

fn cli(home: &std::path::Path, args: &[&str]) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_streamdeck-cli"))
        .args(args)
        .env("RUSTDECK_HOME", home)
        .env_remove("STREAMDECK_TOKEN")
        .env_remove("STREAMDECK_URL")
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn token_push_status_profile_asset() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_path_buf();
    let paths = Paths::under(&home);
    let mut s = sd_proto::ipc::DaemonSettings::default();
    s.lan.listen = "127.0.0.1:0".into();
    sd_config::settings::save(&paths.settings_file(), &s).unwrap();
    let mut p = Profile::new(ProfileName::default());
    p.set_tile(Tile {
        key: 4,
        content: Content::Live {
            look: None,
            id: TileId::new("nas.disk").unwrap(),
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
    });
    sd_config::ProfileStore::new(paths.profiles_dir())
        .save(&p)
        .unwrap();
    let running = start(Options {
        paths,
        mock: vec![Default::default()],
        mock_dump: None,
        ipc: IpcMode::platform_default(),
    })
    .await
    .unwrap();
    let d = running.daemon.clone();
    let url = loop {
        if let Some(a) = d.core().lan_bound {
            break format!("http://{a}");
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    };

    let h = home.clone();
    let u = url.clone();
    tokio::task::spawn_blocking(move || {
        let (ok, out, _) = cli(&h, &["status"]);
        assert!(ok && out.contains("device: Stream Deck MK.2"), "{out}");

        let (ok, token, err) = cli(
            &h,
            &["token", "create", "--label", "nas", "--scope", "nas.*"],
        );
        assert!(ok, "{err}");
        let token = token.trim().to_string();
        assert!(token.starts_with("sd1_") && err.contains("only time"));

        let (ok, out, _) = cli(&h, &["token", "list"]);
        assert!(
            ok && out.contains("nas.*") && !out.contains(&token[4..]),
            "list never shows secrets: {out}"
        );
        assert!(
            out.contains("s ago, never used") && !out.contains("created 17"),
            "readable times: {out}"
        );

        let push = |id: &str, tok: &str| {
            cli(
                &h,
                &[
                    "push-tile",
                    id,
                    "--url",
                    &u,
                    "--token",
                    tok,
                    "--title",
                    "NAS",
                    "--line",
                    "#00ff00:1.2 TB free",
                    "--progress",
                    "0.6",
                ],
            )
        };
        let (ok, out, err) = push("nas.disk", &token);
        assert!(ok && out.contains("pushed"), "{err}");
        let (ok, out, err) = cli(&h, &["live"]);
        assert!(ok, "{err}");
        assert!(
            out.contains("nas.disk") && out.contains("from nas") && out.contains("key 4"),
            "{out}"
        );
        let (ok, _, err) = push("backup.x", &token);
        assert!(!ok && err.contains("403"), "{err}");
        let (ok, _, err) = push("nas.disk", "sd1_bad");
        assert!(!ok && err.contains("401"), "{err}");
        let (ok, _, err) = cli(
            &h,
            &[
                "push-tile",
                "nas.disk",
                "--url",
                &u,
                "--token",
                &token,
                "--progress",
                "2",
            ],
        );
        assert!(!ok && err.contains("progress"), "{err}");

        let (ok, out, _) = cli(&h, &["remote-status", "--url", &u]);
        assert!(ok && out.contains("connected"), "{out}");

        let (ok, out, _) = cli(&h, &["profile", "list"]);
        assert!(ok && out.contains("* default"), "{out}");
        let (ok, out, _) = cli(&h, &["profile", "show"]);
        assert!(ok && out.contains("nas.disk"), "{out}");
        let zip = h.join("default.zip");
        let (ok, out, err) = cli(&h, &["profile", "export", "default", zip.to_str().unwrap()]);
        assert!(ok && out.contains("wrote"), "{out}{err}");
        let (ok, out, err) = cli(&h, &["profile", "import", zip.to_str().unwrap()]);
        assert!(
            ok && out.contains("imported as profile default-2"),
            "{out}{err}"
        );
        let (ok, out, err) = cli(
            &h,
            &["profile", "import", zip.to_str().unwrap(), "--as", "copy"],
        );
        assert!(ok && out.contains("profile copy"), "{out}{err}");
        for n in ["copy", "default-2"] {
            let (ok, _, err) = cli(&h, &["profile", "delete", n]);
            assert!(ok, "{err}");
        }
        let (ok, _, err) = cli(&h, &["profile", "delete", "default"]);
        assert!(!ok, "the shown profile can't be deleted: {err}");

        let img = h.join("a.png");
        image::RgbImage::from_pixel(4, 4, image::Rgb([9, 9, 9]))
            .save(&img)
            .unwrap();
        let (ok, out, err) = cli(&h, &["asset", "add", img.to_str().unwrap()]);
        assert!(ok && out.trim().ends_with(".png"), "{err}");
        let (ok, out, _) = cli(&h, &["asset", "icons"]);
        assert!(ok && out.lines().any(|l| l == "check"), "{out}");
        let (ok, out, err) = cli(&h, &["asset", "add", "--icon", "check"]);
        assert!(ok && out.trim().ends_with(".svg"), "{err}");
        let (ok, _, err) = cli(&h, &["asset", "add", "--icon", "nope"]);
        assert!(!ok && err.contains("no built-in icon"), "{err}");

        // Back up while the token exists...
        let zip = h.join("backup.zip");
        let (ok, out, err) = cli(&h, &["backup", zip.to_str().unwrap()]);
        assert!(ok && zip.is_file(), "{out}{err}");
        assert!(
            out.contains("1 profile(s) [default]") && out.contains("tokens: yes"),
            "{out}"
        );

        let (ok, _, _) = cli(&h, &["token", "revoke", "nas"]);
        assert!(ok);
        let (ok, _, err) = push("nas.disk", &token);
        assert!(!ok && err.contains("401"), "{err}");

        // ...and restoring brings it back.
        let (ok, out, err) = cli(&h, &["restore", zip.to_str().unwrap(), "--yes"]);
        assert!(ok && out.contains("previous state"), "{out}{err}");
        let (ok, _, err) = push("nas.disk", &token);
        assert!(ok, "{err}");
    })
    .await
    .unwrap();
    assert!(d
        .core()
        .live
        .contains_key(&TileId::new("nas.disk").unwrap()));
    running.shutdown();
}

#[test]
fn daemon_commands_fail_cleanly_without_a_daemon() {
    let dir = tempfile::tempdir().unwrap();
    let (ok, _, err) = cli(dir.path(), &["token", "list"]);
    assert!(!ok && err.contains("not running"), "{err}");
}

#[tokio::test(flavor = "multi_thread")]
async fn decks_are_listed_named_and_addressed() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_path_buf();
    let paths = Paths::under(&home);
    let mut s = sd_proto::ipc::DaemonSettings::default();
    s.lan.listen = "127.0.0.1:0".into();
    sd_config::settings::save(&paths.settings_file(), &s).unwrap();
    let running = start(Options {
        paths,
        mock: vec![
            sd_hw::mock::MockTransport::new(sd_hw::Kind::Mk2),
            sd_hw::mock::MockTransport::new(sd_hw::Kind::Xl),
        ],
        mock_dump: None,
        ipc: IpcMode::platform_default(),
    })
    .await
    .unwrap();
    let d = running.daemon.clone();
    while d.core().decks.iter().filter(|x| x.device.is_some()).count() < 2 {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let h = home.clone();
    tokio::task::spawn_blocking(move || {
        let (ok, out, err) = cli(&h, &["decks", "list"]);
        assert!(ok, "{err}");
        assert!(
            out.contains("mock-1") && out.contains("Stream Deck XL"),
            "{out}"
        );

        let (ok, _, err) = cli(&h, &["decks", "rename", "mock-2", "Right"]);
        assert!(ok, "{err}");
        let (ok, out, err) = cli(&h, &["--deck", "right", "status"]);
        assert!(ok, "{err}");
        assert!(out.contains("Stream Deck XL (32 keys"), "{out}");
        assert!(
            out.contains("* Right"),
            "the addressed deck is starred: {out}"
        );

        let (ok, _, err) = cli(&h, &["--deck", "nope", "status"]);
        assert!(!ok && err.contains("no deck \"nope\""), "{err}");

        // Each deck switches on its own.
        let (ok, _, err) = cli(&h, &["--deck", "Right", "brightness", "40"]);
        assert!(ok, "{err}");
        let (ok, _, err) = cli(&h, &["decks", "forget", "Right"]);
        assert!(!ok && err.contains("plugged in"), "{err}");
        let (ok, out, err) = cli(&h, &["decks", "forget", "--unplugged"]);
        assert!(ok && out.contains("nothing to forget"), "{out}{err}");

        let (ok, out, err) = cli(
            &h,
            &["lan", "--allow", "192.0.2.45", "--allow", "198.51.100.0/24"],
        );
        assert!(ok, "{err}");
        assert!(out.contains("192.0.2.45, 198.51.100.0/24"), "{out}");
        let (ok, _, err) = cli(&h, &["lan", "--allow", "nas.local"]);
        assert!(!ok && err.contains("bad allow entry"), "{err}");
        let (ok, out, _) = cli(&h, &["idle", "--after", "300", "--to", "5"]);
        assert!(ok && out.contains("dim to 5% after 300 s"), "{out}");
        let (ok, _, err) = cli(&h, &["idle", "--after", "1"]);
        assert!(!ok && err.contains("dim after"), "{err}");
        let (ok, out, _) = cli(&h, &["idle", "--off"]);
        assert!(ok && out.contains("never"), "{out}");
        let (ok, out, _) = cli(&h, &["lan", "--allow-any"]);
        assert!(ok && out.contains("anywhere"), "{out}");

        let (ok, _, err) = cli(&h, &["focus", "add", "obs64", "nope"]);
        assert!(!ok && err.contains("no profile nope"), "{err}");
        let (ok, _, err) = cli(&h, &["focus", "add", "obs64.exe", "default"]);
        assert!(ok, "{err}");
        let (ok, _, err) = cli(&h, &["focus", "fallback", "default"]);
        assert!(ok, "{err}");
        let (ok, out, err) = cli(&h, &["focus"]);
        assert!(ok, "{err}");
        assert!(out.contains("obs64.exe → default"), "{out}");
        assert!(out.contains("any other app → default"), "{out}");
        let (ok, _, err) = cli(&h, &["focus", "remove", "OBS64"]);
        assert!(ok, "{err}");
        let (ok, out, _) = cli(&h, &["focus", "list"]);
        assert!(ok && out.contains("no app rules"), "{out}");
    })
    .await
    .unwrap();
    running.shutdown();
}

/// `source add --command`: the daemon runs it and its output reaches the tile.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_command_source_feeds_its_tile() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_path_buf();
    let paths = Paths::under(&home);
    let mut s = sd_proto::ipc::DaemonSettings::default();
    s.lan.listen = "127.0.0.1:0".into();
    sd_config::settings::save(&paths.settings_file(), &s).unwrap();
    let running = start(Options {
        paths,
        mock: vec![Default::default()],
        mock_dump: None,
        ipc: IpcMode::platform_default(),
    })
    .await
    .unwrap();
    let h = home.clone();
    let (ok, out, err) = tokio::task::spawn_blocking(move || {
        cli(
            &h,
            &[
                "source",
                "add",
                "box.temp",
                "--command",
                r#"echo "{\"temp\": 41.5}""#,
                "--value",
                "/temp",
                "--every",
                "60",
            ],
        )
    })
    .await
    .unwrap();
    assert!(ok, "{err}");
    assert!(out.contains("run echo"), "{out}");
    let d = running.daemon.clone();
    let id = TileId::new("box.temp").unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let v = d.core().live.get(&id).and_then(|s| s.value.clone());
        if v == Some(sd_proto::StateValue::Number(41.5)) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "no value yet: {v:?}");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    // --shell and --timeout belong to --command.
    let h = home.clone();
    let (ok, _, _) =
        tokio::task::spawn_blocking(move || cli(&h, &["source", "add", "x", "--cpu", "--shell"]))
            .await
            .unwrap();
    assert!(!ok);
}
