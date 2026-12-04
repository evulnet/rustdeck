# streamdeck

Pure-Rust daemon + GUI for driving an Elgato Stream Deck on Windows/Linux/macOS.

**Status: planning (REAL, private).** Read [PLAN.md](PLAN.md) first — nothing here runs yet.

- `streamdeckd` — owns the USB device, renders tiles, receives token-authenticated
  state pushes from other machines (NAS disk free, backup status, agent status).
- `streamdeck-ui` — iced GUI: assign visual tiles (image crop/scale) and live
  tiles, configure press actions (local command / HTTP GET-POST), manage tokens.
- `streamdeck-cli` — scriptable client for pushes and token management.

## Build (once code exists)

```bash
cargo build --workspace
cargo test --workspace
scripts/gate.sh        # fmt + clippy + tests + secret scan
```

Hardware protocol reference: <https://github.com/nekename/opendeck> (GPL — consulted
for protocol facts only, no code copied).
