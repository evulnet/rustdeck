# AGENTS.md — working on streamdeck

## Project mode: SIMPLE

Local-only repo, no remote, pre-push hook installed and must stay
(`.meta-local-only` + `.githooks/pre-push` refuse network pushes). If Nick
promotes this to REAL, update this section, confirm org + visibility with him,
and run `scripts/gate.sh` before any push.

## Purpose

Pure-Rust, cross-platform (Win/Linux/macOS) control of an Elgato Stream Deck:
a daemon that owns the device and renders tiles, a GUI to configure them, and a
token-authenticated network API so other machines can push live-tile state (NAS
disk free, backup status, agent status). Spirit: boring local-first tooling —
TOML profiles, single-writer daemon, no Elgato-ecosystem compatibility layer.

**The full build plan is [PLAN.md](PLAN.md). It is the source of truth for
architecture and milestones; durable decisions get mirrored here.**

## Layout

Planned (see PLAN.md §3 for rationale):

```
crates/sd-proto/    shared serde types: Profile, Tile, Action, TileState, API
crates/sd-config/   TOML profiles, atomic writes, content-addressed asset store
crates/sd-render/   fit/crop, text overlay, RGB565 encode — golden tests live here
crates/sd-hw/       HID transport (nusb or hid crate) + report codec + MockDevice
crates/sd-daemon/   streamdeckd: tokio+axum, LAN state API + localhost IPC
crates/sd-gui/      streamdeck-ui: iced
crates/sd-cli/      streamdeck-cli
udev/               99-streamdeck.rules
docs/               per-model protocol quirks captured during the M0 spike
```

## How to run

Not yet runnable (plan stage). Once code exists: `cargo run -p sd-daemon`, etc. —
update this section at M0.

## How to run the tests

```bash
cargo test --workspace          # hermetic; MockDevice, no hardware needed
STREAMDECK_HW_TEST=1 cargo test -p sd-hw   # needs a physical deck attached
scripts/gate.sh                 # fmt + clippy -D warnings + tests + secret scan
```

Current state: zero tests (no code yet). The gate script is wired and works.

## Design decisions (and why — don't undo casually)

- **Network clients can only push tile *state*.** Press actions (local commands,
  HTTP) fire only on physical button press. This is the LAN threat model — a
  leaked token must never mean remote code execution. Enforce in `sd-daemon`
  routing, not in handler logic.
- **Daemon is the single config writer and sole device owner.** GUI edits via
  localhost IPC only. Never let the GUI open the HID device.
- **LAN listener binds 127.0.0.1 by default**; widening the bind is an
  ask-first action per house rules.
- **Tokens stored as SHA-256 hashes only**, plaintext shown once at creation;
  constant-time compare; per-tile-pattern scopes; per-tile rate limits.
- **Own HID protocol module, pure Rust** (`nusb` or `hid` crate). No `hidapi`
  C fallback unless M0 forces it and Nick signs off (PLAN.md §2).
- **opendeck is GPL** — read it for protocol facts, never copy code. Protocol
  findings must be re-derived into `docs/` as our own notes.
- All fit/crop/RGB565 math in `sd-render` as pure functions with golden tests —
  the daemon should contain no image math.

## Unverified / not yet done

- Nothing is verified yet — no code exists.
- `nusb` vs `hid` crate on all three OSes: unknown until the M0 spike with a
  physical deck (Nick must connect one to this box).
- Windows driver binding (WinUSB) story: unknown.
- Port 60520 collision check: not done.
- Which Stream Deck model Nick owns: unknown; golden tests assume MK.2 until M0.

## Do not touch

- `.githooks/pre-push` and `.meta-local-only` (SIMPLE-mode push guard).
- `scripts/secret-scan.sh` (wired into gate).
- The network-can't-trigger-commands invariant (above).
