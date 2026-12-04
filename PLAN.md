# rustdeck — Rust daemon + GUI for Elgato Stream Deck

**Status: PLAN (REAL mode — private GitHub repo, branch + PR).** No functionality
yet; crates are workspace placeholders. This document is the build plan; keep it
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

- Elgato USB VID `0x0fd9`. PIDs: Original `0x0060`, Mini `0x0063`, MK.2 `0x006c`,
  XL `0x006c` (distinguished by key count / endpoint layout), Pedal `0x0067`,
  `+` and `Pedal` have LCD strips (out of scope for v1 — see Non-goals).
- Transport is **HID report traffic**, 64-byte packets:
  - **Key state in**: input report id `0x01`; `byte[1]` = key index, `byte[2]` = 0/1 press.
  - **LED bitmap out**: output report id `0x02` (MK.2/XL) carrying a 72×72
    **RGB565** bitmap per key, byte-swapped; the **Original** additionally needs a
    4-byte header `05 33 00 00` before the bitmap and a different slot stride.
  - **Brightness**: report id `0x03`, value byte at offset 15 (MK.2/XL) / 18 (Original).
  - Image orientation differs per model (rotation metadata in `info::Kind`).
- opendeck's usage pattern (`src-tauri/src/elgato.rs`): decode base64 image →
  `image::load_from_memory` → `device.set_button_image(idx, img)`; LCD/touchpoint
  paths for the `+` family. Confirms the crate encapsulates all per-model quirks.

### Pure Rust decision

"Pure Rust" rules out linking `hidapi` (the `hidapi` crate builds bundled C via
`cc`). Two candidate transports, both pure Rust:

- **`nusb`** (1.0, pure-Rust cross-platform USB; Windows via WinUSB, Linux via
  raw-usb, macOS via IOKit) + our own HID report framing. Most "pure", most control.
- **`hid`** crate — pure-Rust HID on all three OSes, less plumbing for us.

We write our **own ~400-line protocol module** (`sd-hw`) either way; the report
layouts above are simple and fully documented by the reference. This also frees us
to add Ajazz/Mirabox support later (same trick `mirajazz` uses).

**M0 spike decides between `nusb` and `hid`** by proving: enumerate VID 0x0fd9,
read key events, write one full-grid bitmap, set brightness — on Linux at minimum,
code written to compile on all three.

> Fallback (explicitly authorized deviation if both transports misbehave):
> `elgato-streamdeck` + `hidapi`. It compiles bundled C — still no system deps,
> but not pure Rust. Decision recorded here if taken.

### OS plumbing

- **Linux**: ship `udev/99-streamdeck.rules`
  (`SUBSYSTEM=="usb", ATTRS{idVendor}=="0fd9", MODE="0666"`, or a `plugdev`-style
  group). Installer docs + `streamdeck-cli install-udev`.
- **Windows**: `nusb` uses WinUSB; a driver may need to be bound (Zadig or
  `wdi-simple`). Document; investigate `libusb-win32`-free path during M0.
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
                        # (ab_glyph), progress bar, RGB565 encode per model, golden
                        # image tests
  sd-hw/                # transport trait + nusb/hid impl + report encoder/decoder,
                        # device Kind detection, MockDevice for tests
  sd-daemon/            # streamdeckd: tokio runtime, device task, config watcher,
                        # axum HTTP API (LAN) + localhost IPC (GUI), scheduler
  sd-gui/               # streamdeck-ui: iced app
  sd-cli/               # streamdeck-cli
udev/99-streamdeck.rules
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
     (`listen = "0.0.0.0:60520"`) — house rule: widening a bind address is asked-first.
2. **Local IPC** (Unix socket on Linux/macOS; named pipe / localhost-TCP-with-
   ephemeral-key-file on Windows): full config CRUD, token management, profile
   switch, brightness, "flash a tile" preview. GUI uses only this. Never bound to TCP.

Token lifecycle: `streamdeck-cli token create --label nas-backup` → prints
`sd1_<64 hex>` once; stored hashed; revocable by label in GUI. Constant-time
compare. Tokens carry allowed tile-id patterns (scope), e.g. `nas.*`.

Default port **60520** (unassigned; confirm at implementation).

---

## 5. Rendering pipeline

- Source of truth: `Profile` + per-tile `TileState` (live tiles) in daemon memory.
- On change (config edit, state push, device (re)connect): re-render **only dirty
  tiles** → 72×72 RGB565 buffer → HID write. Full-grid refresh ~50 ms budget.
- Fit: `image` crate — `resize` with `Lanczos3` + center crop for cover; contain
  composites onto bg. All crop math lives in `sd-render` with unit tests.
- Text: `ab_glyph` with a bundled TTF (e.g. Inter subset); label overlay on visual
  tiles, full text layout for live tiles. No system font dependency (pure-Rust +
  reproducible rendering).
- RGB565 encoding (endianness + byte swap per model) is a pure function — golden
  byte-array tests against values captured from the reference crate during M0.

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
  text, progress, RGB565 round-trip.
- `sd-daemon`: axum request tests (auth 401/403, rate limit 429, body cap),
  profile-diff → minimal-refresh logic via MockDevice.
- `sd-config`: TOML round-trip, atomic write, schema-version migration test.
- `cargo fmt --check`, `clippy -D warnings` in `scripts/gate.sh` (already wired to
  the pre-push hook).

## 8. Milestones

- **M0 — Hardware spike (gated go/no-go).** `sd-hw` on real hardware: enumerate,
  key events, paint grid a test pattern, brightness. Decide `nusb` vs `hid`.
  Capture golden bytes for protocol tests. *The deck is not on the primary dev
  box — M0 runs on the machine that has it (repo is fully portable; everything
  before/after M0 is hermetic via MockDevice).*
- **M1 — Core types + config.** `sd-proto`, `sd-config` with tests; example profile TOML.
- **M2 — Rendering.** `sd-render` complete with golden tests; CLI `paint` subcommand
  (paints an image file on key N) as the first end-to-end proof.
- **M3 — Daemon.** Device task + MockDevice, local IPC, profile hot-reload, press →
  command/http actions.
- **M4 — Network API + CLI.** Tokens, state push, rate limits, `streamdeck-cli`
  (`token create`, `push-tile`, `status`). Test with curl from another box.
- **M5 — GUI.** Grid editor, crop dialog, inspector, simulate-push.
- **M6 — Polish.** udev rules + install docs, Windows/macOS pass (Nick-driven on
  those machines), tray icon / autostart, per-model geometry for Mini/XL.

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
3. **Which deck(s) do you own** (Original/MK.2/Mini/XL/+/Pedal)? M0 needs one on
   this Linux box; MK.2 assumed for golden tests until proven.
4. **Port 60520** for the LAN API — OK?
5. **LAN TLS**: **resolved — plain HTTP + bearer token on the house LAN for v1**
   (Nick, 2025-12); rustls/self-signed post-MVP. Token scopes + rate limits are
   the mitigation; the invariant in §1 keeps blast radius to tile spam.
6. **Mode**: REAL, org `evulnet`, repo `rustdeck` (Nick, 2025-12). Visibility:
   public vs private — Nick asked for a recommendation; assistant recommended
   public (generic OSS tool, secret-scanned); **explicit confirm still pending**.
   Default if unresolved: private.
7. Command actions run as the daemon user with its env — acceptable for v1
   (no sandboxing), documented in GUI next to the command editor.
