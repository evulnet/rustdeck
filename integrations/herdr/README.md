# herdr → rustdeck

An example LAN-API client: one Stream Deck key that shows whether any
[herdr](https://herdr.dev) agent needs your attention. The key's title is the
herdr machine's name, so one deck can show several herdrs, each on its own key
with its own tile id.

| key | meaning |
|---|---|
| **green** "3 working" / "2 idle" / "no agents" | nothing needs you |
| **yellow** "1 done", agent name | an agent finished and you haven't looked yet (turns back to green after 10 minutes; see below) |
| **red** "1 blocked", agent name | an agent is waiting on an approval or question |
| grey "offline" | `herdr` isn't reachable |

The bridge (`rustdeck-herdr`, in `crates/rustdeck-herdr`) polls `herdr agent list`
every 2 s and pushes the tile to rustdeck's LAN API. It re-pushes only on change,
plus every 60 s so a restarted daemon catches up. It only **reads** herdr and only
**pushes tile state**: it can't send input to agents, and rustdeck's LAN API can't
run anything.

## Add it to a herdr

Needs `git`, Rust ([rustup](https://rustup.rs)) and a C linker (`build-essential`
on Debian/Ubuntu; the MSVC build tools on Windows) on the herdr machine. The
plugin builds only the small bridge crate (no device or image code), and finds
cargo in `~/.cargo/bin` even though herdr's own `PATH` usually doesn't include it.

1. **On the deck's machine**, let the herdr machine in and make a token:

   ```bash
   streamdeck-cli lan --listen 0.0.0.0:20520 --allow <herdr machine's address>
   streamdeck-cli token create --label herdr-laptop --scope 'herdr.*'
   ```

   (or GUI → Settings → LAN API, and Tokens). The token is shown once, with
   the URL to use. Windows may also need a firewall rule for port 20520.

2. **On the herdr machine**, install the plugin:

   ```bash
   herdr plugin install evulnet/rustdeck/integrations/herdr
   ```

   It builds the bridge first, which takes a minute or two on a fresh machine,
   and herdr prints nothing while it does. It hasn't hung.

3. In herdr, run the **rustdeck: connect** action. It asks for the URL, the
   token, the key's title (default: this machine's host name) and the tile id
   (default: `herdr.<host>`), test-pushes (and says what to check if that
   fails), saves, and starts the bridge.

4. **On the deck**: GUI → Live tiles → Incoming → your tile id (e.g.
   `herdr.laptop`) → *Put on key…*

That's it. herdr starts the bridge whenever it starts, and an agent status
change restarts it if it ever stopped, so it survives reboots without a
service. The config (URL and token) lives in `<rustdeck config>/herdr-bridge.toml`
(0600), outside herdr's managed plugin checkout, so `herdr plugin update` keeps it.

Without herdr's action: `rustdeck-herdr connect` (interactive) or
`rustdeck-herdr setup --url http://deck-host:20520 --token sd1_… --tile herdr.laptop`
(`setup`'s default tile id is `herdr.agents`; `--name <title>` sets the title).

## On the deck's own machine

With `streamdeck-cli` and the daemon on the same machine, setup can make the
token and place the tile itself:

```bash
cargo build --release -p rustdeck-herdr
target/release/rustdeck-herdr setup --key 4     # token scoped to herdr.*, tile + colour rules on key 4
herdr plugin link "$PWD/integrations/herdr"     # herdr starts the bridge on launch
```

Here `setup` uses the tile id `herdr.agents` unless you pass `--tile`. The
colours are pushed by the bridge; `setup --key` also writes matching rules on
the tile (`value` equals `"blocked"`, `"done"` or `"offline"`, then a catch-all
green for `"ok"`), so you can recolour it or give it an icon in the GUI's Rules
editor.

## Yellow that nobody looked at

herdr keeps an agent "done" until you look at its pane. So a finish you've
already noticed some other way doesn't keep the key yellow all day, the bridge
treats a "done" older than `done_fades_after_secs` (default 600, i.e. 10
minutes) as idle. A new finish in the same pane is yellow again. Set it in
`herdr-bridge.toml`, or `setup --done-fades-after <secs>`; `0` keeps it yellow
until herdr clears it. The bridge saves when it first saw each "done"
(`<rustdeck data>/herdr-done-ages.json`), so a reboot or a restarted herdr
doesn't make an old finish yellow again. Plugins installed before 2026-12-05
lack the fade: `herdr plugin update` (then restart herdr) to get it.

## Day to day

| | |
|---|---|
| `rustdeck: bridge status` action / `rustdeck-herdr status` | running? which deck? |
| `rustdeck: stop bridge` / `rustdeck-herdr stop` | stop until the next herdr start |
| `rustdeck-herdr restart` | after editing the config by hand |
| `rustdeck-herdr run` | foreground, to watch it |

The log is `<rustdeck runtime>/herdr-bridge.log`.

Tested with herdr 0.9.5.
