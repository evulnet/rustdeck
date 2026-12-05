# Changelog

## Unreleased
- Plan stage: PLAN.md (architecture, milestones M0–M6), house scaffold,
  Rust workspace with placeholder crates (sd-proto/config/render/hw/daemon/gui/cli).
  GUI toolkit decided: iced (Nick). No functionality yet.
- Renamed project rustdeck (repo evulnet/rustdeck; config dirs ~/.config/rustdeck, ~/.local/share/rustdeck).
- M0 hardware spike done (Windows 11, Stream Deck MK.2 `0fd9:00a5`): `sd-hw` with
  an `async-hid` transport, report codec and golden tests, `Deck` driver,
  `MockTransport`, a hardware test tier and the `m0_spike` example. MK.2 protocol
  notes are in docs/protocol-mk2.md. PLAN.md §2 corrected (JPEG not RGB565;
  brightness is a feature report). Brightness control is on the roadmap for M2/M3/M5.
- M1: sd-proto types + sd-config storage (profiles, settings, assets, hashed tokens, IPC endpoint).
- M2: sd-render (fit/crop, text, live layout, animated GIFs with a 300-frame / 4 MB limit and loop trimming); CLI paint/brightness/gif.
- M3+M4: streamdeckd (device thread, minimal repaint, IPC, LAN state API with tokens/scopes/rate limits), full CLI.
- herdr example client (rustdeck-herdr + plugin manifest).
- M5: streamdeck-ui (iced 0.14): key grid with live previews, inspector, custom crop/pan widget, GIF trim prompt, live-tile simulator, tokens, brightness, LAN settings, profiles.
- Press feedback: keys dim, brighten, zoom out or zoom in while held (profile default `dim`, per-key override); shown on key-down from a pre-rendered variant.
- GUI: an image dropped on a key goes on that key (Windows: the key under the cursor lights up while dragging; elsewhere the GUI asks which key).
- LAN API: authenticate and check Content-Length before reading a state body.
- Animated keys keep playing through a press (the pressed variant resumes at the same frame).
- GUI: animated previews in the grid and inspector, the trim prompt plays the suggested loop and shows its seam, and the crop dialog's key preview plays a GIF with the crop applied.
- Daemon: after the machine sleeps (a >5 s wall-clock gap), reconnect to the deck and repaint everything.
- Live-tile rules: pushers send a `value`; per-tile rules (equals / regex / number range, first match wins) set bg, text colour, title and an icon with optional tint. SVG assets (resvg, no file or font loading). GUI rules editor with a test box; `push-tile --value`; the herdr bridge now pushes a value and `setup` writes the colour rules.
- MIT LICENSE file.
- Backup/restore: one zip (settings, profiles, used images, optional token hashes) via `streamdeck-cli backup|restore` or GUI Settings; strict validation and an automatic pre-restore safety backup.
- Stream Deck XL (32 keys, 96 px JPEG) and Mini (6 keys, 80 px BMP, gen-1 reports) support, not yet run on hardware: the daemon warns when one connects. `streamdeckd --mock --mock-model xl|mini`. Notes in docs/protocol-models.md.
- Linux: udev/70-streamdeck.rules (hidraw, uaccess).
- LAN listener retries every 2 s if its port is taken (60520 is inside the OS ephemeral ranges).
- Default LAN port is now 20520 (was 60520, which sits inside the OS ephemeral port ranges). Saved settings keep whatever they say.
- `rustdeck-tray` (Windows): hosts the daemon in the notification area with a status line, Open rustdeck, Start at login, Open log and Quit; logs to `<data>/logs/streamdeckd.log`.
- `streamdeck-cli autostart enable|disable|status`: per-user login entry (Windows Run key, systemd user unit, macOS LaunchAgent).
- streamdeckd refuses to start if another daemon already answers on the same config.
- Release GUI builds on Windows no longer open a console window. Install guide: docs/install.md.
- CI on Linux and Windows (fmt, clippy, tests). Release workflow: a `vX.Y.Z` tag builds a static-CRT Windows zip and opens a draft release with filled winget manifests; manual runs are dry runs. Templates and steps in packaging/winget/.
- GUI: only one window per config; launching it again brings the open one to the front.
- Several decks: each is remembered by hardware id (USB serial) with its own profile and optional name. GUI deck picker and Settings → Decks; `streamdeck-cli decks list|rename|forget` and a global `--deck` / `RUSTDECK_DECK`; `streamdeckd --list-decks` and `--mock --mock-decks mk2,xl`. Unplugging one deck (or a whole dock) leaves the others running; each reconnects on its own. Older settings carry over: the first deck seen takes over the existing profile.
- Press cooldown: presses within `cooldown_ms` of a key's last action are ignored (profile default 250 ms, per-key override, max one hour).
- Built-in actions: `page` (show another profile on this deck as a page, keeping its brightness; remembered per deck for `back`), `back`, `brightness` (step, saved to the profile) and `open` (URL or file via the OS default app, one argument, no shell). GUI action editor refactored so every action slot shares it.
- Long press: a key can have a second action for holding it (`long_press`; hold time `long_press_ms` per profile, default 500 ms). Such a key runs its normal action on release, the long one once the hold time is reached. GUI: inspector → Long press, Keys → Long press time.
- Multi-step actions: `type = "sequence"` runs up to 16 steps in order (any action, plus `wait` up to 60 s each / 5 min in all), stopping at the first failure; Test action shows each step. GUI: "Several actions in order" with one line per step (steps with extra settings, e.g. HTTP headers, are kept and shown read-only).
- herdr: an unattended "done" (yellow) turns back to green after `done_fades_after_secs` (default 600; 0 = never; `setup --done-fades-after`). A new finish in the same pane is yellow again.
- Profile export/import: one profile and its images in a zip (`streamdeck-cli profile export|import`, `--as`, `--replace`; GUI Settings → Profiles → Export… / Import…). Imports never overwrite unless asked (a taken name gets `-2`); restoring an export as a backup is refused. `streamdeck-cli profile delete`.
- herdr: each bridge titles its key with its machine's host name (`name` in the config, `setup --name`), and `connect` suggests a tile id per machine (`herdr.<host>`), so several herdrs on one deck are told apart.
- herdr plugin build finds cargo in `~/.cargo/bin` (herdr's server runs with a bare PATH, so `herdr plugin install` failed with "No such file or directory"). When Rust or a C linker is missing it prints the exact install commands for that OS (apt, dnf, pacman, zypper, apk, macOS, winget).
- `integrations/template`: an agent-facing brief (`AGENTS.md`: API contract, rules, steps, checklist) for building a rustdeck integration into another project, with `curl` and Python pushers and `fake_rustdeck.py`, a stdlib stand-in daemon that validates pushes like the real one.
- herdr plugin installs from GitHub (`herdr plugin install evulnet/rustdeck/integrations/herdr`); its "rustdeck: connect" action asks for the deck's URL, token and tile id, test-pushes, saves and starts the bridge. Startup hook plus an agent-status event hook keep the bridge running. `rustdeck-herdr connect` / `restart`; `setup` test-pushes. The bridge now builds without the device/image code (new small `sd-client` crate) and calls herdr via `HERDR_BIN_PATH`. Creating a token (CLI and GUI) shows the URL other machines should use.
- GUI inspector: the preview draws the form as you edit (icons, colours, rules, labels), marked "Not applied yet" with Apply / Discard beside it, instead of showing only what's saved. Live tiles get "Preview a value" next to it to see which rule a value hits. Fields are grouped in boxed sections (Data, Resting look, Rules, Label, On press); the tile id offers a list of incoming ids. `RUSTDECK_UI_SIZE=WxH` dev hook.
- CLI: `token list` shows creation and last-use times as "5m ago" instead of Unix timestamps.
- Idle dimming: `idle.dim_after_secs` / `idle.dim_to` in settings dim every deck after that long without a key press; the next press only wakes it (runs nothing). Live pushes don't count as activity. `streamdeck-cli idle --after 300 --to 10 | --off`, GUI Settings → Idle.
- Toggle keys: a visual key with `[tiles.toggle]` has a second state (image, background, label, action). Each press runs the current state's action and flips it; the state is kept across restarts. GUI: inspector → Toggle key.
- Built-in icon set: 42 simple, original SVG icons on transparent backgrounds (tint fills them as shapes). GUI "Icon library…" for a key's image, a live tile's resting icon and rule icons; `streamdeck-cli asset icons` and `asset add --icon <name>`.
- Stale live tiles: `stale_after_secs` per live tile greys it out when nothing has been pushed for that long (GUI: "Grey out after", e.g. 10m). Live states are saved to `<data>/live-state.json` and restored after a restart, shown greyed out until the next push. Incoming / `streamdeck-cli live` mark stale states.
- GUI: closing the window, clicking another key, dropping an image on a key, or switching deck or profile with unapplied changes to a key asks first: Apply and carry on, Discard changes, or Keep editing. Clicking the key already being edited no longer resets its form.
- Live tiles have a resting look (`icon`, `bg`), shown before the first push and when no rule changes it; a rule's tint recolours it. A live tile with nothing to show displays its id in grey instead of black.
- Tinting an opaque image (photo, JPEG) washes the colour over the whole picture instead of keeping only light and dark (which turned dark images black). The GUI says which a tint will do, and greys out a background an opaque icon covers.
- GUI rules editor: labelled Background / Text colour / Title / Icon / Icon tint fields; the text-colour picker previews on a sample title.
- Incoming live ids: `streamdeck-cli live` and GUI Live tiles → Incoming list every id pushed (on a key or not) with when, which token, and which key; "Put on key…" places one on an empty key.
- LAN allow list: `lan.allow` (addresses / CIDR, checked before the token, loopback always allowed); `streamdeck-cli lan --listen … --allow …`, and GUI Settings → Allow from.
- GUI: a rule's tint is flagged when it can't show as a flat colour (no icon, or an opaque icon such as a JPEG, worse when it's mostly dark), both in the rules editor and the picker.
- GUI: status messages sit in a bar at the bottom instead of pushing the page down, and clear after 10 s (progress messages stay until done).
- GUI colour picker: a swatch button by every colour field (key background, label, simulator, rule bg/text/tint) opens a hue/saturation picker with swatches and a hex box. It previews the key now and with the new colour (icon tint included), rendered the way the deck draws it.
