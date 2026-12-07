# Changelog

## Unreleased

## 1.0.3 (2026-12-07)

- **New: sleep.** After 2 hours without a key press (Settings → Idle → Sleep
  after; `streamdeck-cli idle --sleep-after SECS`, or `--never-sleep`) a deck's
  screen turns off and its animations pause. The first press only wakes it.
  Sleep is never sooner than dimming: the GUI offers only longer times, and the
  daemon rejects shorter ones. Note this is on by default, also for an upgraded
  install.

## 1.0.2 (2026-12-07)

- Fix: a disk source for a bare drive letter (`path = "f:"`) showed "no such
  disk" on Windows, which reads `f:` as the current folder on F rather than the
  drive. A bare drive (`f:`, `F:/`) now means its root, `F:\`.
- **New integrations:** `integrations/gpu/gpu.sh` pushes an NVIDIA machine's
  GPU load and memory with the same values and text as the built-in GPU
  sources. On boards that share the system's memory (DGX Spark / GB10), the
  memory is what the GPU's processes hold, out of the machine's.
  `integrations/vllm/vllm.sh` pushes a vLLM server's tokens per second (prompt
  too), requests running and waiting, and KV-cache use, from its `/metrics`;
  `llm.toml` is a look that graphs tok/s.

## 1.0.1 (2026-12-07)

- **Fix: an animated key glitching between frames.** When a deck's serial
  number read back differently on a later scan (empty or garbled, seen on
  Windows under heavy load), the daemon took it for a second deck and opened
  the same device again: two threads drew on one deck, and their animations
  fought. A device that's already open is now never opened again under
  another id (the log says when it's ignored).
- VRAM keys round the memory in use like the card's size: "16 GB of 16 GB",
  not "15.6 GB of 16 GB".
- GPU keys no longer flash "error" when a program starts using the GPU: on
  Windows the counter list can grow mid-read, which is now read again instead
  of failing.
- CPU, memory, disk and GPU keys keep their last value through one failed
  reading; an error shows if the next one fails too. Their failures (and
  recoveries) go to the daemon's log, since a meter key shows only "error".
- Install guide: moving a config kept with `--home` or `RUSTDECK_HOME` to the
  installed copy (which uses the standard folders, so it otherwise starts
  blank).
- winget description: says the installer starts rustdeck at sign-in, instead
  of telling you to tick Start at login yourself.

## 1.0.0 (2026-12-07)

- Quitting the daemon (or the tray) just as it starts now still resets the
  deck to its idle screen, instead of leaving the keys it had drawn.
- **Windows installer** (`rustdeck-X.Y.Z-windows-x64-setup.exe`, Inno Setup,
  `packaging/windows/rustdeck.iss`): per user with no admin prompt, a
  Start-menu entry, *Start rustdeck when I sign in* (ticked) and *Add
  streamdeck-cli to my PATH*, and an uninstaller that removes those again and
  keeps your config. It isn't code-signed, so SmartScreen may ask (More info →
  Run anyway). winget now installs with it; the zip is still in the release.
- The programs have an icon and version information (Explorer's Properties).
- The tray warns when Elgato's Stream Deck app is running (it would fight over
  the deck), and says so in its menu until it's quit.
- The first time rustdeck starts (no config yet), the tray opens the window.
  Starting the tray again while it runs (the Start-menu entry) opens the window
  instead of saying it's already running.

- **Image colour for icons** (fixes library icons showing black on black).
  Image keys, a toggle's second state, and live tiles (for their resting
  icon, and rule icons whose rule has no tint) take a `tint`; a transparent
  image's shape is filled with it. Picking a library icon sets it to white on
  a dark key or black on a light one; the inspector says when an image can't
  be seen on its background.
- Looks tab: **Duplicate** saves the look in the editor as `<name>-copy` and
  opens it, to customise a built-in without starting over.
- Memory, GPU memory and disk tiles also send `used_gb`, `total_gb` and
  `free_gb` as numbers (decimal GB; GiB for video memory), so a look can round
  sizes its own way: `{used_gb:.0}/{total_gb:.0} GB`. `sysmon.sh` and
  `sysmon.ps1` send them too.
- **GPU sources**: *GPU use* (`type = "gpu"`, `source add --gpu`) and *GPU
  memory use* (`type = "gpu_memory"`, `--gpu-memory`), with the meter look,
  titles GPU and VRAM. Windows reads the performance counters Task Manager
  uses (any vendor) and DXGI for the card's size; Linux reads amdgpu's sysfs
  files or runs `nvidia-smi`. With several cards, the one with the most video
  memory. The size shows as the card's (16 GB, not the 15.6 GB Windows
  reports); the percentage is of what's usable. New crate `sd-gpu` (`cargo run -p sd-gpu --example gpu` prints
  readings; `-- --diagnose` shows what the Windows counters see).
- **Slice one picture across several keys** (GUI → Slice image). Drag out a
  block of keys, choose a still image, and crop it with a box locked to the
  block's shape; each key gets its part as an ordinary image key with a
  crop. By default the picture continues behind the gaps (the strips under
  the bars between keys are hidden, so lines stay straight); untick that to
  stitch the slices edge to edge. The gap is adjustable; its default (0.39 of
  a key) is measured on an MK.2. Keys that had something keep their actions
  and are asked about first. Animated GIFs can't be sliced.
- The crop box takes any fixed shape, not only squares.
- Release workflow: the winget manifests accept a pre-release version
  (`1.0.0-rc1`), which had stopped the rc1 draft release.

## 1.0.0-rc1 (2026-12-06)

The first release: M0–M7 from [PLAN.md](PLAN.md). A daemon that owns the
deck, an iced GUI, a CLI, a Windows tray app, and a token-authenticated LAN
API for live tiles; looks (with thresholds and graphs), built-in sources
(CPU, memory, disk, clock, HTTP, commands), profiles by app, and opt-in
HTTPS.

Known limits (see AGENTS.md, *Unverified*):

- Proven on Windows 11 with a Stream Deck MK.2 only. Linux (hidraw + udev)
  and macOS are written for but never run on hardware; the XL and Mini are
  written from protocol notes. Two real decks at once are untested.
- Not yet tried with a real mouse: dragging keys on the grid and elements on
  the Looks preview. Command sources on Windows, and the focus watcher on a
  real desktop (Windows or X11), are untested.
- Switching profiles by app: Windows and Linux on X11 only (not Wayland or
  macOS).
- With HTTPS on, `streamdeck-cli push-tile` and `rustdeck-herdr` push over
  loopback only (they have no TLS); `sysmon.ps1` needs a certificate
  Windows trusts.

### Project

- PLAN.md (architecture, milestones M0–M6) and a Rust workspace. GUI toolkit:
  iced (Nick).
- Named rustdeck (repo evulnet/rustdeck; config in `~/.config/rustdeck`, data in
  `~/.local/share/rustdeck` on Linux).
- MIT LICENSE file.
- CI on Linux and Windows (fmt, clippy, tests).
- The GUI's app.rs (over 6,000 lines) split into modules under `app/`
  (inspector, Looks tab, settings tabs, replies, tests), with no change in
  behaviour.

### Hardware (`sd-hw`)

- M0 spike done on Windows 11 with a Stream Deck MK.2 (`0fd9:00a5`): an
  `async-hid` transport, report codec with golden tests, `Deck` driver,
  `MockTransport`, a hardware test tier (`STREAMDECK_HW_TEST=1`) and the
  `m0_spike` example. Notes in docs/protocol-mk2.md. PLAN.md §2 corrected: the
  MK.2 takes JPEG, not RGB565, and brightness is a feature report.
- Stream Deck XL (32 keys, 96 px JPEG) and Mini (6 keys, 80 px BMP, gen-1
  reports), not yet run on hardware; the daemon warns when one connects. Notes
  in docs/protocol-models.md.
- A serial number that reads back garbled (seen once on Windows: every other
  character junk) is read again on the next scans instead of registering the
  deck as a new one; after 5 scans (10 s) it's accepted as is.

### Config and rendering (`sd-proto`, `sd-config`, `sd-render`)

- M1: shared types, and storage for profiles (TOML), settings, the
  content-addressed asset store, hashed tokens and the IPC endpoint.
- M2: fit/crop, text, live-tile layout, and animated GIFs with a 300-frame /
  4 MB limit and loop trimming.
- Press feedback: keys dim, brighten, zoom out or zoom in while held (profile
  default `dim`, per-key override), shown on key-down from a pre-rendered
  variant. Animated keys keep playing through a press.
- SVG assets (resvg, no file or font loading).
- Built-in icon set: 42 simple, original SVG icons on transparent backgrounds.
- Tint: an icon with transparency is filled with the colour as a shape; an
  opaque image (photo, JPEG) gets the colour washed over the whole picture
  (keeping only light and dark used to turn dark images black).

### Daemon (`streamdeckd`)

- M3: device thread, minimal repaint, local IPC, press actions (command, HTTP).
- After the machine sleeps (a wall-clock gap over 5 s), reconnects to the deck
  and repaints everything.
- Refuses to start if another daemon already answers on the same config.
- Several decks: each is remembered by hardware id (USB serial, else the OS
  path) with its own profile and optional name. Unplugging one deck (or a whole
  dock) leaves the others running; each reconnects on its own. Older settings
  carry over: the first deck seen takes over the existing profile.
  `streamdeckd --list-decks`, and `--mock --mock-decks mk2,xl` (alias
  `--mock-model`).
- Press cooldown: presses within `cooldown_ms` of a key's last action are
  ignored (profile default 250 ms, per-key override, max one hour).
- Built-in actions: `page` (show another profile on this deck, keeping its
  brightness; remembered per deck for `back`), `back`, `brightness` (step,
  saved to the profile) and `open` (URL or file via the OS default app, one
  argument, no shell).
- Long press: a key can have a second action for holding it (`long_press`;
  hold time `long_press_ms` per profile, 200–5000 ms, default 500). Such a key
  runs its normal action on release, the long one once the hold time is reached.
- Toggle keys: a visual key with `[tiles.toggle]` has a second state (image,
  background, label, action). Each press runs the current state's action and
  flips it; the state is kept across restarts.
- Multi-step actions: `type = "sequence"` runs up to 16 steps in order (any
  action, plus `wait` up to 60 s each / 5 min in all), stopping at the first
  failure; no nested sequences. Test action shows each step.
- Idle dimming: `idle.dim_after_secs` (5 s to 24 h) and `idle.dim_to` (default
  10 %) dim every deck after that long without a key press; the next press only
  wakes it (runs nothing). Live pushes don't count as activity.
- Live-tile rules: pushers send a `value`; per-tile rules (equals, regex or
  number range; first match wins) set background, text colour, title and an
  icon with optional tint.
- Live tiles have a resting look (`icon`, `bg`), shown before the first push and
  when no rule changes it; a rule's tint recolours it. A live tile with nothing
  to show displays its id in grey instead of black.
- Stale live tiles: `stale_after_secs` (up to a week) greys a tile out when
  nothing has been pushed for that long. Live states are saved to
  `<data>/live-state.json` and restored after a restart, greyed out until the
  next push.
- Backup and restore: one zip (settings, profiles, the images they use,
  optional token hashes), validated strictly before anything is written, with
  an automatic `pre-restore-*.zip` safety backup (the newest 10 are kept).

- Built-in sources (`[[sources]]` in settings): the daemon feeds a live tile
  itself from an HTTP poll (JSON pointer or the whole reply; headers, line
  template, progress max; every ≥ 5 s), the clock (strftime), CPU, memory or
  a disk's free space. Readings are the tile's `value`, so rules apply; a
  failed fetch has value `"error"`. Local settings only.
- Looks (M7 step 1): a live tile can lay out its values with a look (named
  colours, background, text from templates such as `{percent:.0}%`, bars,
  icons; positions in percent of the key). Built-in looks `meter`, `disk`,
  `clock` and `big-number`, plus `<config>/looks/*.toml`; a tile names one
  and overrides parts (`look = { name = "meter", colors = {…} }`). Tiles fed
  by a built-in source use its look by default (bigger, readable numbers);
  other tiles keep the classic layout. Rules can test any value (`field`)
  and set named colours (`colors`), e.g. memory's accent yellow at 75 % and
  red at 95 %.
- Looks over IPC (`ListLooks`, `PutLook`, `DeleteLook`) and a tile's full
  live state (`GetLiveState`), for the GUI's look editor. Saving or deleting
  a look repaints the keys that use it. Backups (format 2) carry the look
  library, and a profile export carries the looks it names; importing one
  adds only the looks you don't already have.
- GUI (M7 step 2): a live key's inspector has one **Data** section, where
  *Comes from* picks pushed-by-another-machine or a built-in source (URL,
  clock, CPU, memory, disk) and configures it in place; Apply saves the
  source and the key together. A **Look** section picks a library look
  (*Automatic*: the source's; *Classic*: the old layout), overrides its named
  colours, edits this key's own elements (text, bar, icon) and saves the
  result as a library look; the preview draws the tile's current values.
  Rules name the value they test and set look colours. A new **Looks** tab
  edits the library with sample values, and imports and exports `.toml`.
  Settings → Sources is now a list (go to the key, put it on a key, remove).
  "Live (network state)" is now "Live data". A tile can ask for the classic
  layout by the reserved look name `classic`.
- Command sources (M7 step 3): `source add TILE --command "prog args"`
  (or the inspector's *Run a command*) runs a program every N seconds (default
  60, at least 2) and reads its output like an HTTP reply: the JSON at
  `--value`, or the first line. No shell unless `--shell`; killed after
  `--timeout` (default 10 s, at most 60); 64 KiB of output; no console window
  on Windows. A non-zero exit shows `"error"` and the first stderr line.
  Local config only, like every source. The first line of a non-JSON HTTP
  reply is now a number when it reads as one.
- `integrations/sysmon` (M7 step 4): `sysmon.sh` (Linux) and `sysmon.ps1`
  (Windows) push another machine's CPU, memory and disk use as
  `sys.<host>.cpu|mem|disk`, with the same fields, lines and titles as the
  built-in sources, so the `meter` and `disk` looks and the same rules fit.
  Cron, systemd timer and Task Scheduler recipes in its README. The shell
  script is tested against a real daemon; the PowerShell one's readings were
  checked on Windows 11 (which caught an integer overflow with 64 GB of RAM).
- Published JSON Schemas (M7 step 5): `docs/schema/push.schema.json` (the
  LAN push body) and `docs/schema/look.schema.json` (a look), generated from
  the `sd-proto` types (`schema` feature, schemars) with limits and
  descriptions; a test fails while the committed files are stale, and checks
  the integration template's example push. The template links the push
  schema.
- Look thresholds (`stops`): a look's named colours can change with a value
  for every key using it, edited in the Looks tab's Thresholds section. The
  built-in `meter` now turns `accent` yellow from 75 % and red from 90 %;
  `disk` from 80 % and 90 % used. A key's rules still apply after them. Dev
  hook `RUSTDECK_UI_LOOK` opens a look on the Looks tab.
- The inspector splits *Open* into *Open a URL* and *Open a file or folder*,
  with a file and folder picker (still one `open` action in TOML). A file
  path must be a full path.
- Opt-in HTTPS for the LAN API (`lan.tls`; `streamdeck-cli lan --tls on`,
  GUI: Settings → LAN API → HTTPS): a self-signed certificate made once in
  `<config>/tls/` and pinned by clients (the pin, `sha256//…`, is in the
  status, the GUI and `streamdeck-cli lan`), or your own PEM files
  (`--tls-cert`/`--tls-key`). Same port; plain HTTP is still answered from
  loopback only. `sysmon.sh` takes `RUSTDECK_PIN`.
- Switching profiles by app (`[focus]` in settings): rules from the focused
  app's program name to a profile, per deck or for all, and a fallback.
  The daemon checks once a second (new crate `sd-focus`: Win32 on Windows,
  X11 via x11rb on Linux; not Wayland or macOS yet) and switches only when
  the focused app changes. GUI: Settings → Switch profiles by app (with the
  apps focused lately); CLI: `streamdeck-cli focus`; IPC: `GetFocus`,
  `SimulateFocus`.
- Looks tab: drag elements on the preview to move them (the grabbed one is
  outlined, and marked in the element list); an icon moves both ways, a
  text's side sets its alignment. Not yet tried with a real mouse.
- Graphs: a look element `graph` draws a small area chart of a value's
  recent readings (newest on the right; a fixed or automatic range; 2–120
  readings). The daemon keeps the last 120 numbers of each live tile's
  `value` and numeric fields, in memory only, so a graph starts empty after
  a restart. New built-in look `graph` (title, percent, graph, with the
  meter's thresholds). `GetLiveState` over IPC returns the history too. The
  GUI previews a graph with the tile's own readings once it has some, else
  made-up ones.
- Fixes from a review of M7:
  - Restoring a backup with command sources lists them and needs consent
    (GUI: shown in the restore panel; CLI: the prompt, or `--allow-commands`
    with `--yes`); the daemon refuses otherwise, before the safety backup.
  - A command source's timeout kills what its shell started too (Unix
    process group); output past the cap is drained instead of blocking the
    program until the timeout.
  - Command lines keep backslashes inside quotes (`"C:\Program Files\x.exe"`);
    only `\"` and `\\` are escapes. `cmd /C` gets a shell line as typed.
  - A key naming a look that no longer exists shows the classic layout, not
    a blank key.
  - The inspector saves a source change before the profile, and counts it
    as saved only when the daemon took it; it no longer removes a source
    because this key stopped showing its id (other profiles may), and typing
    an id no longer copies the source of an id typed on the way (`nas` while
    typing `nas.disk`).
  - Save as look switches the key to the new look only once it's saved, and
    leaves the Looks tab's editor alone.
  - A profile export carries a customised default look (`meter.toml`, …) a
    key uses through its source.
  - `sysmon.ps1 -Every` keeps going after a failed reading.
- Live states carry named `fields`; built-in sources fill them (memory
  `percent`/`used`/`total`/`free`/`detail`, disk, CPU, clock), and an HTTP
  source maps more by JSON pointer (`--field name=/ptr`).
- Profile export/import: one profile and its images in a zip. Imports never
  overwrite unless asked (a taken name gets `-2`); restoring an export as a
  backup is refused.
### LAN API

- M4: `POST /api/v1/tiles/{id}/state`, `GET /api/v1/tiles`,
  `GET /api/v1/status`, with tokens, scopes and per-tile rate limits.
- Authenticates and checks Content-Length before reading a state body.
- Default port is 20520 (was 60520, inside the OS ephemeral port ranges).
  Saved settings keep whatever they say. The listener retries every 2 s if its
  port is taken.
- Allow list: `lan.allow` (addresses or CIDR ranges), checked before the token;
  loopback is always allowed.
- A push to a tile a built-in source feeds is refused with `409`.
- A push may carry `fields` (≤ 16 named numbers or short strings) for the
  deck owner's look and rules. Additive: old pushes are unchanged.

### GUI (`streamdeck-ui`)

- M5 (iced 0.14): key grid with live previews, inspector, custom crop/pan
  widget, GIF trim prompt, live-tile simulator, tokens, brightness, LAN
  settings, profiles.
- An image dropped on a key goes on that key (Windows: the key under the cursor
  lights up while dragging; elsewhere the GUI asks which key).
- Animated previews in the grid and inspector; the trim prompt plays the
  suggested loop and shows its seam; the crop dialog's preview plays a GIF with
  the crop applied.
- Release builds on Windows don't open a console window.
- One window per config: launching it again brings the open one to the front
  (Windows) or says it's already open.
- Deck picker at the top; Settings → Decks to name and forget decks.
- Built-in actions in a shared action editor used by every action slot;
  inspector → Long press and Toggle key; Keys → Cooldown and Long press.
- "Several actions in order" editor, one line per step (steps with extra
  settings, e.g. HTTP headers, are kept and shown read-only).
- Settings → Profiles → Export… / Import….
- Settings → Sources: list, edit, remove and add built-in sources; a live
  tile's inspector says when a source feeds it.
- Drag a key onto another on the grid to move it (onto a used key: swap).
  The tile keeps its actions, toggle state and live id; unapplied edits are
  asked about first.
- Settings → Idle, Settings → LAN API → Allow from, Settings → Backup.
- Rules editor with a test box and labelled Background / Text colour / Title /
  Icon / Icon tint fields; the text-colour picker previews on a sample title.
  A tint that can't show as a flat colour (no icon, or an opaque icon,
  especially a mostly dark one) is flagged.
- "Icon library…" for a key's image, a live tile's resting icon and rule icons.
  "Grey out after" for stale tiles.
- Live tiles → Incoming lists every id pushed (on a key or not) with when, which
  token, which key, and whether it's stale; "Put on key…" places one on an
  empty key.
- Inspector draws the form as you edit (icons, colours, rules, labels), marked
  "Not applied yet" with Apply / Discard; live tiles get "Preview a value".
  Fields are grouped in boxed sections (Data, Resting look, Rules, Label, On
  press); the tile id offers a list of incoming ids.
- Closing the window, clicking another key, dropping an image on a key, or
  switching deck or profile with unapplied changes asks first: Apply and carry
  on, Discard changes, or Keep editing. Clicking the key being edited no longer
  resets its form.
- Colour picker: a swatch button by every colour field opens a hue/saturation
  picker with swatches and a hex box, previewing the key now and with the new
  colour, rendered the way the deck draws it.
- Status messages sit in a bar at the bottom and clear after 10 s (progress
  messages stay until done).
- The Settings and Tokens pages scroll; before, anything below the window
  (Sources, Backup, Profiles) was cut off.
- Dev hooks for headless screenshots: `RUSTDECK_UI_SCREENSHOT`, `_TAB`, `_KEY`,
  `_IMAGE`, `_PICKER`, `_ICONS`, `_SIZE`.

### CLI (`streamdeck-cli`)

- `paint` and `reset` (direct to the device), `brightness` (through the daemon
  when it runs, else direct), `gif check|trim` (files only). `status`, `token`,
  `asset`, `profile` over local IPC; `push-tile` and `remote-status` over the
  LAN API.
- `push-tile --value`.
- `backup [--no-tokens]` and `restore`.
- `autostart enable|disable|status`: per-user login entry (Windows Run key,
  systemd user unit, macOS LaunchAgent).
- `decks list|rename|forget`, and a global `--deck` / `RUSTDECK_DECK`.
  `decks forget --unplugged` forgets every deck that isn't attached.
- `asset icons` and `asset add --icon <name>`.
- `live`: every live id pushed or shown, with when, which token, which keys,
  and stale marks.
- `idle --after N --to P | --off`.
- `profile delete|export|import` (`--as`, `--replace`), and
  `profile move-key FROM TO [--profile]`.
- `source list|add|remove` (`--http URL` / `--clock` / `--cpu` / `--memory` /
  `--disk [PATH]`, with `--value`, `--header`, `--line`, `--max`, `--time`,
  `--date`, `--title`, `--every`).
- `lan --listen … --allow … | --allow-any | --enable | --disable`.
- `token list` shows creation and last-use times as "5m ago". Creating a token
  (CLI and GUI) shows the URL other machines should use.

### Integrations

- `sd-client`: a small LAN API client crate (no device or image code), used by
  the CLI's `push-tile` and the herdr bridge.
- herdr bridge (`rustdeck-herdr` + `integrations/herdr`): pushes a `value`, and
  `setup --key` writes matching colour rules.
- herdr plugin installs from GitHub
  (`herdr plugin install evulnet/rustdeck/integrations/herdr`); its "rustdeck:
  connect" action asks for URL, token, title and tile id, test-pushes, saves and
  starts the bridge. A startup hook and an agent-status event hook keep the
  bridge running. `rustdeck-herdr connect` / `restart`; `setup` test-pushes. The
  bridge calls herdr via `HERDR_BIN_PATH`.
- herdr: each bridge titles its key with its host name (`name` in the config,
  `setup --name`), and `connect` suggests a tile id per machine
  (`herdr.<host>`).
- herdr: an unattended "done" (yellow) turns back to green after
  `done_fades_after_secs` (default 600; 0 = never; `setup --done-fades-after`).
  A new finish in the same pane is yellow again. When each "done" was first
  seen is saved (`<data>/herdr-done-ages.json`), so a restarted bridge doesn't
  show an old finish as new for another 10 minutes.
- herdr plugin build finds cargo in `~/.cargo/bin` (herdr's server runs with a
  bare PATH). When Rust or a C linker is missing it prints the install commands
  for that OS (apt, dnf, pacman, zypper, apk, macOS, winget).
- `integrations/template`: an agent-facing brief (`AGENTS.md`: API contract,
  rules, steps, checklist) for building a rustdeck integration into another
  project, with `curl` and Python pushers and `fake_rustdeck.py`, a stdlib
  stand-in daemon that checks pushes like the real one.

### Platform and packaging

- Linux: `udev/70-streamdeck.rules` (hidraw, uaccess).
- `rustdeck-tray` (Windows): hosts the daemon in the notification area with a
  status line, Open rustdeck, Start at login, Open log and Quit; logs to
  `<data>/logs/streamdeckd.log`.
- Install guide: docs/install.md.
- Release workflow: a `vX.Y.Z` tag builds a static-CRT Windows zip and opens a
  draft release with filled winget manifests; manual runs are dry runs.
  Templates and steps in packaging/winget/.
