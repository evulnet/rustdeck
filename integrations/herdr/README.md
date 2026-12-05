# herdr → rustdeck

An example LAN-API client: one Stream Deck key that shows whether any
[herdr](https://herdr.dev) agent needs your attention.

| key | meaning |
|---|---|
| **green** "3 working" / "2 idle" | nothing needs you |
| **yellow** "1 done", agent name | an agent finished and you haven't looked yet |
| **red** "1 blocked", agent name | an agent is waiting on an approval or question |
| grey "offline" | `herdr` isn't reachable |

The colours are rules on the tile, which `setup` writes: the bridge pushes
`value = "blocked" | "done" | "ok" | "offline"`, and you can recolour it, or give
it an icon, in the GUI's Rules editor without touching the bridge.

The bridge (`rustdeck-herdr`, in `crates/rustdeck-herdr`) polls `herdr agent list`
every 2 s and pushes the tile to rustdeck's LAN API. It re-pushes only on change,
plus every 60 s so a restarted daemon catches up. It only **reads** herdr and only
**pushes tile state**: it can't send input to agents, and rustdeck's LAN API can't
run anything.

## Setup

With `streamdeckd` running on the same machine:

```bash
cargo build --release -p rustdeck-herdr
target/release/rustdeck-herdr setup --key 4    # makes a token scoped to herdr.*, puts the tile on key 4
herdr plugin link "$PWD/integrations/herdr"     # herdr starts the bridge on launch
```

If the daemon runs on another machine, make the token there
(`streamdeck-cli token create --label herdr --scope 'herdr.*'`) and run
`rustdeck-herdr setup --url http://deck-host:20520 --token sd1_…` here. That needs
the daemon's LAN listener widened in its settings.

Tested with herdr 0.9.5: the manifest links and herdr runs the actions from the
plugin root. The bridge drives a live tile from real `herdr agent list` output.

The config is in `<rustdeck config>/herdr-bridge.toml` (0600, holds the token) and
the log is in `<runtime>/herdr-bridge.log`. Run `rustdeck-herdr run` to watch it in the
foreground.
