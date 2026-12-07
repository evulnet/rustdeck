# rustdeck — Rust daemon + GUI for Elgato Stream Deck

**Status: M0–M7 done, 1.0.0-rc1 tagged (2026-12-06; REAL mode; commit straight
to `main` until the v1.0.0 tag, then branch + PR).** Still open from M6: a
Linux/macOS hardware pass, XL/Mini on real hardware, and the first winget
release (the tag, publishing and the winget PR are Nick's). This
document is the build plan; keep it current as decisions change, and mirror
durable decisions into AGENTS.md.

Reference implementation studied: <https://github.com/nekename/opendeck> (GPLv3,
Tauri/TypeScript frontend + Rust `src-tauri`). We use it **as a protocol reference
only** — no code is copied (its GPL would infect us; our code is original). Its
hardware layer is the `elgato-streamdeck` crate (Botspot), which we consult for
report layouts but do not link against (see "Pure Rust" below).

---

## 1. What we are building

A cross-platform (Windows / Linux / macOS) **pure-Rust** system with three core
binaries, plus a Windows tray host and an example client:

| Binary          | Role |
|-----------------|------|
| `streamdeckd`   | Daemon. Sole owner of the USB devices. Renders tiles, receives authenticated network updates, executes press actions. |
| `streamdeck-ui` | Desktop GUI. Edit profiles: assign images (crop/scale), configure live tiles and their rules, configure press actions, manage tokens, decks and settings. |
| `streamdeck-cli`| Client: `push-tile` and `remote-status` for scripts on other machines (NAS cron posts disk space, backup scripts post status, etc.), plus local config commands (tokens, profiles, decks, assets, backup, LAN, idle, autostart). |
| `rustdeck-tray` | Windows only: hosts the daemon in the notification area. |
| `rustdeck-herdr`| Example LAN client: herdr agent status on a key. |

### Tile model (v1)

Every key on the grid is one of two kinds:

1. **Visual tile** — a square image from disk, fit into the key with a mode:
   `cover` (scale + center crop), `contain` (letterbox on bg color), `stretch`.
   Plus optional text label overlay (text, size, color, position).
2. **Live tile** — rendered from state pushed to the daemon over the network.
   State payload (JSON) may contain any of:
   - `image`: base64 PNG/JPEG/GIF (first frame), fitted with cover
   - `title` / `lines[]`: text with colors
   - `value`: a number or short string that the tile's **rules** match on
     (equals / regex / number range, first match wins) to pick background,
     text colour, title and a tinted icon
   - `progress`: 0.0–1.0 → progress bar
   - `bg`, `fg`: colors
   A live tile also has a resting look (icon, background) and can grey out
   when pushes stop (`stale_after_secs`).
   Examples: disk free on a NAS, backup status, herdr agent status.

Both kinds also carry a **press action** (orthogonal to kind):

- `command`: run a local program — `argv: [..]` array, no shell by default
  (opt-in `shell: true` per action), cwd + env passthrough, timeout, kill-on-exit.
- `http`: GET/POST (and PUT/DELETE) to a URL with configurable headers and body;
  body may interpolate `{{tile.*}}` values from the tile's current state.
- Built-ins: `page` (show another profile on this deck), `back`, `brightness`
  (step), `open` (URL or file with the OS default app, no shell).

A key may also have a `long_press` action, and a visual key may be a toggle
(a second state with its own look and action). Presses have a per-key cooldown.

### Hard invariant (security)

**Network clients can only update tile *state*. They can never trigger local
commands, HTTP actions, or config changes.** Press actions execute only on a
physical button press. This is the whole threat model for exposing the daemon to
the LAN. Tokens gate state pushes; a leaked token can at worst spam your tiles.

---

## 2. Hardware layer

### Facts (verified against opendeck + the `elgato-streamdeck` 0.14 crate source)

- Elgato USB VID `0x0fd9`. The PID table we use (MK.2, XL, Mini) is in
  [docs/protocol-models.md](docs/protocol-models.md); our MK.2 reports `0x00a5`.
  The model is detected from the PID table and the product string. The `+` and
  Pedal (LCD strips, encoders) are out of scope for v1 — see Non-goals.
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
  uaccess only works before `73-seat-late.rules`. Unproven on a real deck. Install
  steps are in docs/install.md.
- **Windows**: the deck enumerates under the inbox `HidUsb` driver (observed
  2026-12-04 on an MK.2 `0fd9:00a5`). `nusb` would need the driver rebound to
  WinUSB (Zadig/`wdi-simple`), which locks out Elgato's app and is invasive for
  users. M0 confirmed it: `async-hid` talks to the HID class driver, so no
  rebinding is needed.
- **macOS**: IOKit HID, no special permissions for unsigned local apps.

---

## 3. Workspace layout

```
Cargo.toml              # workspace
crates/
  sd-proto/             # serde types shared by all binaries: Profile, Tile, Action,
                        # Rule, TileState, settings, IPC + LAN API payloads, token types
  sd-config/            # profile load/save (TOML), schema migration, settings, atomic
                        # writes, asset store (content-addressed), tokens, IPC endpoint,
                        # backup zip, autostart entries
  sd-render/            # image fit/crop (cover/contain/stretch), text (ab_glyph),
                        # progress bar, rules/tint, GIF, SVG (resvg), built-in icons,
                        # device-format encode (JPEG / BMP), golden image tests
  sd-hw/                # transport trait + async-hid impl + report encoder/decoder,
                        # device Kind detection, MockTransport for tests
  sd-daemon/            # streamdeckd: one device thread per deck, tokio runtime,
                        # axum HTTP API (LAN) + localhost IPC (GUI/CLI), press actions
  sd-client/            # small LAN API client (no device or image code)
  sd-gui/               # streamdeck-ui: iced app
  sd-cli/               # streamdeck-cli
  rustdeck-tray/        # Windows tray app hosting the daemon
  rustdeck-herdr/       # herdr bridge (example LAN client)
integrations/           # herdr plugin; template brief for other projects
udev/70-streamdeck.rules
docs/                   # protocol notes, install guide, example profile
packaging/winget/       # winget manifest templates
```

### Storage (house-style: boring, inspectable)

Linux paths shown; Windows uses `%APPDATA%\rustdeck` (config) and
`%LOCALAPPDATA%\rustdeck` (data), macOS `~/Library/Application Support/rustdeck/`.
`RUSTDECK_HOME` / `--home` puts everything under one directory.

- `~/.config/rustdeck/profiles/*.toml` — human-editable profiles (one file each).
- `~/.config/rustdeck/settings.toml` — daemon settings: LAN listener and allow
  list, idle dimming, known decks (name, profile, model).
- `~/.config/rustdeck/tokens.json` — token **hashes** only (SHA-256 of the
  32-byte random token), with label + scopes; plaintext token shown once at creation.
- `~/.local/share/rustdeck/assets/<sha256>.<ext>` — content-addressed image assets.
- `~/.local/share/rustdeck/live-state.json` — last live states and toggle states,
  restored after a restart.
- `~/.local/share/rustdeck/backups/` — automatic pre-restore backups.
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
   - `GET /api/v1/tiles` — the live tile ids on a key, with their key index,
     that the token may push to (read-only, token-gated).
   - `GET /api/v1/status` — version, device connected?, key count, uptime (no
     secrets, no token).
   - **Bind `127.0.0.1` by default.** LAN bind requires explicit config
     (`[lan] listen = "0.0.0.0:20520"`) — house rule: widening a bind address is asked-first.
   - `lan.allow` (IPs / CIDR ranges) is checked before the token; loopback is
     always allowed.
2. **Local IPC** (Unix socket in a 0700 runtime dir on Linux/macOS; on Windows
   loopback TCP on an ephemeral port, with a key file `<runtime>/ipc.json` the
   client must present): full config CRUD, token management, profile switch,
   brightness, decks, backup/restore, simulated pushes, "Test action". GUI and
   CLI use this. Never on a LAN-reachable address.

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
  tiles** → key-sized image (72 px MK.2, 96 px XL, 80 px Mini) → device format
  (JPEG rotated 180° for MK.2/XL, transposed BMP for Mini) → HID write. A
  content-hash cache skips keys whose frame didn't change. Full-grid refresh ~50 ms budget.
- Fit: `image` crate — `resize` with `Lanczos3` + center crop for cover; contain
  composites onto bg. All crop math lives in `sd-render` with unit tests.
- Text: `ab_glyph` with a bundled TTF (Liberation Sans Bold); label overlay on visual
  tiles, full text layout for live tiles. No system font dependency (pure-Rust +
  reproducible rendering).
- Device-format encoding (MK.2/XL: rotate 180° + JPEG; Mini: transpose + BMP) is a pure function in
  `sd-render`. `sd-hw` takes the encoded bytes and only frames them into reports
  (golden byte tests live in `sd-hw::codec`).

## 6. GUI (iced)

**iced 0.14** (pure Rust, wgpu-backed) — **chosen by Nick, 2025-12**. Rejected:
slint (GPLv3/commercial license, DSL friction for the custom crop widget) and
egui (tool-UI look; fine but we want the more polished app). Accepted costs:
iced's minor-version API churn (pin the version; upgrade deliberately) and
writing the crop/pan widget against the `Widget` trait. If iced becomes a
blocker, escalate before rewriting the GUI in anything.

Screens (a deck picker sits at the top of the window):
1. **Keys** — visual mock of the device (per-model geometry) with live previews,
   plus the profile's press feedback, cooldown and long-press time. Click a key →
   right-hand inspector. Drop an image file onto a key → crop/scale dialog
   (pan+zoom rectangle over the source image, live key preview).
2. **Inspector** — kind (visual/live), image (file or icon library), fit mode,
   label, press feedback; for live tiles the tile id, resting look, stale time
   and rules editor; press, long-press and toggle actions (command argv editor;
   HTTP method/url/headers/body with `{{var}}` hints; built-ins), and a "Test
   action" button (runs it once, shows stdout/exit or HTTP response). The
   preview draws unapplied edits.
3. **Live tiles** — a "simulate push" box (posts a sample state so you can see
   the render without another machine) and Incoming: every id pushed, by which
   token, and "Put on key…".
4. **Tokens** — create/revoke, label, scopes, last-used time.
5. **Settings** — brightness, profiles (create/switch/delete), decks (name,
   forget), idle dimming, LAN API (enable, listen address, allow list), backup
   and restore.

The GUI never talks to the device; everything round-trips through local IPC so
what you see is what the daemon has.

## 7. Testing strategy

- `sd-hw`: golden-byte tests for every report encoder (per model); MockTransport
  implements the transport trait for daemon tests. **Hardware tests behind
  `STREAMDECK_HW_TEST=1`** — skipped by default, run manually with a deck attached.
- `sd-render`: golden PNG tests (committed expected 72×72 outputs) for fit modes,
  text, progress, rotate+JPEG encode (decode back, compare within tolerance).
- `sd-daemon`: axum request tests (auth 401/403, rate limit 429, body cap),
  profile-diff → minimal-refresh logic via MockTransport.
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
  before/after M0 is hermetic via MockTransport).*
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
- **M3 — Daemon. DONE (2026-12-04).** Device task + MockTransport, local IPC, profile hot-apply (edits arrive over IPC), press →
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
  Before 1.0 (Nick, 2026-12-07): an Inno Setup installer (packaging/windows/rustdeck.iss,
  per user, start at sign-in, optional PATH; unsigned), which winget now uses; an exe
  icon and version info (winresource); the tray warns about Elgato's app and opens the
  window on first run and on a second launch.
- **Multi-deck (post-M6, 2026-12-05).** One thread per deck under a manager that rescans
  every 2 s (or at once when a deck is lost). Decks are keyed by hardware id (USB serial,
  else the OS path) in `settings.decks` {name, profile, model}; IPC `ForDeck{deck, request}`
  wraps any request, and old clients get the default (first attached) deck. Live states are
  shared across decks; brightness stays per profile. Press cooldown (`cooldown_ms`,
  profile default 250 ms, per-key override) enforced in the daemon's event loop.
  Hermetic tests with two mock decks; one real deck verified, two untested.
- **Also done (2026-12-05):** backup/restore
  (one zip), live-tile rules with SVG icons and tint, resting look, stale tiles
  and live states kept across restarts, the incoming-ids list, `lan.allow`,
  built-in actions (page, back, brightness, open), long press, toggle keys,
  idle dimming, a built-in icon set, the GUI colour picker and draft preview,
  `sd-client`, the herdr plugin install/connect flow, and
  `integrations/template`; then multi-step actions, the herdr "done" fade,
  single-profile export/import, and built-in sources (HTTP polling, clock, CPU,
  memory, disk). See CHANGELOG.md.
- **Built-in sources** (`[[sources]]` in settings, `sd-daemon/src/sources.rs`):
  the daemon feeds a live tile itself. They're configured over local IPC only
  (they make the daemon send requests, so a token holder mustn't be able to add
  one), and the LAN API answers 409 for a tile a source feeds, so the two never
  fight. Readings go through `push_live` like a LAN push, so rules, stale
  marking and the incoming list work unchanged. HTTP polls at most every 5 s,
  with a 10 s timeout and a 1 MiB reply cap.
- **Moving keys** (2026-12-05): drag a key onto another on the GUI grid
  (onto a used key: swap), or `streamdeck-cli profile move-key`. One IPC
  request (`MoveKey`), so the daemon moves a toggle key's current state with
  the tile. Not yet tried with a real mouse on Windows.
- **Next: M7, live data and looks** (agreed with Nick 2026-12-06). One kind
  of live tile, *data source + look*, replacing "pushed tiles render the
  sender's text; built-ins render their own". Decisions: looks live in a
  library and tiles can override parts; LAN pushers send values only (the
  deck owner picks the look); the first editor is an element list with live
  preview (a drag canvas maybe later). Steps:
  1. **Fields and looks** (done 2026-12-06). A state carries named `fields` (numbers or short
     strings) as well as `value`; built-in sources fill them (memory:
     `percent`, `used`, `total`, `free`; disk: `free_percent`, `free`,
     `total`; cpu: `percent`; clock: `time`, `date`), and a LAN push may send
     `fields` too (additive to the v1 API; title/lines/progress stay and are
     readable as fields). A **look** is a small layout: named `colors`, a
     background, and elements (text from a template such as
     `{used:.1} of {total:.0} GB`, a bar from a field and max, an icon), each
     with size, colour (a hex value or a named colour) and position. Built-in
     looks ship with the daemon (`big-number`, `meter`, `disk`, `clock`;
     the reserved name `classic` asks for today's layout); a tile names one and may override parts. Rules gain `field`
     (which value they test, default `value`) and `colors` (set named
     colours), so "memory yellow at 75 %, red at 95 %" is two rules setting
     `accent`. Looks are drawn in `sd-render` as pure functions with goldens.
  2. **One inspector** (done 2026-12-06). "Live data" with a Source picker (pushed over the
     LAN, URL, command, clock, CPU, memory, disk) configured in place; a Look
     section (pick a library look, Customize → element list, live preview with
     current or sample values); a Looks tab for the library (export/import
     `.toml`).
  3. **Command source** (done 2026-12-06): argv every N s, no shell unless asked, timeout,
     output cap, JSON or text extraction like HTTP. Local config only.
  4. **Remote system monitors** (`integrations/sysmon`, done 2026-12-06): small scripts for
     other machines (Linux shell over `/proc` and `df`, Windows PowerShell)
     that push the same field names the built-in CPU/memory/disk sources use,
     so the same looks and rules style them; run from cron, a systemd timer
     or Task Scheduler with a token scoped to `sys.<host>.*`.
  5. **Published schemas** (done 2026-12-06): JSON Schema for the push body and for looks in
     `docs/schema/`, generated from the `sd-proto` types with a test that the
     committed files match; the integration template points at them.
  6. **Thresholds and graphs** (done 2026-12-06): a look's `stops` change its
     named colours with a value (the built-in `meter` and `disk` go yellow,
     then red); a `graph` element charts a value's recent readings, from a
     history of the last 120 numbers per live tile that the daemon keeps in
     memory (not saved). Built-in look `graph`.
- **Before 1.0** (Nick, 2026-12-06): tidy-up and review of M7 (done: review
  fixes, app.rs split into modules), a drag canvas for the look editor (done:
  on the Looks tab's preview), profiles that switch on app focus (done:
  `[focus]` rules, the `sd-focus` crate; Windows and X11), opt-in TLS for the
  LAN API; then cut v1.0.
- **GPU sources** (Nick, 2026-12-07): `gpu` (busiest engine %, as Task
  Manager) and `gpu_memory`, in a new pure-Rust crate `sd-gpu`: PDH counters
  and DXGI on Windows (the `windows` crate, already in the tree via sysinfo),
  amdgpu sysfs or `nvidia-smi` on Linux, nothing on macOS yet.
- **Image slicing** (Nick, 2026-12-07, during the rc): a Slice image tab spreads
  one still picture over a rectangle of keys. Each key gets an ordinary
  `visual` tile with its own `crop` of the same asset (no new format, no
  daemon change); the math is `sd_render::slice_crop` / `slice_aspect`. The
  picture continues behind the gaps by default (gap 0.39 key widths, from
  Nick's MK.2 measurements: 3.6 mm bars, ~1 mm cap border, 16.3 mm caps), or
  is stitched edge to edge. Rectangles only, still images only (synced GIF
  slices would need a shared animation clock). Applying replaces the
  pictures and labels and keeps the keys' actions.

## 9. Non-goals (v1)

- Stream Deck `+` / Pedal LCD strips, encoders, touchpoints (opendeck does these;
  a new model means a new `Kind` variant).
- Plugins / property-inspector compatibility with Elgato's ecosystem.
- ~~Profiles that auto-switch on app focus~~ (done before 1.0, see above;
  opendeck's `application_watcher` was read for the approach: poll the
  focused window once a second, act on a change).
- In-app account/auth beyond bearer tokens; mTLS.

## 10. Decisions & open questions for Nick

1. ~~GUI toolkit~~ — **resolved: iced** (Nick).
2. **Pure Rust strictness**: confirmed — own protocol on `async-hid` (chosen at
   M0), with the documented hidapi fallback only if Nick signs off. `ring`
   (rustls, outbound HTTPS actions only) is the one accepted exception.
3. ~~Which deck~~: **resolved: Stream Deck MK.2 (`0fd9:00a5`)** on Nick's Windows
   workstation (2026-12-04). M0 runs there, so Windows is the first platform
   proven rather than Linux.
4. **Port** for the LAN API: 20520 (moved from 60520, 2026-12-05).
5. **LAN TLS**: **resolved — plain HTTP + bearer token on the house LAN for v1**
   (Nick, 2025-12); rustls/self-signed post-MVP. Token scopes + rate limits are
   the mitigation; the invariant in §1 keeps blast radius to tile spam.
   **Opt-in HTTPS done before 1.0** (Nick asked, 2026-12-06): `lan.tls`, rustls
   on ring in the daemon, a self-signed certificate (rcgen) made once and
   pinned by clients, or your own PEM files. One port: a TLS handshake gets
   TLS, plain HTTP only from loopback. The CLI and sd-client stay plain HTTP
   (pure Rust), so they push over loopback only while HTTPS is on.
6. **Mode**: REAL, org `evulnet`, repo `rustdeck` (Nick, 2025-12). **Visibility:
   resolved: public** (Nick confirmed 2026-12-04). Never commit host details,
   keys or device serials.
7. Command actions run as the daemon user with its env — acceptable for v1
   (no sandboxing), documented in GUI next to the command editor.
