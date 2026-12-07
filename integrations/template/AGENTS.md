# AGENTS.md: building a rustdeck integration

You are adding a **rustdeck integration** to the project you're working in: a
small piece of code that pushes this project's status to a key on a Stream
Deck, through rustdeck's LAN API. This file is everything you need. Read it
whole before writing code.

## What rustdeck is (only what you need)

rustdeck is a daemon that owns a Stream Deck. A key can be a **live tile**: it
shows whatever state was last pushed to its **tile id** (e.g. `rss.unread`).
Other programs push that state over HTTP with a token. That's the whole
contract: **you push state; you never get commands back.** The LAN API cannot
run anything on the deck's machine and has no way to call you. Key presses on
the deck are configured by the deck's owner, not by you.

## The API

Base URL: `http://<deck-host>:20520` (default port; configurable). Plain HTTP
with a bearer token, for a trusted LAN; or `https://` when the deck owner
turned HTTPS on (`streamdeck-cli lan --tls on`). Then every machine but the
deck's own must use HTTPS. Its certificate is usually self-signed: check it
by the pin the owner gives you (`sha256//…`, a SHA-256 of the public key, as
curl's `--pinnedpubkey` takes it), not by a CA, and never by turning checks
off. Take the URL (and the pin, if any) from config; don't hard-code the
scheme.

### Push: `POST /api/v1/tiles/<tile-id>/state`

Headers: `Authorization: Bearer <token>` (or `X-StreamDeck-Token: <token>`),
`Content-Type: application/json`.
Body (every field optional; **unknown fields are rejected**):

```json
{
  "title": "RSS",
  "lines": [{ "text": "12 unread" }, { "text": "3 feeds failing", "color": "#ff8080" }],
  "value": 12,
  "fields": { "unread": 12, "failing": 3, "newest": "Rust 1.99 released" },
  "progress": 0.4,
  "bg": "#202830",
  "fg": "#ffffff",
  "image": "<base64 PNG/JPEG/GIF>"
}
```

| field | type | limits / meaning |
|---|---|---|
| `title` | string | ≤ 64 chars; big text at the top |
| `lines` | array of `{text, color?}` | ≤ 4 lines, each ≤ 64 chars; keys are small: 2 short lines read best |
| `value` | number or string | ≤ 64 chars if a string. **The machine-readable state.** The deck owner's colour rules match on it (exact value, regex, or a number range such as 50 or more → red). Always send it. |
| `fields` | object of name → number or string | ≤ 16 entries; names are lowercase letters, digits and `_`, starting with a letter; strings ≤ 64 chars. **More named values** for the deck owner's *look* (layout) and rules, e.g. `{value} unread` or a bar from `percent`. Send the numbers raw (`61`, not `"61%"`): the look formats them. For a CPU/memory/disk-like tile use the built-in names (`percent`, `used`, `total`, `free`, `detail`, and `used_gb` / `total_gb` / `free_gb` as numbers of GB) so the built-in looks fit |
| `progress` | number | 0.0–1.0, a bar along the bottom |
| `bg`, `fg` | `"#rrggbb"` | background and text colour (exactly 6 hex digits) |
| `image` | base64 string | ≤ 2,000,000 chars; drawn to fill the key (first frame of a GIF). Usually leave it out: the owner can pick an icon on the deck |

The body's JSON Schema (draft 2020-12, generated from the daemon's own types
and checked by its tests) is
[`docs/schema/push.schema.json`](https://raw.githubusercontent.com/evulnet/rustdeck/main/docs/schema/push.schema.json):
validate against it in your tests if your language has a validator.

Each push **replaces** the tile's state (it doesn't merge), so send every
field you want shown, every time.

Responses: `204` ok (no body). Errors have a JSON body `{"error": "…"}`:

| status | meaning | what your code should do |
|---|---|---|
| 400 | bad tile id | bug: fix the id |
| 401 | missing or invalid token | log clearly ("rustdeck: token rejected"); keep running, retry later |
| 403 | token's scope doesn't cover this id, or this machine isn't on the deck's allow list | log clearly; retry later |
| 409 | a built-in source on the deck's machine feeds this id | pick another tile id, or ask the deck's owner to remove the source |
| 413 | body over 2 MiB | bug |
| 422 | body invalid (unknown field, too long, bad colour…) | bug: the error says which |
| 429 | over the rate limit (4/s per tile, bursts of 8), or the daemon already holds 256 other tile ids | slow down; you're pushing too often (or too many distinct ids) |
| connection refused / timeout | deck machine off, daemon stopped, firewall | normal; retry later, quietly |

### Also available

- `GET /api/v1/status` (no token needed): `{"version", "device_connected", "key_count", "uptime_secs"}`. Good for a "test connection" button.
- `GET /api/v1/tiles` (token needed): the live tiles your token may push to that are on a key: `[{"id", "key"}]`.

### Tile ids and tokens

- A tile id is 1–64 of `[A-Za-z0-9._-]`, not starting with `.`. Use
  `<project>.<thing>`: `rss.unread`, `rss.errors`. One project prefix for all
  your tiles.
- The deck owner makes the token:
  `streamdeck-cli token create --label <project> --scope '<project>.*'`.
  It's shown once. A scope is an exact id, `<prefix>.*`, or `*`.
- The deck's owner places your tile on a key in the rustdeck GUI (Live tiles →
  Incoming lists every id that has been pushed, then *Put on key…*). You don't
  need to know which key.

## Rules for the integration

1. **Push state, nothing else.** Don't try to add commands, callbacks or
   "press handlers": the API doesn't have them, by design.
2. **Never hurt the host project.** Pushing must not block or slow its main
   work, and must never crash it. Run pushes on a background thread, task or
   timer, with a short timeout (≤ 10 s). If the deck is unreachable, log once
   (not every attempt) and carry on.
3. **Off unless configured.** No URL or token → the integration does nothing
   (and says so once at startup, at info level). Never ship a default token.
4. **Secrets stay secret.** The token comes from the project's normal config
   or secret mechanism (or env `RUSTDECK_TOKEN`). Never log it, never commit
   it, never put it in a URL. If the project has a settings UI, mask it like a
   password.
5. **Push on change, plus a keepalive.** Push when the value changes, and
   re-send the current state every 60 s anyway (so a restarted daemon catches
   up). Coalesce bursts: at most about 1 push/s per tile.
6. **Always send `value`** (the raw number or a short status word like `ok`,
   `degraded`, `failing`) alongside the human text. Pick a few fixed status
   words and document them: they're what the deck owner writes colour rules
   against.
7. **Choose sensible colours yourself** (`bg`/`fg`), so the key looks right
   before anyone writes rules: green-ish ok, yellow needs a look, red needs
   action, grey unknown/offline.
8. **Say when you don't know.** If the project can't compute its state (its
   own backend down), push a grey "offline" state with `value: "offline"`
   rather than leaving an old status up. (The deck can also grey a tile out
   when pushes stop; that covers your process dying.)
9. **Keep it small.** Use the project's existing HTTP client. Don't add a
   dependency just for this. In Rust, the `sd-client` crate in this repo is a
   ready client.
10. **Text fits a 72-pixel key** (the MK.2; the XL's are 96, the Mini's 80).
    Title ≤ ~8 chars, lines ≤ ~10 chars read well. Truncate yourself rather
    than sending 64-char lines.

## Steps

1. **Read the project** to find: what state is worth a key (one or two tiles,
   not ten), where that state changes (an event or callback is better than
   polling), how the project does config, background work and HTTP, and how
   it's tested.
2. **Write down the tile contract** in the project's docs: tile ids, the
   `value` words or number ranges, what each colour means.
3. **Implement**: config (URL, token, on/off), a pusher (background, timeout,
   change detection, keepalive, coalescing), and hooks where the state
   changes. Follow the project's style, not this file's examples.
4. **Test without a deck**: run `examples/fake_rustdeck.py` (stdlib Python; it
   checks the token, scope and body the way rustdeck does and prints every
   push), point the integration at it, and check:
   - a change pushes within about a second; no change pushes only the keepalive;
   - wrong token: one clear log line, the project carries on;
   - fake server stopped: no crash, no log flood, recovers when it's back;
   - no URL/token configured: nothing is sent.

   Add automated tests in the project's own framework for the state-to-push
   mapping (pure function: project state in, JSON body out) at least.
5. **Document for the user** (README or the project's docs): how to make the
   token (the `streamdeck-cli token create` line with your scope), where to
   put URL and token, the tile ids, and the `value` words for colour rules.

## Checklist before you finish

- [ ] Pushes only state; nothing listens for incoming requests
- [ ] Disabled cleanly without URL + token; no default token anywhere
- [ ] Token never logged, committed, or put in a URL
- [ ] Background, ≤ 10 s timeout, can't block or crash the project
- [ ] Push on change + 60 s keepalive, ≤ ~1/s per tile
- [ ] `value` always sent; status words documented
- [ ] Sensible `bg`/`fg` defaults; text short enough for a key
- [ ] Offline/unknown state pushed as grey `"offline"`
- [ ] Tested against `fake_rustdeck.py`, including the failure cases
- [ ] User docs: token command with scope, config, tile ids, value words

## Optional: a real daemon without a deck

If Rust is available, the real daemon can run against a simulated deck and
write each key as a PNG, so you can look at what you pushed:

```bash
git clone https://github.com/evulnet/rustdeck && cd rustdeck
cargo run -p sd-daemon -- --mock --mock-dump /tmp/keys --home /tmp/rd   # leave running
RUSTDECK_HOME=/tmp/rd cargo run -p sd-cli -- token create --label test --scope 'rss.*'
```

Pushes show up in `RUSTDECK_HOME=/tmp/rd cargo run -p sd-cli -- live`; place
the tile with the GUI (`cargo run -p sd-gui`, same `RUSTDECK_HOME`) to see it
rendered in `/tmp/keys`.
