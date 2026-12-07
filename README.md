# rustdeck

A Rust daemon and GUI for driving an Elgato Stream Deck on Windows, Linux and
macOS, with a token-authenticated LAN API so other machines can put live status
on keys.

**Status: 1.0.2 (M0–M7 done).** It is proven on a Stream
Deck MK.2 under Windows 11. The XL and Mini are supported from protocol notes
but untested on hardware. Linux and macOS are written for but haven't run on
real hardware yet.

- `streamdeckd`: owns the decks, renders keys (images, labels, animated
  GIFs, live tiles), runs press actions, and serves local IPC and the LAN API.
- `streamdeck-ui`: an iced GUI with a key grid, inspector, crop/pan dialog,
  slicing one picture across several keys, GIF trimming, rules editor, live-tile simulator and incoming list, tokens,
  brightness, profiles, decks, idle dimming, built-in sources, switching
  profiles by app, LAN settings and backup.
- `streamdeck-cli`: `push-tile` and `remote-status` from any machine, plus
  `status`, `live`, `token`, `asset`, `profile`, `decks`, `source`, `focus`,
  `brightness`, `idle`, `lan`, `backup`, `restore`, `autostart`, and `paint`,
  `reset` and
  `gif check|trim` for testing without the daemon.
- `rustdeck-tray` (Windows): runs the daemon from the notification area, with
  Start at login, and opens the GUI.
- `rustdeck-herdr`: an example client. A key goes green, yellow or red when a
  [herdr](https://herdr.dev) agent needs you (`integrations/herdr`).
- `integrations/sysmon`: scripts (Linux shell, Windows PowerShell) that push
  another machine's CPU, memory and disk use with the same values as the
  built-in sources, so they look and colour the same; run from cron, a
  systemd timer or Task Scheduler.
- `integrations/gpu`: `gpu.sh` pushes an NVIDIA machine's GPU load and memory
  (from `nvidia-smi`) with the built-in GPU sources' values, including boards
  that share the system's memory, like the DGX Spark.
- `integrations/vllm`: `vllm.sh` pushes a vLLM server's tokens per second,
  requests running and waiting, and KV-cache use, from its `/metrics`, with a
  look that graphs tok/s.
- A template for your own project's key (`integrations/template`): point a
  coding agent in that project at its `AGENTS.md` and it builds the
  integration, testing against a stand-in daemon that checks pushes like the
  real one.

**Security model:** the LAN API can only push tile *state*. Press actions run
only on a physical key press (or the local GUI's "Test action"). Tokens are
stored as SHA-256 hashes and scoped to tile-id patterns, and pushes are
rate-limited per tile. The LAN listener binds `127.0.0.1:20520` unless you widen
it, and an allow list can limit which addresses may call it.

## What's different

rustdeck is deliberately small. It is not a plugin platform, and it is not
compatible with the Elgato ecosystem. What it does instead:

- **Other machines can put live status on keys, safely.** A NAS, a backup job
  or a build agent pushes a value over HTTP with a scoped token, and the key
  updates. The network can only change what a key *shows*. Pressing a key is
  the only thing that runs anything, so a leaked token can't run commands.
- **Data in, looks decided locally.** Pushers send a number or a word, and your
  profile's rules (exact value, regex or numeric range) pick the colours, text
  and a tinted icon. Changing how a status looks never means touching the
  machine that reports it.
- **Native binaries, nothing else to install.** Pure Rust, including the USB
  HID code: no browser engine, no scripting runtime, no C HID library. On
  Windows it uses the standard HID driver, so there's no driver swap and
  Elgato's own app keeps working when rustdeck isn't running.
- **One picture across several keys.** Drag out a block of keys, crop a
  picture to its shape, and each key gets its part, with the strips under the
  bars between keys left out so the deck looks like a window onto one
  picture. The slices are ordinary image keys you can change one by one.
- **Plain files you own.** Profiles are hand-editable TOML, images live in a
  content-addressed store, and a backup is one zip you can restore anywhere.
- **One process owns the deck.** The daemon is the only thing that touches the
  device or writes config. The GUI and CLI are clients over local IPC, so they
  never conflict, and the deck keeps working with the GUI closed.

## Quick start

On Windows, run the installer (`rustdeck-X.Y.Z-windows-x64-setup.exe`, from
[releases](https://github.com/evulnet/rustdeck/releases)): per user, no admin
prompt, starts at sign-in. For that and a systemd/launchd service with autostart
elsewhere, see [docs/install.md](docs/install.md). To try it from a checkout:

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

Each live tile also has a **resting look** (an icon and background), shown before
anything is pushed and whenever no rule changes it, so a rule can simply tint
that icon when the status changes. Icons with a transparent background are
filled with the tint colour as a shape (the built-in icon library, or
`streamdeck-cli asset add --icon check`, has 42 of those). Opaque images (photos, any JPEG) get
the colour washed over the whole picture, and cover the background.

Library icons are black, so a key has an **image colour** (`tint` in TOML,
"Image colour" in the inspector; "Icon colour" on a live tile, for its
resting icon and for rule icons whose rule has no tint). Picking a library
icon sets it for you, white on a dark key and black on a light one, and you
can change it any time. The inspector warns when a key's image is the same
colour as its background and can't be seen. To see what's
arriving, `streamdeck-cli live` (or the GUI's Live tiles → Incoming) lists every
id pushed to the daemon, when, by which token, and which key shows it. Ids not
on a key can be put on one from there. A live tile can **grey out** when its
pusher goes quiet (`stale_after_secs`, "Grey out after" in the GUI), and the
last states survive a daemon restart, greyed out until something pushes again.

To take pushes from other machines, widen the listener and, ideally, limit who
may call it: `streamdeck-cli lan --listen 192.0.2.5:20520 --allow 192.0.2.7`
(addresses or CIDR ranges, checked before the token; loopback always may;
`--allow-any` removes the list). The GUI has the same under Settings → LAN API.

In the GUI, drag a key onto another to move it there (onto a used key, the
two swap), or `streamdeck-cli profile move-key 3 7`.

No deck handy? `streamdeckd --mock --mock-dump /tmp/keys` simulates one and
writes a PNG per key.

On Linux the deck needs udev access. Install
[udev/70-streamdeck.rules](udev/70-streamdeck.rules) (instructions inside), then
replug the deck. Linux hasn't been run on a real deck yet.

## LAN API

Three routes, plain HTTP (or HTTPS, below), on port 20520 by default:

- `POST /api/v1/tiles/<tile-id>/state`: push a tile's state (JSON: `title`,
  `lines`, `value`, `progress`, `bg`, `fg`, `image`). Token in
  `Authorization: Bearer sd1_…` or `X-StreamDeck-Token`. Answers `204`.
- `GET /api/v1/tiles`: the live tiles on a key that the token may push to.
- `GET /api/v1/status`: version, whether a deck is connected, key count,
  uptime. No token needed.

Bodies are capped at 2 MiB, and each tile takes 4 pushes a second (bursts of
8). Without `--url`, `push-tile` and `remote-status` use `STREAMDECK_URL`
(else `http://127.0.0.1:20520`); without `--token`, `push-tile` uses
`STREAMDECK_TOKEN`. The full contract (limits, status codes, what a pusher
should do) is in [integrations/template/AGENTS.md](integrations/template/AGENTS.md).

### HTTPS

Off by default. `streamdeck-cli lan --tls on` (GUI: Settings → LAN API →
HTTPS) serves HTTPS on the same port, with a self-signed certificate made the
first time (`<config>/tls/`, the key readable by you only) and kept, so its
pin stays the same:

```bash
streamdeck-cli lan --tls on
# LAN API on on 0.0.0.0:20520 (HTTPS)
# self-signed certificate, pin: sha256//…
curl -k --pinnedpubkey 'sha256//…' -H "Authorization: Bearer sd1_…" \
  -d '{"title":"NAS"}' https://192.0.2.5:20520/api/v1/tiles/nas.disk/state
```

`-k` skips the CA check and the pin checks the key instead. Or bring your
own certificate (`--tls-cert chain.pem --tls-key key.pem`; `--tls-self-signed`
goes back). With HTTPS on, other machines must use it; plain HTTP is still
answered from this machine, because `streamdeck-cli push-tile` and
`rustdeck-herdr` have no TLS (they stay pure Rust). `sysmon.sh` takes the pin
in `RUSTDECK_PIN`; `sysmon.ps1` does HTTPS only with a certificate Windows
trusts.

## Built-in sources

For things the deck's own machine can read, no pusher is needed: the daemon
feeds a live tile itself. In the GUI: pick a key, Shows → **Live data**,
then **Comes from** (pushed by another machine, a URL, a command, the
clock, CPU, memory, GPU, GPU memory or disk) and fill in its fields there; Settings → Sources lists them
all. A source belongs to the tile id, not the key: every key (in any
profile) showing that id shows its readings, so renaming a key's id or
turning it into a picture leaves the source running until you remove it in
Settings → Sources (picking *Pushed by another machine* removes it). Or from
the CLI:

```bash
streamdeck-cli source add clock --clock                 # 19:23 / Sat 5 Dec
streamdeck-cli source add sys.cpu --cpu                 # CPU %, every 2 s
streamdeck-cli source add ram --memory                  # memory in use, %
streamdeck-cli source add sys.gpu --gpu                 # GPU use, %, every 2 s
streamdeck-cli source add sys.vram --gpu-memory         # video memory in use, %
streamdeck-cli source add ssd --disk --title SSD        # free space (default: system drive, or /)
streamdeck-cli source add web.count --http https://example.com/stats.json \
    --value /data/count --line "{value} online" --max 100 --every 30
streamdeck-cli source add box.temp --command "sensors -j" \
    --value /coretemp-isa-0000/Package_id_0/temp1_input --line "{value} °C"
streamdeck-cli source add root.use --shell --command "df --output=pcent / | tail -1"
streamdeck-cli source list
streamdeck-cli source remove clock
```

From the CLI, then put the tile id on a key (Settings → Sources → *Put on a
key…*). The reading is the tile's `value`, so rules colour it like a pushed one: CPU and
memory are % in use, a disk is **% free** (`{ max = 10, bg = "#a01010" }`
catches a full disk), GPU and GPU memory are % in use, a clock is the formatted time, and HTTP is the JSON at
`--value` (a JSON pointer), or the whole reply. A failed fetch shows value
`"error"` and why ("HTTP 503", "unreachable"). CPU, memory, disk and GPU keys
keep their last value through one failed reading and show the error only if
the next fails too; the reason also goes to the daemon's log (a meter key shows
only "error"). HTTP sources poll at most every
5 s, wait 10 s, read at most 1 MiB, and can send headers (`--header
"Authorization: Bearer …"`); the clock uses strftime formats (`--time %H:%M:%S`).

The **GPU** sources read the card with the most video memory. *GPU use* is
the busiest of its engines (3D, copy, video…), the figure Task Manager shows;
*GPU memory use* is its video memory in use (`used`, `total`, `free` and
`detail` in binary units, like Task Manager; `name` is the card). Drivers
keep a few percent of a card's memory back, so a 16 GB card reports about
15.6 GB: the percentage is of that, and the size shown is the card's,
"2 GB of 16 GB" (the memory in use is rounded the same way).
On Windows they use the system's performance counters, so any vendor's card
works. On Linux they read an AMD card's `amdgpu` files, or ask `nvidia-smi`
for an NVIDIA one; Intel graphics publish no load, and macOS isn't
supported yet. Where nothing can be read the key shows `"error"` and why.

A **command** source runs a program every `--every` seconds (default 60, at
least 2) as the daemon's user, and reads its output like an HTTP reply: the
JSON at `--value`, else the first line (a number if it reads as one). Double
quotes group words in `--command` (inside them `\"` is a quote and `\\` a
backslash; other backslashes stay, so `"C:\Program Files\x.exe"` works);
the program runs directly, not through a shell, unless `--shell` (`sh -c`,
or `cmd /C` on Windows, which gets the line as typed) for pipes and the
like. It's killed after `--timeout` seconds (default 10, at most 60), with
whatever it started on Linux and macOS (its process group; on Windows only
the program itself); at most 64 KiB of output is read, the rest is
discarded, and on Windows it gets no console window. A
non-zero exit shows value `"error"` and the first line of stderr
("exit 2: no such sensor").

Sources live in `settings.toml` as `[[sources]]` and can only be set up
locally. A LAN client pushing to a tile a source feeds gets `409`. An HTTP
or command source can also pick out named values for the look (`--field
users=/stats/users`).

## Looks

A **look** decides how a live tile lays out its values: named colours, a
background and a few elements (text from a template, a bar, a graph, an
icon), placed in percent of the key so one look fits every model. Built-in
sources come with one: CPU and memory use `meter`, a disk `disk`, the clock
`clock`; there are also `big-number` and `graph` (the percentage over a chart
of its last 30 readings). Tiles with no look (and pushed tiles, by default) keep the
classic layout: title, lines, bar.

Values come from the source or the push: `value`, `title`, `line1`…`line4`,
`progress`, plus named `fields` (memory: `percent`, `used`, `total`, `free`,
`detail`; disk: `free`, `total`, `used`, `free_percent`, `used_percent`,
`detail`; CPU and GPU: `percent`; GPU memory: memory's, plus `name`; clock:
`time`, `date`). A pusher sends its own in `"fields": {…}`. Templates write
them as `{used}` or `{percent:.0}%` (decimal places).

`used`, `total` and `free` are text ("9.8 GB"). To round them your own way,
use the numbers next to them: memory, GPU memory and disk also send
`used_gb`, `total_gb` and `free_gb` (decimal GB; GiB for video memory), so
`{used_gb:.0}/{total_gb:.0} GB` shows "10/16 GB". To change a built-in look's
text, open it on the Looks tab, **Duplicate** it, and edit the copy's
templates; then pick the copy in the key's Look section.

A look can carry **thresholds** (`stops`): named colours that change with a
value, for every key using it. The built-in `meter` turns its `accent` yellow
from 75 % and red from 90 %, and `disk` does the same from 80 % and 90 % used:

```toml
# in a look file
[[stops]]
field = "percent"
min = 75
colors = { accent = "#e0c000" }
[[stops]]
field = "percent"
min = 90
colors = { accent = "#e03030" }
```

A **graph** element charts a value's recent readings, newest on the right.
The daemon keeps the last 120 of each live tile's numbers, in memory, so a
graph fills in again after a restart:

```toml
[[elements]]
type = "graph"
value = "percent"
min = 0          # leave min and max out to fit the readings
max = 100
points = 30      # readings across the key, 2–120
y = 60           # top and height, % of the key
height = 36
color = "accent"
```

A tile picks a look and can override parts of it; its rules can test any
value (`field`) and set the look's named colours too, after the thresholds:

```toml
[[tiles]]
key = 6
kind = "live"
id = "ram"
look = { name = "meter", colors = { accent = "#4090ff" } }
rules = [
  { field = "percent", min = 95, colors = { accent = "#e03030" } },
  { field = "percent", min = 75, colors = { accent = "#e0c000" } },
]
```

In the GUI, a live key's **Look** section picks the look (*Automatic* is
the source's own, *Classic* the old layout), recolours its named colours,
and *Edit elements for this key* copies its elements into an editor (text,
bar, icon: template, position, size, colour) with a live preview of the
tile's current values. *Save as look* puts the result in the library. Each
rule names the value it tests (*When* `percent`) and can set look colours.
"Preview a value" tries a value against the rules.

The **Looks** tab is the library: every look with a preview, an editor with
"Try values" (`percent=97, title=RAM`), colours, thresholds, elements, Save,
Duplicate (saves what's in the editor as `<name>-copy` and opens it, so you
can start from a built-in without changing it), Delete (or *Back to built-in*
for a changed built-in), and Import/Export of `.toml` files. On its preview
you can drag an element to move it (up and down; an icon sideways too, and a
text's side sets its alignment); the one you grab is outlined and its box
marked in the list. The files live
in `<config>/looks/<name>.toml` (same shape as `look`, minus `name`; a file
named like a built-in replaces it, and `classic` is reserved). See the top of
`crates/sd-proto/src/look.rs` for every element and field, or the JSON
Schema in [docs/schema/look.schema.json](docs/schema/look.schema.json) (a
look file is the same shape in TOML). The push body has one too:
[docs/schema/push.schema.json](docs/schema/push.schema.json).

## One picture across several keys

The **Slice image** tab spreads one picture over a block of keys:

1. Drag across the keys it goes on (any rectangle: a row, a square, the whole
   deck).
2. Choose a still image: PNG, JPEG, SVG or a one-frame GIF. Animated GIFs
   can't be sliced, because each key plays its own animation and they'd drift
   apart.
3. Crop it. The crop box is locked to the block's shape, and the preview
   shows the keys with the gaps between them.
4. Apply. Keys that already had something on them are listed first: their
   picture and label are replaced, and what pressing them does stays.

**The picture continues behind the gaps** (on by default): the picture is
treated as one sheet behind the faceplate, so the strips under the bars
between keys are hidden and straight lines stay straight from key to key.
Untick it to stitch the slices edge to edge instead: nothing is hidden, but
lines jump at each gap. The **Gap** slider sets how wide those bars are, in
key widths. Its default, 0.39, is measured on an MK.2 (a 3.6 mm bar plus the
cap's border, between 14.3 mm screens); the XL and Mini use the same value,
unmeasured, so adjust it if the seams look off.

After that, each key is an ordinary image key with a crop, and nothing ties
the slices together: change, move or clear any of them on the Keys tab. In
the profile they share one image:

```toml
[[tiles]]
key = 0
kind = "visual"
image = "<sha256>.png"
crop = { x = 0.0, y = 0.12, w = 0.39, h = 0.65 }

[[tiles]]
key = 1
kind = "visual"
image = "<sha256>.png"
crop = { x = 0.54, y = 0.12, w = 0.39, h = 0.65 }
```

## Several decks

Plug in as many decks as you like. Each one is remembered by its hardware id
(the USB serial), shows its own profile and gets it back whenever it's plugged
in again, on any port. In the GUI, pick the deck at the top of the window and
name it under Settings → Decks. In the CLI, `streamdeck-cli decks list`,
`decks rename <deck> <name>` and `decks forget <deck>` (or `--unplugged`
for every deck that isn't attached; the GUI has a Forget button per unplugged
deck) manage them, and
`--deck <id or name>` (or `RUSTDECK_DECK`) points any other command at one
deck, e.g. `streamdeck-cli --deck left profile switch work`. Live tiles
are shared: a push shows on every deck whose profile has that tile.
Brightness belongs to the profile, so two decks showing the same profile also
share a brightness.

## Pages and built-in actions

Besides running a command or an HTTP request, a key can **go to a page** (show
another profile on this deck, keeping its brightness), go **back** to the page
it came from, step the **brightness** up or down, or **open** a URL or file with
the default app. Pages are just profiles, so make one per page under Settings →
Profiles and put a Back key on it.

The inspector offers *Open a URL* and *Open a file or folder* (with *Choose
file…* / *Folder…*); both are `type = "open"` in TOML. A file opens as if
double-clicked, as the daemon's user: a document in its app, a folder in the
file manager, and on Windows a program (`.exe`, `.bat`, a shortcut) runs. On
Linux `xdg-open` usually shows a program in the file manager instead; use
*Run a command* to run one. File paths must be full paths. Like every press
action, it runs only on a physical press, never from the LAN API.

A key can run **several actions in order** ("Several actions in order" in
the inspector, `type = "sequence"` in TOML): up to 16 steps, with `wait`
steps (up to a minute each, five minutes in all) between them. It stops at the
first step that fails.

A key can also have a **long press** action, run when it's held for the
profile's long-press time (default 500 ms, Keys → Long press); such a key runs
its normal action on release instead of on press. And a visual key can be a
**toggle** (inspector → Toggle key): a second state with its own image,
background, label and action. Each press runs the current state's action and
flips to the other; the daemon remembers the state across restarts. Toggles
track presses only: rustdeck can't know whether the thing it toggled changed
some other way.

## Switching profiles by app

Decks can follow the app you're using: while OBS has the focus they show
your streaming profile, in the browser another. Settings → Switch profiles by
app, or:

```bash
streamdeck-cli focus                         # rules, and the apps focused lately
streamdeck-cli focus add obs64 stream        # every deck
streamdeck-cli --deck Left focus add code dev  # only that deck
streamdeck-cli focus fallback default        # any other app (or --none: stay)
streamdeck-cli focus remove obs64
```

An app is named by its program, without `.exe` (`firefox`, `obs64`, `Code`),
in any case; the GUI offers the ones focused lately. Rules are checked in
order and the first that matches the app (and the deck) wins. The daemon
looks once a second and switches only when the focused app changes, so a
key or GUI switch holds until you move to another app; focusing rustdeck
itself never switches. In `settings.toml`:

```toml
[focus]
fallback = "default"
[[focus.rules]]
app = "obs64"
profile = "stream"
```

It works on Windows and on Linux with X11 (the focused window's program,
else its window class). Wayland has no common way to ask, and macOS isn't
done yet; there the rules do nothing. A `--mock` daemon doesn't watch the
real focus.

## Idle dimming

Settings → Idle (or `streamdeck-cli idle --after 600 --to 10`) dims every deck
to that brightness after that many seconds (5 s to 24 h) without a key press.
The press that wakes a dimmed deck only restores its brightness; it doesn't run
the key's action. A brightness change also wakes it; pushed live states don't.
Off by default (`streamdeck-cli idle --off`).

### Sleep

After a longer wait, 2 hours by default, a deck goes to sleep: its screen
turns off (brightness 0) and its animations pause until it wakes. As with
dimming, the first press only wakes it, and a brightness change wakes it too.
Set it under Settings → Idle → Sleep after, or `streamdeck-cli idle
--sleep-after 7200`; `--never-sleep` (Never in the GUI) turns it off. Sleep
works whether or not dimming is on, but never comes sooner than dimming: the
GUI only offers times from the dim time up (to 7 days), the daemon rejects a
shorter one, and a hand-edited `settings.toml` with one is read as the dim
time.

## Press cooldown

After a key's action runs, further presses of that key are ignored for
`cooldown_ms` (default 250 ms), so a bouncing finger or a held-down macro can't
fire a script in a burst. Set it per profile (GUI: Keys → Cooldown) and override
it per key (inspector → On press → Cooldown, or `cooldown_ms` in the TOML).
The key still shows its press feedback during a cooldown.

## Backup and restore

`streamdeck-cli backup` (or Settings → Back up… in the GUI) writes one zip with
the settings, every profile, your looks, the images they use and the LAN
token hashes (`--no-tokens` leaves those out). `streamdeck-cli restore <file>` replaces the
current config with it, after saving the current state to
`<data>/backups/pre-restore-*.zip` (the newest 10 are kept). Backups are
checked strictly before anything is written: unknown files, corrupted images
and profiles that don't load are refused. A backup with command sources
lists the commands first, since restoring starts running them; the CLI
wants `--allow-commands` with `--yes`. A key whose look the restore (or a
delete) removed shows the classic layout.

### Sharing one profile

`streamdeck-cli profile export <name> <file.zip>` (GUI: Settings → Profiles →
Export…) writes one profile with the images and looks it uses, without
settings or tokens. On import, a look whose name you already have keeps
yours. `streamdeck-cli profile import <file.zip>` (GUI: Import…) adds it beside
the existing profiles: a name that's taken gets `-2`, `-3`…; `--as <name>`
picks the name and `--replace` overwrites one. A profile export can't be
restored as a backup, so it can't wipe the other profiles by mistake.

## Develop

```bash
cargo test --workspace     # hermetic: mock device, real IPC + HTTP
scripts/gate.sh            # fmt + clippy -D warnings + tests + secret scan
```

See [PLAN.md](PLAN.md) for the architecture and milestones,
[docs/protocol-mk2.md](docs/protocol-mk2.md) and
[docs/protocol-models.md](docs/protocol-models.md) for our own protocol notes,
[docs/example-profile.toml](docs/example-profile.toml) for a sample profile, and
[AGENTS.md](AGENTS.md) for working on the code.

Protocol references, consulted for protocol facts only (no code was copied):

- <https://github.com/nekename/opendeck> (GPL)
- <https://github.com/abcminiuser/python-elgato-streamdeck> (MIT), for the XL
  and Mini report layouts

## License

MIT, see [LICENSE](LICENSE). The bundled Liberation Sans font
(`crates/sd-render/assets/`) is under the SIL Open Font License 1.1, in
`LICENSE-LiberationSans.txt` next to it.
