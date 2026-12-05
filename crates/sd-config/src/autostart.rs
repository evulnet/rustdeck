//! Start rustdeck when the user logs in. Per-user only, never system-wide:
//!
//! - Windows: a value named `rustdeck` under
//!   `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, which runs the tray app.
//! - Linux: a systemd user unit, `~/.config/systemd/user/rustdeck.service`,
//!   enabled with `systemctl --user enable`. It runs `streamdeckd`.
//! - macOS: a LaunchAgent, `~/Library/LaunchAgents/net.evulnet.rustdeck.plist`,
//!   running `streamdeckd`. (Written for, not yet run on a Mac.)
//!
//! The text of each entry is built by pure functions, tested on every OS.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

/// What to run at login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

impl Entry {
    /// `program`, plus `--home DIR` when `home` is set (a non-default
    /// `RUSTDECK_HOME`, which a login entry can't pass as an environment variable).
    pub fn new(program: PathBuf, home: Option<&Path>) -> Entry {
        let mut args = Vec::new();
        if let Some(h) = home {
            args.push("--home".into());
            args.push(h.as_os_str().to_owned());
        }
        Entry { program, args }
    }

    fn parts(&self) -> io::Result<Vec<String>> {
        std::iter::once(self.program.as_os_str())
            .chain(self.args.iter().map(|a| a.as_os_str()))
            .map(|s| {
                s.to_str().map(str::to_owned).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "path is not valid Unicode")
                })
            })
            .collect()
    }
}

pub const WINDOWS_RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const WINDOWS_VALUE: &str = "rustdeck";
pub const SYSTEMD_UNIT: &str = "rustdeck.service";
pub const LAUNCHD_LABEL: &str = "net.evulnet.rustdeck";

/// A Windows command line: every part double-quoted. Paths can't contain `"`
/// on Windows, so no escaping is needed, but refuse one rather than misquote.
/// A trailing backslash would escape the closing quote, so it is doubled.
pub fn windows_command_line(e: &Entry) -> io::Result<String> {
    let parts = e.parts()?;
    if parts.iter().any(|p| p.contains('"')) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a path contains a double quote",
        ));
    }
    Ok(parts
        .iter()
        .map(|p| {
            let tail = p.len() - p.trim_end_matches('\\').len();
            format!("\"{p}{}\"", "\\".repeat(tail))
        })
        .collect::<Vec<_>>()
        .join(" "))
}

/// One systemd `ExecStart` word: quoted, with `\`, `"`, `%` and `$` escaped.
fn systemd_word(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '%' => out.push_str("%%"),
            '$' => out.push_str("$$"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn systemd_unit(e: &Entry) -> io::Result<String> {
    let exec = e
        .parts()?
        .iter()
        .map(|p| systemd_word(p))
        .collect::<Vec<_>>()
        .join(" ");
    Ok(format!(
        "# Written by `streamdeck-cli autostart enable`. Remove with `autostart disable`.\n\
         [Unit]\n\
         Description=rustdeck Stream Deck daemon\n\
         After=graphical-session.target\n\
         \n\
         [Service]\n\
         ExecStart={exec}\n\
         Restart=on-failure\n\
         RestartSec=5\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n"
    ))
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn launchd_plist(e: &Entry, log: &Path) -> io::Result<String> {
    let args: String = e
        .parts()?
        .iter()
        .map(|p| format!("    <string>{}</string>\n", xml_escape(p)))
        .collect();
    let log = xml_escape(&log.to_string_lossy());
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{LAUNCHD_LABEL}</string>
  <key>ProgramArguments</key>
  <array>
{args}  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key>
    <false/>
  </dict>
  <key>StandardErrorPath</key>
  <string>{log}</string>
</dict>
</plist>
"#
    ))
}

/// Where the login entry lives, for messages.
pub fn location() -> String {
    #[cfg(windows)]
    {
        format!(r"HKCU\{WINDOWS_RUN_KEY}\{WINDOWS_VALUE}")
    }
    #[cfg(not(windows))]
    {
        unit_file().display().to_string()
    }
}

#[cfg(not(windows))]
fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(target_os = "macos")]
fn unit_file() -> PathBuf {
    home().join(format!("Library/LaunchAgents/{LAUNCHD_LABEL}.plist"))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn unit_file() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".config"))
        .join("systemd/user")
        .join(SYSTEMD_UNIT)
}

/// Whether a login entry is installed.
pub fn is_enabled() -> io::Result<bool> {
    #[cfg(windows)]
    {
        Ok(win::get()?.is_some())
    }
    #[cfg(not(windows))]
    {
        Ok(unit_file().exists())
    }
}

/// Install (or replace) the login entry. Returns a note for the user.
/// `log` is where the macOS agent sends stderr (other OSes ignore it).
pub fn enable(e: &Entry, log: &Path) -> io::Result<String> {
    #[cfg(windows)]
    {
        let _ = log;
        win::set(&windows_command_line(e)?)?;
        Ok(format!("rustdeck will start at login ({})", location()))
    }
    #[cfg(target_os = "macos")]
    {
        write_file(&unit_file(), &launchd_plist(e, log)?)?;
        Ok(format!(
            "wrote {}; it loads at next login (now: launchctl load {0})",
            unit_file().display()
        ))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = log;
        write_file(&unit_file(), &systemd_unit(e)?)?;
        systemctl(&["daemon-reload"])?;
        systemctl(&["enable", SYSTEMD_UNIT])?;
        Ok(format!(
            "wrote and enabled {}; it starts at next login \
             (now: systemctl --user start {SYSTEMD_UNIT})",
            unit_file().display()
        ))
    }
}

/// Remove the login entry. Returns whether there was one.
pub fn disable() -> io::Result<bool> {
    #[cfg(windows)]
    {
        win::delete()
    }
    #[cfg(not(windows))]
    {
        let f = unit_file();
        if !f.exists() {
            return Ok(false);
        }
        #[cfg(not(target_os = "macos"))]
        systemctl(&["disable", SYSTEMD_UNIT])?;
        std::fs::remove_file(&f)?;
        #[cfg(not(target_os = "macos"))]
        systemctl(&["daemon-reload"])?;
        Ok(true)
    }
}

#[cfg(not(windows))]
fn write_file(path: &Path, text: &str) -> io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    crate::atomic::write_atomic(path, text.as_bytes())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn systemctl(args: &[&str]) -> io::Result<()> {
    let st = std::process::Command::new("systemctl")
        .arg("--user")
        .args(args)
        .status()
        .map_err(|e| io::Error::other(format!("systemctl: {e}")))?;
    if st.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "systemctl --user {} failed ({st})",
            args.join(" ")
        )))
    }
}

#[cfg(windows)]
mod win {
    use std::io;

    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
    };

    use super::{WINDOWS_RUN_KEY, WINDOWS_VALUE};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn check(code: u32) -> io::Result<()> {
        if code == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(code as i32))
        }
    }

    pub fn get() -> io::Result<Option<String>> {
        let (key, name) = (wide(WINDOWS_RUN_KEY), wide(WINDOWS_VALUE));
        let mut buf = vec![0u16; 2048];
        let mut len = (buf.len() * 2) as u32;
        // SAFETY: valid NUL-terminated strings; `len` is the buffer size in bytes.
        let code = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut len,
            )
        };
        if code == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        check(code)?;
        let chars = (len as usize / 2).saturating_sub(1);
        Ok(Some(String::from_utf16_lossy(&buf[..chars.min(buf.len())])))
    }

    pub fn set(command_line: &str) -> io::Result<()> {
        let (key, name, data) = (
            wide(WINDOWS_RUN_KEY),
            wide(WINDOWS_VALUE),
            wide(command_line),
        );
        // SAFETY: valid NUL-terminated strings; size in bytes includes the NUL.
        check(unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        })
    }

    pub fn delete() -> io::Result<bool> {
        let (key, name) = (wide(WINDOWS_RUN_KEY), wide(WINDOWS_VALUE));
        // SAFETY: valid NUL-terminated strings.
        let code = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
        if code == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        check(code).map(|()| true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(program: &str, home: Option<&str>) -> Entry {
        Entry::new(PathBuf::from(program), home.map(Path::new))
    }

    #[test]
    fn windows_command_line_quotes_every_part() {
        let e = entry(
            r"C:\Program Files\rustdeck\rustdeck-tray.exe",
            Some(r"D:\deck home\"),
        );
        assert_eq!(
            windows_command_line(&e).unwrap(),
            r#""C:\Program Files\rustdeck\rustdeck-tray.exe" "--home" "D:\deck home\\""#
        );
        assert!(windows_command_line(&entry(r#"C:\a"b.exe"#, None)).is_err());
    }

    #[test]
    fn systemd_unit_escapes_exec_start() {
        let u = systemd_unit(&entry(
            "/opt/rust deck/streamdeckd",
            Some("/srv/deck/100%$x"),
        ))
        .unwrap();
        assert!(
            u.contains(r#"ExecStart="/opt/rust deck/streamdeckd" "--home" "/srv/deck/100%%$$x""#),
            "{u}"
        );
        assert!(u.contains("WantedBy=default.target"));
    }

    #[test]
    fn launchd_plist_lists_arguments() {
        let p = launchd_plist(
            &entry("/Applications/r&d/streamdeckd", None),
            Path::new("/tmp/log"),
        )
        .unwrap();
        assert!(p.contains("<string>/Applications/r&amp;d/streamdeckd</string>"));
        assert!(p.contains("<string>net.evulnet.rustdeck</string>"));
        assert!(!p.contains("--home"));
    }
}
