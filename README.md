# rustdeck

A Rust daemon and GUI for driving an Elgato Stream Deck on Windows, Linux and
macOS, with a token-authenticated LAN API so other machines can put live status
on keys.

**Status: 0.1, M0–M5 done.** It is proven on a Stream Deck MK.2 under Windows 11.
Linux and macOS are written for but haven't run on real hardware yet (M6).

- `streamdeckd`: owns the device, renders keys (images, labels, animated
  GIFs, live tiles), runs press actions, and serves local IPC and the LAN API.
- `streamdeck-ui`: an iced GUI with a key grid, inspector, crop/pan dialog, GIF
  trimming, live-tile simulator, tokens, brightness and profiles.
- `streamdeck-cli`: `push-tile` from any machine, plus `status`, `token`, `asset`,
  `profile`, `backup`, `restore`, `brightness`, `paint` and `gif check|trim`.
- `rustdeck-herdr`: an example client. A key goes green, yellow or red when a
  [herdr](https://herdr.dev) agent needs you (`integrations/herdr`).

**Security model:** the LAN API can only push tile *state*. Press actions run
only on a physical key press (or the local GUI's "Test action"). Tokens are
stored as SHA-256 hashes and scoped to tile-id patterns, and pushes are
rate-limited per tile. The LAN listener binds `127.0.0.1:60520` unless you widen it.

## Quick start

```bash
cargo build --release --workspace
target/release/streamdeckd &                      # finds the deck itself
target/release/streamdeck-ui                      # configure keys
target/release/streamdeck-cli token create --label nas --scope 'nas.*'
target/release/streamdeck-cli push-tile nas.disk --token sd1_… --title NAS \
    --line "1.2 TB free" --progress 0.62          # from any machine with --url
```

A live tile can also have **rules**. The pushing machine sends just a `value`
(`--value 87` or `"value": "degraded"` in the JSON), and the profile decides how
it looks: `equals`, `regex` or a `min`/`max` number range sets the background,
text colour, title and a tinted icon (PNG, JPEG, GIF or SVG). The network
pushes data; your config picks the colours. See
[docs/example-profile.toml](docs/example-profile.toml), or the Rules editor
under a live key in the GUI.

No deck handy? `streamdeckd --mock --mock-dump /tmp/keys` simulates one and
writes a PNG per key.

On Linux the deck needs udev access (rules ship in M6). Until then, run the
daemon with access to `/dev/hidraw*`.

## Backup and restore

`streamdeck-cli backup` (or Settings → Back up… in the GUI) writes one zip with
the settings, every profile, the images they use and the LAN token hashes
(`--no-tokens` leaves those out). `streamdeck-cli restore <file>` replaces the
current config with it, after saving the current state to
`<data>/backups/pre-restore-*.zip`. Backups are checked strictly before
anything is written: unknown files, corrupted images and profiles that don't
load are refused.

## Develop

```bash
cargo test --workspace     # hermetic: mock device, real IPC + HTTP
scripts/gate.sh            # fmt + clippy -D warnings + tests + secret scan
```

See [PLAN.md](PLAN.md) for the architecture and milestones,
[docs/protocol-mk2.md](docs/protocol-mk2.md) for our own MK.2 protocol notes, and
[docs/example-profile.toml](docs/example-profile.toml) for a sample profile.

Protocol reference: <https://github.com/nekename/opendeck> (GPL). It was consulted
for protocol facts only, and no code was copied.

## License

MIT, see [LICENSE](LICENSE). The bundled Liberation Sans font
(`crates/sd-render/assets/`) is under the SIL Open Font License 1.1, in
`LICENSE-LiberationSans.txt` next to it.
