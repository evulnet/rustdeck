# sysmon → rustdeck

Put another machine's CPU, memory and disk use on Stream Deck keys, looking
exactly like the deck machine's own: two small scripts push the same values
the built-in CPU, memory and disk sources produce, so the built-in `meter`
and `disk` looks, and the same rules ("yellow at 75 %, red at 95 %"), work
on them unchanged.

| script | for | needs |
|---|---|---|
| `sysmon.sh` | Linux | `sh`, `awk`, `df`, `curl` (reads `/proc`) |
| `sysmon.ps1` | Windows | Windows PowerShell 5.1 or PowerShell 7 |

Each run pushes three tiles (more with extra disks), then exits:

| tile id | title | `value` | fields |
|---|---|---|---|
| `sys.<host>.cpu` | CPU | % busy | `percent` |
| `sys.<host>.mem` | RAM | % in use | `percent`, `used`, `total`, `free`, `detail` ("9.8 GB of 16.0 GB"), `used_gb`, `total_gb`, `free_gb` (numbers) |
| `sys.<host>.disk` | Disk | **% free** | `free`, `total`, `used`, `free_percent`, `used_percent`, `percent` (= used), `detail`, `free_gb`, `total_gb`, `used_gb` (numbers) |
| `sys.<host>.disk-<name>` | the mount / drive | % free | as above, for each extra disk |

`<host>` is the machine's short name in lowercase. The scripts only read
system counters and push tile state; rustdeck's LAN API can't run anything.

## Set it up

1. **On the deck's machine**, let the other machine in and make a token
   scoped to its tiles:

   ```bash
   streamdeck-cli lan --listen 0.0.0.0:20520 --allow 192.0.2.7
   streamdeck-cli token create --label nas-sysmon --scope 'sys.nas.*'
   ```

   (or GUI → Settings → LAN API, and Tokens). The token is shown once.
   Windows may also need a firewall rule for port 20520.

2. **On the other machine**, copy the script and save the token in a file
   only you can read, then try it:

   Linux:

   ```bash
   install -m 755 sysmon.sh ~/.local/bin/rustdeck-sysmon
   (umask 077; echo 'sd1_…' > ~/.config/rustdeck-sysmon.token)
   ~/.local/bin/rustdeck-sysmon --print       # what it would send
   RUSTDECK_URL=http://192.0.2.5:20520 RUSTDECK_TOKEN_FILE=~/.config/rustdeck-sysmon.token \
     ~/.local/bin/rustdeck-sysmon               # one push; silent when it works
   ```

   Windows (PowerShell):

   ```powershell
   Set-Content -NoNewline $env:USERPROFILE\.rustdeck-sysmon.token 'sd1_…'
   powershell -ExecutionPolicy Bypass -File .\sysmon.ps1 -Print
   powershell -ExecutionPolicy Bypass -File .\sysmon.ps1 -Url http://192.0.2.5:20520 `
     -TokenFile $env:USERPROFILE\.rustdeck-sysmon.token
   ```

   A failed push says why ("token rejected", "token scope doesn't cover …",
   "a built-in source on the deck feeds …") and exits 1.

3. **Run it on a schedule** (below).

4. **On the deck**: GUI → Live tiles → Incoming → `sys.nas.mem` → *Put on
   key…*, then in the key's Look section pick `meter` (`disk` for a disk).
   Add rules such as *When* `percent` *number between* 75 and (empty) →
   look colour `accent` yellow, and 95 → red. Set *Grey out after* to a few
   minutes, so the key shows when the machine stops reporting.

## Schedules

**cron** (every minute):

```cron
* * * * * RUSTDECK_URL=http://192.0.2.5:20520 RUSTDECK_TOKEN_FILE=$HOME/.config/rustdeck-sysmon.token $HOME/.local/bin/rustdeck-sysmon
```

**systemd** (user units, every 30 s): `~/.config/systemd/user/rustdeck-sysmon.service`

```ini
[Unit]
Description=Push CPU, memory and disk use to rustdeck

[Service]
Type=oneshot
Environment=RUSTDECK_URL=http://192.0.2.5:20520
Environment=RUSTDECK_TOKEN_FILE=%h/.config/rustdeck-sysmon.token
ExecStart=%h/.local/bin/rustdeck-sysmon
```

and `~/.config/systemd/user/rustdeck-sysmon.timer`

```ini
[Unit]
Description=Push CPU, memory and disk use to rustdeck every 30 s

[Timer]
OnBootSec=30s
OnUnitActiveSec=30s
AccuracySec=5s

[Install]
WantedBy=timers.target
```

then `systemctl --user daemon-reload && systemctl --user enable --now
rustdeck-sysmon.timer` (and `loginctl enable-linger` to keep it running
while you're logged out).

**Or one long-running process**: `rustdeck-sysmon --loop 15` (Windows:
`-Every 15`) pushes every 15 s until stopped.

**Windows Task Scheduler** (every minute, from an elevated PowerShell if it
should run while you're logged out):

```powershell
$a = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument `
  "-NoProfile -WindowStyle Hidden -ExecutionPolicy Bypass -File $env:USERPROFILE\rustdeck\sysmon.ps1 -Url http://192.0.2.5:20520 -TokenFile $env:USERPROFILE\.rustdeck-sysmon.token"
$t = New-ScheduledTaskTrigger -Once -At (Get-Date) -RepetitionInterval (New-TimeSpan -Minutes 1)
Register-ScheduledTask -TaskName 'rustdeck sysmon' -Action $a -Trigger $t
```

## Options

| Linux (environment) | Windows (parameter) | default |
|---|---|---|
| `RUSTDECK_URL` | `-Url` | required |
| `RUSTDECK_TOKEN_FILE` / `RUSTDECK_TOKEN` | `-TokenFile` / `-Token` | required |
| `RUSTDECK_PIN` (HTTPS, self-signed: the pin) | none: HTTPS only with a certificate Windows trusts | none |
| `SYSMON_PREFIX` | `-Prefix` | `sys.<host>` |
| `SYSMON_DISKS="/ /srv"` | `-Disks C:,D:` | `/` / `C:` |
| `SYSMON_NAME=nas` (titles "nas CPU", …) | `-Name nas` | none |
| `--print` | `-Print` | push |
| `--loop SECONDS` | `-Every SECONDS` | run once |

On Linux the token goes to `curl` on its standard input, so other users can't
see it in the process list.

If the deck serves HTTPS (`streamdeck-cli lan --tls on`), use an `https://`
URL. With its self-signed certificate, give `sysmon.sh` the pin that
`streamdeck-cli lan` prints (`RUSTDECK_PIN='sha256//…'`); curl then checks the
key against it. `sysmon.ps1` can't check a pin, so on Windows HTTPS works
only with your own certificate that Windows trusts (`--tls-cert`).

Status: `sysmon.sh` is tested against a real daemon in the test suite
(`the_sysmon_script_pushes_what_the_builtin_sources_do`); `sysmon.ps1`'s
readings were checked with `-Print` on Windows 11 (PowerShell 5.1), but a
push from Windows hasn't been tried yet.
