# Installing rustdeck

rustdeck is four programs:

| Program | What it is |
|---|---|
| `streamdeckd` | the daemon: owns the deck, serves the GUI, CLI and LAN API |
| `streamdeck-ui` | the GUI for configuring keys (needs a running daemon) |
| `streamdeck-cli` | the command-line client |
| `rustdeck-tray` | Windows only: the daemon plus a notification-area icon |

Everything is per user. Nothing needs admin rights except the Linux udev rule.

Build them with a Rust toolchain:

```bash
cargo build --release -p sd-daemon -p sd-gui -p sd-cli -p rustdeck-tray
# binaries are in target/release/
```

## Windows

With winget (once a release is published):

```powershell
winget install evulnet.rustdeck
rustdeck-tray        # then right-click its icon → Start at login
```

winget installs it per user, with no admin prompt, and adds the four programs to
your PATH. There's no Start-menu entry: run `rustdeck-tray` once and let **Start
at login** take it from there. `winget upgrade evulnet.rustdeck` updates it, so
quit the tray first. `winget uninstall evulnet.rustdeck` removes it, so untick
Start at login first.

By hand:

1. Quit Elgato's Stream Deck app (only one program can drive the deck at a
   time). rustdeck uses the standard Windows HID driver, so there's no driver to
   install, and Elgato's app keeps working whenever rustdeck isn't running.
2. Copy `rustdeck-tray.exe`, `streamdeck-ui.exe` and `streamdeck-cli.exe` into
   one folder, for example `%LOCALAPPDATA%\Programs\rustdeck`. `streamdeckd.exe`
   is optional, because the tray app runs the daemon itself. The programs
   find each other by sitting in the same folder.
3. Run `rustdeck-tray.exe`. A small deck icon appears in the notification area
   (it may be in the `^` overflow, so drag it out to keep it visible). Its keys
   are blue while a deck is connected and grey when none is.
   - **Left-click** opens the rustdeck window.
   - **Right-click** shows the deck status, **Start at login**, **Open log**
     and **Quit rustdeck**.
4. Tick **Start at login**. That adds a `rustdeck` value under
   `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, the same place as
   *Settings → Apps → Startup*, where you can also turn it off.
   `streamdeck-cli autostart enable|disable|status` does the same from a terminal.

Files:

- Config (profiles, settings, token hashes): `%APPDATA%\rustdeck`
- Data (images, backups, logs): `%LOCALAPPDATA%\rustdeck`
- Log: `%LOCALAPPDATA%\rustdeck\logs\streamdeckd.log`. It rotates to
  `streamdeckd.old.log` at startup once it passes 4 MB.

Uninstall: untick **Start at login**, quit from the tray menu, then delete the
program folder. Delete the two `rustdeck` folders above to remove your config
too (make a backup first in *Settings → Backup*).

## Linux

Written for, but not yet run against a real deck.

```bash
install -m 0755 target/release/{streamdeckd,streamdeck-ui,streamdeck-cli} ~/.local/bin/

# Let your user open the deck, then unplug and replug it:
sudo install -m 0644 udev/70-streamdeck.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger

# Start the daemon at login, as a systemd user service:
streamdeck-cli autostart enable          # writes ~/.config/systemd/user/rustdeck.service
systemctl --user start rustdeck          # start it now
journalctl --user -u rustdeck -f         # its log
```

`autostart enable` points the unit at the `streamdeckd` next to
`streamdeck-cli`, so install them together. On a headless box (a NAS, say),
user services only run while you're logged in unless you enable lingering:
`sudo loginctl enable-linger $USER`. The udev rule's `uaccess` tag also only
covers users at a local seat, so use the group line in the rules file instead.

Files follow XDG: `~/.config/rustdeck`, `~/.local/share/rustdeck`, and the IPC
socket in `$XDG_RUNTIME_DIR/rustdeck`.

Uninstall: `streamdeck-cli autostart disable`, delete the binaries and the
udev rule, and optionally those directories.

## macOS

Written for, but not yet run on a Mac.

```bash
install -m 0755 target/release/{streamdeckd,streamdeck-ui,streamdeck-cli} /usr/local/bin/
streamdeck-cli autostart enable    # writes ~/Library/LaunchAgents/net.evulnet.rustdeck.plist
launchctl load ~/Library/LaunchAgents/net.evulnet.rustdeck.plist   # start it now
```

The daemon's log goes to `~/Library/Application Support/rustdeck/data/logs/streamdeckd.log`.
Uninstall: `streamdeck-cli autostart disable` (then `launchctl remove
net.evulnet.rustdeck` if it's running) and delete the binaries.

## One daemon at a time

A second daemon on the same config refuses to start (the tray app says it's
already running). Two daemons with *different* config directories
(`--home` or `RUSTDECK_HOME`) don't know about each other and would fight over
the deck, so don't run a test instance next to your real one with a deck plugged in.
