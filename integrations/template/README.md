# Template: a rustdeck integration for your project

Use this to put your own project's status on a Stream Deck key: RSS unread
count, build status, queue depth, "the backup finished". You don't write it
yourself. Point a coding agent working in *your* project at
[`AGENTS.md`](AGENTS.md) and it builds an integration that fits that project.

## Use it

1. In your project, ask your agent something like:

   > Read https://github.com/evulnet/rustdeck/blob/main/integrations/template/AGENTS.md
   > and add a rustdeck integration that shows the unread count on a Stream Deck
   > key (red when over 50).

   Or copy this directory into your project (e.g. `contrib/rustdeck/`) and say
   "follow contrib/rustdeck/AGENTS.md".

2. On the deck's machine, make a token for it (the agent will tell you the
   tile id it picked):

   ```bash
   streamdeck-cli token create --label rss --scope 'rss.*'
   ```

   If your project runs on another machine, let it in too:
   `streamdeck-cli lan --listen 0.0.0.0:20520 --allow <its address>`.

3. Give your project the URL and token the way the agent set up (usually two
   settings or environment variables), then on the deck:
   GUI → Live tiles → Incoming → your tile → *Put on key…*

## What's here

| file | |
|---|---|
| `AGENTS.md` | the brief for the agent: the API, the rules, the steps, the checklist |
| `examples/push.sh` | one push with `curl` |
| `examples/push.py` | a small pusher in Python (stdlib only) |
| `examples/fake_rustdeck.py` | a stand-in daemon that checks pushes the way rustdeck does, for tests without a deck |

A complete real example is the herdr bridge (`crates/rustdeck-herdr`,
`integrations/herdr`).
