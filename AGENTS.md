# AGENTS.md — working on rustdeck

## Project mode: REAL

GitHub-hosted, **public** (Nick confirmed 2026-12-04), org `evulnet`, repo
`rustdeck`, default branch `main`. **`v1.0.0` is tagged (2026-12-07): work on a
branch and open a PR; don't push to `main`.** (Before it, commits went straight
to `main`, Nick 2026-12-04: "it's just us".) `gh auth status` must show
`nkavassalis` before any push. `scripts/gate.sh` (fmt + clippy -D warnings +
full workspace tests + secret scan) must be green before any push or handoff.
Browser tier: N/A, there's no web UI. The iced GUI is covered by unit tests (form,
crop math), daemon IPC tests, and headless screenshots under Xvfb (below);
mouse interaction (crop drag/zoom, file drop, dragging keys on the grid, dragging
elements on the Looks tab's preview, dragging out a block on the Slice tab) needs a
manual check after any change to it (crop and file drop verified by Nick on Windows
2026-12-05; key, element and block dragging not yet).
Hardware tier needs a physical deck: `STREAMDECK_HW_TEST=1 cargo test -p sd-hw`
— a skip is not a pass; run it on the box that has the deck before calling
`sd-hw` done.

## Purpose

Pure-Rust, cross-platform (Win/Linux/macOS) control of an Elgato Stream Deck:
a daemon that owns the device and renders tiles, a GUI to configure them, and a
token-authenticated network API so other machines can push live-tile state (NAS
disk free, backup status, agent status). Spirit: boring local-first tooling —
TOML profiles, single-writer daemon, no Elgato-ecosystem compatibility layer.

**The full build plan is [PLAN.md](PLAN.md). It is the source of truth for
architecture and milestones; durable decisions get mirrored here.**

## Layout

See PLAN.md §3 for the rationale.

```
crates/sd-proto/      shared serde types: Profile, Tile, Action, Rule, TileState,
                      settings, IPC requests/responses, LAN API payloads
crates/sd-config/     paths, TOML profiles (with schema migration), settings,
                      atomic writes, content-addressed asset store, hashed tokens,
                      IPC endpoint + client, backup zip, autostart entries
crates/sd-render/     fit/crop, text, live-tile layout and looks, rules/tint, GIFs, SVG,
                      built-in icons, press variants, device encode (JPEG/BMP).
                      Golden tests live here
crates/sd-hw/         HID transport (async-hid) + report codec + model detection
                      (Kind) + MockTransport; m0_spike example; hw test tier
crates/sd-daemon/     streamdeckd: device threads, tokio + axum LAN state API,
                      localhost IPC, press actions, live-state persistence
crates/sd-focus/      which app has the focus (Win32 / X11), for switching profiles by
                      app; type-check its Windows half with --target x86_64-pc-windows-msvc
crates/sd-gpu/        GPU load and video memory for the gpu sources: PDH counters + DXGI
                      on Windows (type-check with --target x86_64-pc-windows-msvc),
                      amdgpu sysfs or nvidia-smi on Linux; `--example gpu` prints readings
crates/sd-client/     small LAN API client (push-tile, herdr bridge); no device
                      or image code, so pushers build fast
crates/sd-gui/        streamdeck-ui: iced. app.rs (state, messages, update) and app/:
                      inspector, looks_tab, settings_tab, slice_tab, reply, tests;
                      slice.rs (blocks of keys for slicing one picture)
crates/sd-cli/        streamdeck-cli
crates/rustdeck-tray/ Windows tray app hosting the daemon (win.rs; type-check here with
                      --target x86_64-pc-windows-msvc --no-default-features, since ring won't build)
crates/rustdeck-herdr/ herdr bridge: example LAN client (binary rustdeck-herdr)
integrations/herdr/   herdr plugin manifest, build.sh / build.ps1, README
integrations/sysmon/  sysmon.sh / sysmon.ps1: push another machine's CPU/memory/disk with the
                      built-in sources' field names (keep them in step with sources.rs)
integrations/gpu/     gpu.sh: push an NVIDIA machine's GPU load/memory (nvidia-smi; unified-memory
                      boards like GB10 too) with the built-in GPU sources' fields and text
integrations/vllm/    vllm.sh: push a vLLM server's tok/s, running/waiting, KV cache from /metrics;
                      llm.toml, a look graphing tok/s
integrations/template/ AGENTS.md brief + examples for other projects' integrations
                      (an API contract: keep it in step with sd-proto and lan.rs)
udev/                 70-streamdeck.rules (uaccess; must sort before 73-seat-late)
docs/                 protocol notes (MK.2, XL/Mini), install guide, example profile;
                      docs/schema: JSON Schemas of the push body and of looks (generated)
packaging/winget/     winget manifest templates used by the release workflow (installer type inno)
packaging/windows/    rustdeck.iss (Inno Setup installer, built by release.yml), rustdeck.svg/.ico
                      (regenerate the .ico: UPDATE_ICON=1 cargo test -p sd-render --test app_icon),
                      build_icon.rs (include!d by the four exes' build.rs; winresource, Windows only)
scripts/              gate.sh, secret-scan.sh
```

## How to run

```bash
cargo run -p sd-daemon -- --mock --mock-dump /tmp/keys    # daemon, simulated deck, PNG per key
cargo run -p sd-daemon                                    # daemon on the real deck
cargo run -p sd-cli -- status                             # streamdeck-cli over local IPC
cargo run -p sd-cli -- token create --label nas --scope 'nas.*'
cargo run -p sd-cli -- push-tile nas.disk --token sd1_… --title NAS --progress 0.6
cargo run -p sd-gui                                       # streamdeck-ui (needs the daemon)
```

`--home DIR` (daemon) / `RUSTDECK_HOME=DIR` (everything) keeps all state in one
directory, so a test instance never touches your real config. Other daemon
flags: `--mock-decks mk2,xl,mini` (several simulated decks, ids `mock-1`, …),
`--list-decks`, `--ipc-tcp`. `cargo run -p rustdeck-herdr -- --help` for the
herdr bridge. The M0 spike is still there:
`cargo run -p sd-hw --release --example m0_spike -- 120`.

### Headless GUI screenshots (dev hooks)

`streamdeck-ui` reads:

- `RUSTDECK_UI_SCREENSHOT=<png>`: save a screenshot after loading, then exit
- `RUSTDECK_UI_TAB=keys|slice|live|looks|tokens|settings`
- `RUSTDECK_UI_KEY=<n>`: select that key
- `RUSTDECK_UI_IMAGE=<file>`: import it for that key (opens the crop dialog), or
  on the Slice tab, the picture to slice
- `RUSTDECK_UI_SLICE=<key>-<key>`: the Slice tab's block of keys, by two corners
- `RUSTDECK_UI_PICKER=bg|label|sim|rule-bg:N|rule-fg:N|rule-tint:N`: open the
  colour picker on that field
- `RUSTDECK_UI_ICONS` (any value): open the icon library
- `RUSTDECK_UI_LOOK=<name>`: open that look on the Looks tab
- `RUSTDECK_UI_SIZE=WxH`: starting window size (default 1180x760), to fit a
  long page

`RUSTDECK_DECK=<id or name>` opens it on that deck, like the CLI's `--deck`.
With a `--mock` daemon on the same `RUSTDECK_HOME`:

```bash
RUSTDECK_HOME=$T RUSTDECK_UI_SCREENSHOT=/tmp/ui.png RUSTDECK_UI_KEY=0 \
  xvfb-run -a -s "-screen 0 1280x800x24" target/debug/streamdeck-ui
```

This dev box lacks `libxkbcommon-x11` and `libxcb-xkb`. Don't install them
system-wide: `apt-get download` both, `dpkg -x` them into a scratch dir, symlink
`libxkbcommon-x11.so` there, and point `LD_LIBRARY_PATH` at it.

## How to run the tests

```bash
cargo test --workspace          # hermetic; MockTransport, no hardware needed
STREAMDECK_HW_TEST=1 cargo test -p sd-hw --test hw -- --nocapture   # needs a deck
scripts/gate.sh                 # fmt + clippy -D warnings + tests + secret scan
```

Current state: every crate has hermetic tests. Daemon and CLI tests run the
real daemon on a MockTransport (one deck, or two for multi-deck) with real IPC
and real loopback HTTP. `cargo test -p sd-config example` parses
`docs/example-profile.toml`, so keep it valid. Golden images are in
`crates/sd-render/tests/golden` (regenerate with `UPDATE_GOLDENS=1` and look at
them before committing).

## Docs stay in sync

Any change to behaviour, config, CLI, GUI, the LAN API or integrations updates
README / CHANGELOG / AGENTS.md (and the relevant integrations/*/README.md or
docs/*.md) in the same commit. A LAN API change also updates
`integrations/template/AGENTS.md` and `examples/fake_rustdeck.py`, which other
projects' agents build against, and `docs/schema/` (push body, look):
regenerate with `UPDATE_SCHEMAS=1 cargo test -p sd-daemon --test schema`; the
test fails while they're stale. Never put real hostnames, private-range IPs,
usernames, serials or tokens in docs: use `<host>`, `192.0.2.x`, `sd1_…`.

## Design decisions (and why — don't undo casually)

- **Network clients can only push tile *state*.** Press actions (local commands,
  HTTP) fire only on physical button press. This is the LAN threat model — a
  leaked token must never mean remote code execution. Enforce in `sd-daemon`
  routing, not in handler logic.
- **Built-in sources are local config only.** They make the daemon send HTTP
  requests or run programs (command sources), so only IPC (GUI/CLI) or
  `settings.toml` may add one, never the LAN API. A LAN push to a tile a
  source feeds gets 409. Command sources run without a shell unless `shell`
  is set, and on Windows without a console window.
- **Daemon is the single config writer and sole device owner.** GUI edits via
  localhost IPC only. Never let the GUI open the HID device.
- **LAN listener binds 127.0.0.1 by default**; widening the bind is an
  ask-first action per house rules. `lan.allow` (IP/CIDR list) is checked in a
  router middleware before authentication; loopback is always allowed, and a
  bad hand-edited entry fails closed (loopback only).
- **Tokens stored as SHA-256 hashes only**, plaintext shown once at creation;
  constant-time compare; per-tile-pattern scopes; per-tile rate limits.
- **Own HID protocol module, pure Rust**, on `async-hid` (pinned `=0.5.3`, chosen
  at M0). On Windows the deck is bound to the inbox `HidUsb` driver; async-hid
  talks to it, so there's no driver swap and Elgato's app keeps working. `nusb`
  would need the deck rebound to WinUSB (Zadig), and the `hid` crate is a hidapi
  wrapper. Image bytes arrive pre-encoded; `sd-hw` only frames them. No `hidapi`
  C fallback without Nick's sign-off (PLAN.md §2).
- **The one non-pure-Rust dependency** is `ring` (C/asm), under rustls, in the
  daemon only: HTTPS press actions, and the LAN API's opt-in HTTPS
  (`lan.tls`; rcgen makes the self-signed certificate). The HID path and the
  CLI stay pure Rust, so the CLI's `push-tile` has no TLS: with HTTPS on, the
  daemon still answers plain HTTP from loopback (never from other machines).
- **opendeck is GPL** — read it for protocol facts, never copy code. Protocol
  findings must be re-derived into `docs/` as our own notes.
- **GUI is iced** (Nick's pick). Pin the version; expect breaking changes between
  minors and upgrade deliberately. The crop/pan widget is a custom `Widget`
  impl — budget for it, don't fake it with buttons.
- All fit/crop/tint/encode math in `sd-render` as pure functions with golden
  tests — the daemon should contain no image math.
- **LAN port is 20520** (moved from 60520 on 2026-12-05, Nick). 60520 is inside the OS
  ephemeral ranges (Linux 32768–60999, Windows/macOS 49152–65535) and Windows'
  Hyper-V/WSL reservations. 20520 is IANA-unassigned and below all of them. The
  listener also retries a failed bind every 2 s.
- **Decks are keyed by USB serial** (else the OS path), never by port or PID.
  The device manager never opens an OS path that's already open under another
  id: a serial can read back empty or garbled under load, and opening the
  deck twice makes two threads fight over it (seen on Windows, 2026-12-07).
  Detect the model from the PID table *and* the product string, never from the
  PID alone.

## Unverified / not yet done

- `sd-hw` is proven on Windows 11 with an MK.2 only (M0 done 2026-12-04: the hw
  tier passes, and Nick visually verified images, orientation, numbering,
  brightness and key presses). Linux (hidraw + udev rules) and macOS are written
  for but never run. The XL and Mini are written from protocol notes and never
  run on hardware (`Kind::verified_on_hardware`).
- Multi-deck: tested with two mock decks and one real deck; two real decks
  untested. Two daemons on different homes would fight over the same real deck;
  the single-instance check is per home only.
- Autostart: the Windows Run key is verified (via the tray); the systemd user
  unit and the macOS LaunchAgent have never run on a real machine.
- winget: CI, the draft-release workflow and the manifests exist; no release
  has been cut yet.
- The installer (rustdeck.iss): built in CI by the release dry run; installing,
  upgrading and uninstalling it on a real machine, and the winget inno manifest,
  are untried. The tray's check for Elgato's app (a process named
  `StreamDeck.exe`) hasn't seen the real app: Nick's PC doesn't have it.
- `integrations/gpu` and `integrations/vllm`: run on a DGX Spark (GB10, vLLM,
  2026-12-07); tok/s matched a test request. Discrete cards and several GPUs
  are tested on a fake `nvidia-smi` only.
- `integrations/sysmon/sysmon.ps1`: readings verified with `-Print` on
  Windows 11 (Windows PowerShell 5.1, 2026-12-06); an actual push from
  Windows hasn't been tried. `sysmon.sh` is covered by a daemon test.
- Command sources on Windows (`cmd /C` with the line passed raw, the hidden
  console window) are untested, and there a timeout kills only the program,
  not what it started (no job object yet); the Linux path is covered by
  tests, including the process-group kill.
- GPU sources: `sd-gpu` matches nvidia-smi on Nick's RTX 5070 Ti (Windows 11,
  2026-12-07; `--example gpu`). There DXGI's LUID for the card isn't the one
  the counters use, hence `pick_luid`'s fallback; `-- --diagnose` shows what
  the counters see. Other vendors on Windows, and the amdgpu and nvidia-smi
  paths on Linux, are tested on canned files and output only.
- Switching profiles by app: the logic is tested (SimulateFocus), but the
  focus watcher itself (`sd-focus`) has never run on a real desktop, Windows
  or X11.
- Sleep (brightness 0, animations paused): tested on a mock deck only; whether
  brightness 0 fully darkens a real MK.2 hasn't been checked.
- Dropping an image onto the key under the cursor works on Windows only; other
  OSes ask which key (winit 0.30 gives no drop position).

## The test deck

- Model: **Stream Deck MK.2, USB `0fd9:00a5`** (product string "Stream Deck
  MK.2"), found on Nick's Windows workstation 2026-12-04. PID 0x00a5 is not the
  0x0080 usually listed for MK.2 (probably a later hardware revision).
- The deck is NOT on this dev box. It is plugged into Nick's Windows 11
  workstation (reachable over SSH; access details live
  outside the repo). It is Nick's daily machine: read-only probes are fine, but
  building there, writing to the deck, or installing anything needs Nick's OK.
  Anything `sd-hw`-related is unproven until it runs there.

## Do not touch

- `.githooks/pre-push` (REAL-mode gate-enforcing push guard).
- `scripts/secret-scan.sh` (wired into gate).
- The network-can't-trigger-commands invariant (above).
