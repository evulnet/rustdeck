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
