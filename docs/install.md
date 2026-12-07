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

Quit Elgato's Stream Deck app first: only one program can drive the deck at a
time. rustdeck uses the standard Windows HID driver, so there's no driver to
install, and Elgato's app keeps working whenever rustdeck isn't running. If
Elgato's app is running, rustdeck's tray says so (a message, and the status
line in its menu).

### The installer

Download `rustdeck-X.Y.Z-windows-x64-setup.exe` from the
[releases page](https://github.com/evulnet/rustdeck/releases) and run it. It
installs per user with no admin prompt, into
`%LOCALAPPDATA%\Programs\rustdeck`, and adds a **rustdeck** Start-menu entry.

The installer isn't code-signed, so Windows SmartScreen may stop it with
"Windows protected your PC": click **More info → Run anyway**. The SHA-256 of
each file is in the release notes if you'd like to check the download.

Its options:

- **Start rustdeck when I sign in** (ticked): the same thing as the tray's
  **Start at login**, below.
- **Add streamdeck-cli to my PATH** (unticked): for using `streamdeck-cli`
  from a terminal.

At the end it starts rustdeck. The first time, the rustdeck window opens too;
after that, rustdeck starts quietly in the notification area, and the
Start-menu entry (or a left-click on the icon) opens the window. Run a newer
installer to upgrade: it quits rustdeck first and keeps your config.

The installed copy uses the standard folders (below). If you ran rustdeck
before with `--home DIR` or `RUSTDECK_HOME=DIR` (a build of your own, say), it
won't find that config and starts with a blank deck. Move it over once: quit
rustdeck, copy `DIR\config\*` into `%APPDATA%\rustdeck` and `DIR\data\*` into
`%LOCALAPPDATA%\rustdeck` (set aside anything already there), then start it
again. Or make a backup in *Settings → Backup* with the old setup and restore
it in the new one.

Uninstall from *Settings → Apps → Installed apps*. That removes the programs,
the Start-menu entry, the start-at-login entry and the PATH entry, and leaves
your config (below).

With winget (once a release is published), the same installer runs silently:

```powershell
winget install evulnet.rustdeck
winget install evulnet.rustdeck --custom "/TASKS=autostart,addtopath"   # with the CLI on PATH
```

`winget upgrade evulnet.rustdeck` updates it and `winget uninstall
evulnet.rustdeck` removes it. A silent install doesn't start rustdeck: open it
from the Start menu.

### The tray icon

`rustdeck-tray` shows a small deck icon in the notification area (it may be in
the `^` overflow, so drag it out to keep it visible). Its keys are blue while a
deck is connected and grey when none is.

- **Left-click** opens the rustdeck window.
- **Right-click** shows the deck status, **Start at login**, **Open log** and
  **Quit rustdeck**.

**Start at login** adds a `rustdeck` value under
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, the same place as
*Settings → Apps → Startup*, where you can also turn it off.
`streamdeck-cli autostart enable|disable|status` does the same from a terminal.

### Without the installer

The release also has a zip of the same programs:

1. Unzip it into one folder, for example `%LOCALAPPDATA%\Programs\rustdeck`.
   The programs find each other by sitting in the same folder.
   `streamdeckd.exe` is optional, because the tray app runs the daemon itself.
2. Run `rustdeck-tray.exe` and tick **Start at login** in its menu.

To remove it: untick **Start at login**, quit from the tray menu, then delete
the folder.

Files:

- Config (profiles, settings, token hashes): `%APPDATA%\rustdeck`
- Data (images, backups, logs): `%LOCALAPPDATA%\rustdeck`
- Log: `%LOCALAPPDATA%\rustdeck\logs\streamdeckd.log`. It rotates to
  `streamdeckd.old.log` at startup once it passes 4 MB.

To remove your config too, after uninstalling, delete the two `rustdeck`
folders above (make a backup first in *Settings → Backup*).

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
