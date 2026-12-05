# rustdeck — Rust daemon + GUI for Elgato Stream Deck

**Status: M0–M5 done (REAL mode; commit straight to `main` until 1.0, then branch + PR).**
Next: M6 (Linux/macOS hardware pass, udev rules, install docs, tray/autostart). This document is the build plan; keep it
current as decisions change, and mirror durable decisions into AGENTS.md.

Reference implementation studied: <https://github.com/nekename/opendeck> (GPLv3,
Tauri/TypeScript frontend + Rust `src-tauri`). We use it **as a protocol reference
only** — no code is copied (its GPL would infect us; our code is original). Its
hardware layer is the `elgato-streamdeck` crate (Botspot), which we consult for
report layouts but do not link against (see "Pure Rust" below).

---

## 1. What we are building

A cross-platform (Windows / Linux / macOS) **pure-Rust** system with three binaries:

| Binary          | Role |
|-----------------|------|
| `streamdeckd`   | Daemon. Sole owner of the USB device. Renders tiles, receives authenticated network updates, executes press actions. |
| `streamdeck-ui` | Desktop GUI. Edit profiles: assign images (crop/scale), configure live tiles, configure press actions, manage network tokens. |
| `streamdeck-cli`| Small client: `push-tile`, `status`, `token create` — for scripts on other machines (NAS cron posts disk space, backup scripts post status, etc.). |

### Tile model (v1)

Every key on the grid is one of two kinds:

1. **Visual tile** — a square image from disk, fit into the key with a mode:
   `cover` (scale + center crop), `contain` (letterbox on bg color), `stretch`.
   Plus optional text label overlay (text, size, color, position).
2. **Live tile** — rendered from state pushed to the daemon over the network.
   State payload (JSON) may contain any of:
   - `image`: base64 PNG/JPEG (rendered with the same fit modes)
   - `title` / `lines[]`: text with colors
   - `progress`: 0.0–1.0 → progress bar
   - `bg`, `fg`: colors
   Examples: disk free on a NAS, backup status, herdr agent status.

Both kinds also carry a **press action** (orthogonal to kind):

- `command`: run a local program — `argv: [..]` array, no shell by default
  (opt-in `shell: true` per action), cwd + env passthrough, timeout, kill-on-exit.
- `http`: GET/POST (and PUT/DELETE) to a URL with configurable headers and body;
  body may interpolate `{{tile.*}}` values from the tile's current state.
- `profile`: switch profile (post-MVP).

### Hard invariant (security)

**Network clients can only update tile *state*. They can never trigger local
commands, HTTP actions, or config changes.** Press actions execute only on a
physical button press. This is the whole threat model for exposing the daemon to
the LAN. Tokens gate state pushes; a leaked token can at worst spam your tiles.

---

## 2. Hardware layer

### Facts (verified against opendeck + the `elgato-streamdeck` 0.14 crate source)

- Elgato USB VID `0x0fd9`. **The PID list below is unverified and conflicts with real
  hardware: Nick's MK.2 reports `0x00a5`.** Re-derive the table into `docs/` during M0.
  PIDs: Original `0x0060`, Mini `0x0063`, MK.2 `0x006c`,
  XL `0x006c` (distinguished by key count / endpoint layout), Pedal `0x0067`,
  `+` and `Pedal` have LCD strips (out of scope for v1 — see Non-goals).
- Transport is **HID report traffic**. **Corrected for the MK.2 by M0 (2026-12-04);
  the authoritative notes are [docs/protocol-mk2.md](docs/protocol-mk2.md):**
  - **Key state in**: input report `0x01`, `[01 00 count_lo count_hi state×15]`.
    Every report carries all 15 keys and we diff successive reports.
  - **Key images out**: output report `0x02`, 1024-byte pages, 8-byte header.
    The payload is a **72×72 JPEG rotated 180°**, not RGB565; RGB565/BMP belongs
    to the Original (v1) protocol, which is out of scope until someone owns one.
  - **Brightness**: *feature* report `03 08 <percent>` (32 bytes). Reset: `03 02`.
  - **Firmware / serial**: get-feature `0x05` / `0x06`, ASCII at offset 6 / 2.
- opendeck's usage pattern (`src-tauri/src/elgato.rs`): decode base64 image →
  `image::load_from_memory` → `device.set_button_image(idx, img)`; LCD/touchpoint
  paths for the `+` family. Confirms the crate encapsulates all per-model quirks.

### Pure Rust decision

"Pure Rust" rules out linking `hidapi` (the `hidapi` crate builds bundled C via
`cc`). Two candidate transports, both pure Rust:

- **`nusb`** (1.0, pure-Rust cross-platform USB; Windows via WinUSB, Linux via
  raw-usb, macOS via IOKit) + our own HID report framing. Most "pure", most control.
- ~~**`hid`** crate~~: on inspection it is a *hidapi* wrapper (C), so it is out.
- **`async-hid`** (0.5.3, MIT): pure Rust over the OS HID class driver (Win32 HID,
  hidraw, IOHIDManager), with input, output and feature reports.

We write our **own ~400-line protocol module** (`sd-hw`) either way; the report
layouts above are simple and fully documented by the reference. This also frees us
to add Ajazz/Mirabox support later (same trick `mirajazz` uses).

**M0 decision (2026-12-04): `async-hid`**, pinned `=0.5.3`, behind `sd-hw`'s own
blocking `Transport` trait (a reader thread plus a channel, so read timeouts never
cancel OS reads). `nusb` is rejected: on Windows it needs the deck rebound to
WinUSB. Proven on Windows 11 with a real MK.2: enumerate, open, firmware and
serial reads, and accepted brightness and image writes (full grid in 6.5 ms).
Linux and macOS are written for but unproven.

> **Outbound TLS (M3, 2026-12-04):** HTTP press actions use `reqwest` with
> rustls on the `ring` provider. ring contains C and assembly, so it is the
> first non-pure-Rust dependency. It sits only on the outbound-HTTPS action
> path, and it builds with just the C compiler MSVC/Xcode/gcc already provide
> (aws-lc, reqwest's default, needs more tooling). The HID path and the CLI stay
> pure Rust (the CLI's `ureq` has no TLS: the LAN API is plain HTTP in v1).

> Fallback (explicitly authorized deviation if both transports misbehave):
> `elgato-streamdeck` + `hidapi`. It compiles bundled C — still no system deps,
> but not pure Rust. Decision recorded here if taken.

### OS plumbing

- **Linux**: `udev/70-streamdeck.rules` (done 2026-12-05): `SUBSYSTEM=="hidraw"`,
  `TAG+="uaccess"`, plus a commented group/MODE line for headless service users.
  hidraw, not usb, because async-hid opens `/dev/hidraw*`. Named 70-, not 99-:
  uaccess only works before `73-seat-late.rules`. Unproven on a real deck. Still to do:
  install docs + maybe `streamdeck-cli install-udev`.
- **Windows**: the deck enumerates under the inbox `HidUsb` driver (observed
  2026-12-04 on an MK.2 `0fd9:00a5`). `nusb` would need the driver rebound to
  WinUSB (Zadig/`wdi-simple`), which locks out Elgato's app and is invasive for
  users. This weighs strongly toward an HID-class transport (`hid`/`async-hid`
  style, Win32 HID API via the `windows` crate) over `nusb` on Windows. M0 confirms.
- **macOS**: IOKit HID, no special permissions for unsigned local apps.

---

## 3. Workspace layout

```
Cargo.toml              # workspace
crates/
  sd-proto/             # serde types shared by all binaries: Profile, Tile, Action,
                        # TileState, daemon API request/response, token types
  sd-config/            # profile load/save (TOML), schema versioning, atomic writes,
                        # asset store (content-addressed images under data dir)
  sd-render/            # image fit/crop (cover/contain/stretch), text overlay
                        # (ab_glyph), progress bar, device-format encode (JPEG), golden
                        # image tests
  sd-hw/                # transport trait + async-hid impl + report encoder/decoder,
                        # device Kind detection, MockDevice for tests
  sd-daemon/            # streamdeckd: tokio runtime, device task, config watcher,
                        # axum HTTP API (LAN) + localhost IPC (GUI), scheduler
  sd-gui/               # streamdeck-ui: iced app
  sd-cli/               # streamdeck-cli
udev/70-streamdeck.rules
docs/                   # protocol notes, per-model quirks learned in M0
```

### Storage (house-style: boring, inspectable)

- `~/.config/rustdeck/profiles/*.toml` — human-editable profiles (one file each).
- `~/.config/rustdeck/tokens.json` — token **hashes** only (SHA-256 of the
  32-byte random token), with label + scopes; plaintext token shown once at creation.
- `~/.local/share/rustdeck/assets/<sha256>.<ext>` — content-addressed image assets.
- No SQLite needed in v1; if we ever need history (e.g. live-tile event log), add
  SQLite(WAL) then, in `state/`.

### Config ownership

The **daemon is the single writer** of config. The GUI edits through the daemon's
localhost IPC and the daemon hot-applies (diff profile → re-render changed tiles
only). No file-watching races, no "GUI and daemon both own the device" problem.

---

## 4. Network API (daemon)

Two listeners:

1. **LAN API** (axum, HTTP; TLS optional post-MVP via rustls + self-signed):
   - `POST /api/v1/tiles/{tile_id}/state` — body: JSON `TileState` (image base64,
     text, progress…). Auth: `Authorization: Bearer <token>` or `X-StreamDeck-Token`.
     Per-tile rate limit (e.g. 4/s burst 8) → 429. Max body 2 MiB.
   - `GET /api/v1/tiles` — tile ids/kinds (read-only, token-gated).
   - `GET /api/v1/status` — device connected?, key count, uptime (no secrets).
   - **Bind `127.0.0.1` by default.** LAN bind requires explicit config
     (`listen = "0.0.0.0:20520"`) — house rule: widening a bind address is asked-first.
2. **Local IPC** (Unix socket on Linux/macOS; named pipe / localhost-TCP-with-
   ephemeral-key-file on Windows): full config CRUD, token management, profile
   switch, brightness, "flash a tile" preview. GUI uses only this. Never bound to TCP.

Token lifecycle: `streamdeck-cli token create --label nas-backup` → prints
`sd1_<64 hex>` once; stored hashed; revocable by label in GUI. Constant-time
compare. Tokens carry allowed tile-id patterns (scope), e.g. `nas.*`.

Default port **20520** (was 60520 until 2026-12-05). 60520 is IANA-unassigned
but inside every OS's ephemeral range and the range Windows reserves for
Hyper-V/WSL, so a bind could fail now and then. 20520 is IANA-unassigned and
below all of those (Nick, 2026-12-05). The listener also retries a failed bind every 2 s.

---

## 5. Rendering pipeline

- Source of truth: `Profile` + per-tile `TileState` (live tiles) in daemon memory.
- On change (config edit, state push, device (re)connect): re-render **only dirty
  tiles** → 72×72 image → device format (JPEG, rotated, for MK.2) → HID write. Full-grid refresh ~50 ms budget.
- Fit: `image` crate — `resize` with `Lanczos3` + center crop for cover; contain
  composites onto bg. All crop math lives in `sd-render` with unit tests.
- Text: `ab_glyph` with a bundled TTF (e.g. Inter subset); label overlay on visual
  tiles, full text layout for live tiles. No system font dependency (pure-Rust +
  reproducible rendering).
- Device-format encoding (MK.2: rotate 180° + JPEG) is a pure function in
  `sd-render`. `sd-hw` takes the encoded bytes and only frames them into reports
  (golden byte tests live in `sd-hw::codec`).

## 6. GUI (iced)

**iced 0.14** (pure Rust, wgpu-backed) — **chosen by Nick, 2025-12**. Rejected:
slint (GPLv3/commercial license, DSL friction for the custom crop widget) and
egui (tool-UI look; fine but we want the more polished app). Accepted costs:
iced's minor-version API churn (pin the version; upgrade deliberately) and
writing the crop/pan widget against the `Widget` trait. If iced becomes a
blocker, escalate before rewriting the GUI in anything.

Screens:
1. **Grid editor** — visual mock of the device (per-model geometry). Click a key →
   right-hand inspector. Drag image file onto a key → crop/scale dialog (pan+zoom
   rectangle over the source image, live preview at 72×72).
2. **Inspector** — kind (visual/live), fit mode, label, press action editor
   (command argv list editor; HTTP method/url/headers/body with `{{var}}` hints),
   "Test action" button (runs it once, shows stdout/exit or HTTP response).
3. **Live tiles** — list of tile ids + scopes + a "simulate push" box (posts a
   sample state so you can see the render without another machine).
4. **Tokens** — create/revoke, label, scope editor, last-used timestamp.
5. **Settings** — brightness slider, LAN bind toggle, profile management
   (new/duplicate/rename/switch).

The GUI never talks to the device; everything round-trips through local IPC so
what you see is what the daemon has.

## 7. Testing strategy (SIMPLE-mode bar, but honest)

- `sd-hw`: golden-byte tests for every report encoder (per model); MockDevice
  implements the transport trait for daemon tests. **Hardware tests behind
  `STREAMDECK_HW_TEST=1`** — skipped by default, run manually with a deck attached.
- `sd-render`: golden PNG tests (committed expected 72×72 outputs) for fit modes,
  text, progress, rotate+JPEG encode (decode back, compare within tolerance).
- `sd-daemon`: axum request tests (auth 401/403, rate limit 429, body cap),
  profile-diff → minimal-refresh logic via MockDevice.
- `sd-config`: TOML round-trip, atomic write, schema-version migration test.
- `cargo fmt --check`, `clippy -D warnings` in `scripts/gate.sh` (already wired to
  the pre-push hook).

## 8. Milestones

- **M0 — Hardware spike (gated go/no-go).** `sd-hw` on real hardware: enumerate,
  key events, paint grid a test pattern, brightness. Decide `nusb` vs `hid`.
  **Status: DONE on Windows 11 (2026-12-04).** `async-hid` chosen. Orientation,
  numbering, brightness and key presses were verified by Nick at the deck, and the
  hw tier passes. Linux and macOS remain unproven (M6).
  Capture golden bytes for protocol tests. *The deck is not on the primary dev
  box — M0 runs on the machine that has it (repo is fully portable; everything
  before/after M0 is hermetic via MockDevice).*
- **M1 — Core types + config.** `sd-proto`, `sd-config` with tests; example profile TOML.
- **M2 — Rendering.** `sd-render` complete with golden tests; CLI `paint` subcommand
  (paints an image file on key N) as the first end-to-end proof.
- **M2 — also:** CLI `brightness <0-100>` (device brightness is a first-class
  feature Nick asked for).
- **M2 — also: animated GIF keys** (Nick, 2026-12-04). `sd-render` decodes the
  frames and the daemon plays them per key. Like Elgato's own app, a key
  animation is capped at **300 frames / 4 MB**. A bigger GIF is refused on upload,
  and the GUI/CLI offer to trim it: `sd-render::gif::suggest_loop` finds the
  ≤300-frame window with the least visible wrap, and `trim` re-encodes it, shrunk
  to fit 144 px.
- **M3 — Daemon. DONE (2026-12-04).** Device task + MockDevice, local IPC, profile hot-reload, press →
  command/http actions. Brightness is persisted in config, restored on (re)connect,
  and settable over local IPC (not over the LAN API: that stays state-only).
- **M4 — Network API + CLI. DONE (2026-12-04).** Tokens, state push, rate limits, `streamdeck-cli`
  (`token create`, `push-tile`, `status`). Test with curl from another box.
- **M4 — example client: herdr bridge** (Nick, 2026-12-04). `crates/rustdeck-herdr`
  plus `integrations/herdr/herdr-plugin.toml`: one key that is green (nothing
  needs you), yellow (an agent finished) or red (an agent is blocked), from
  `herdr agent list`. It is read-only towards herdr and state-only towards rustdeck.
- **M5 — GUI. DONE (2026-12-04).** Grid editor, crop dialog, inspector, simulate-push, brightness
  slider (live, through IPC).
- **Open checks before calling M2–M5 verified** (Nick, at the deck, next session):
  1. ~~M2 on the real deck~~ **DONE (2026-12-05)**: still image on key 0, a
     300-frame GIF on key 7, brightness 40 → 70, all verified by Nick at the
     deck; deck reset afterwards.
  2. ~~Daemon + GUI end-to-end on Windows~~ **DONE (2026-12-05)**: image import,
     crop, brightness and an HTTP action fired by a physical press, verified by
     Nick at the deck.
  3. ~~GUI mouse interaction~~ **DONE (2026-12-05)**: crop drag/zoom, file drop
     (now onto the key under the cursor), press feedback, verified by Nick.
  4. Then remove the scratch checkout on the Windows box (when Nick says).
- **M5 — also (Nick, 2026-12-05):** press feedback (keys dim / brighten / zoom
  out / zoom in while held; profile default `dim`, per-key override), and a
  dropped image goes on the key it's dropped on. winit 0.30 gives no drop
  position, so on Windows the GUI reads the cursor (`GetCursorPos`); elsewhere it
  asks which key. Revisit when iced moves to a winit with drag positions.
- **M5 — also (Nick, 2026-12-05):** animated previews in the GUI (grid,
  inspector, crop dialog, trim prompt with its loop seam); a press no longer
  restarts a key's animation. Daemon reconnects/repaints after system sleep
  (wall-clock gap). **Verified 2026-12-05** on the Windows box: the USB handle
  survived sleep without an error, the gap check fired and every key came back.
- **M6 — Polish.** udev rules + install docs, Windows/macOS pass (Nick-driven on
  those machines), tray icon / autostart, per-model geometry for Mini/XL.
  Done 2026-12-05 (unverified on hardware where noted): XL/Mini support, udev rules,
  `rustdeck-tray` (Windows, hosts the daemon, logs to `<data>/logs`), `streamdeck-cli
  autostart` (Run key / systemd user unit / LaunchAgent), single-instance check,
  docs/install.md. Tray verified on Windows 11 + MK.2 2026-12-05 (start, GUI, autostart
  on/off, second instance, unplug/replug, quit). winget: CI + draft-release workflow +
  manifests in packaging/winget (validated with winget 1.29); first release not yet cut.
- **Multi-deck (post-M6, 2026-12-05).** One thread per deck under a manager that rescans
  every 2 s (or at once when a deck is lost). Decks are keyed by hardware id (USB serial,
  else the OS path) in `settings.decks` {name, profile, model}; IPC `ForDeck{deck, request}`
  wraps any request, and old clients get the default (first attached) deck. Live states are
  shared across decks; brightness stays per profile. Press cooldown (`cooldown_ms`,
  profile default 250 ms, per-key override) enforced in the daemon's event loop.
  Hermetic tests with two mock decks; one real deck verified, two untested.
- **Roadmap (asked for, not started).**
  - Built-in pollers: the daemon fetches a URL every N s, takes a value from the JSON
    by path, and drives a live tile (outbound only; the network still can't trigger
    commands).
  - Clock and system tiles (time/date, CPU, RAM, disk) rendered by the daemon.
  - Multi-step actions: one key runs several actions in order with optional delays.
  - herdr: acknowledge "done" (yellow) from the deck or let it fall back to green.
  - Single-profile export/import (one file with its images).
  - GUI: drag keys on the grid to move them (drop on another key swaps the two),
    keeping actions, toggles and live ids with the tile.

## 9. Non-goals (v1)

- Stream Deck `+` / Pedal LCD strips, encoders, touchpoints (opendeck does these;
  our `Kind` enum reserves the variants).
- Plugins / property-inspector compatibility with Elgato's ecosystem.
- Profiles that auto-switch on app focus (post-MVP; the `application_watcher` in
  opendeck is the reference).
- In-app account/auth beyond bearer tokens; mTLS.
- Multi-device (code keeps `Vec<Device>` so it's additive).

## 10. Decisions & open questions for Nick

1. ~~GUI toolkit~~ — **resolved: iced** (Nick).
2. **Pure Rust strictness**: confirmed — own protocol on `nusb`/`hid`, with the
   documented hidapi fallback only if M0 forces it.
3. ~~Which deck~~: **resolved: Stream Deck MK.2 (`0fd9:00a5`)** on Nick's Windows
   workstation (2026-12-04). M0 runs there, so Windows is the first platform
   proven rather than Linux.
4. **Port** for the LAN API: 20520 (moved from 60520, 2026-12-05).
5. **LAN TLS**: **resolved — plain HTTP + bearer token on the house LAN for v1**
   (Nick, 2025-12); rustls/self-signed post-MVP. Token scopes + rate limits are
   the mitigation; the invariant in §1 keeps blast radius to tile spam.
6. **Mode**: REAL, org `evulnet`, repo `rustdeck` (Nick, 2025-12). **Visibility:
   resolved: public** (Nick confirmed 2026-12-04). Never commit host details,
   keys or device serials.
7. Command actions run as the daemon user with its env — acceptable for v1
   (no sandboxing), documented in GUI next to the command editor.
