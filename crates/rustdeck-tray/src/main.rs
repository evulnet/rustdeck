//! `rustdeck-tray`: runs the rustdeck daemon in the Windows notification area.
//!
//! It hosts `streamdeckd` in-process (so there's one process to start at
//! login, no console window), logs to `<data>/logs/streamdeckd.log`, and its
//! menu shows the deck's status, opens the GUI, toggles "Start at login" (the
//! per-user Run key) and quits. Other OSes run `streamdeckd` as a service
//! instead (`streamdeck-cli autostart enable`).

#![cfg_attr(windows, windows_subsystem = "windows")]

mod elgato;
mod icon;
mod log;
#[cfg(windows)]
mod win;

fn main() -> std::process::ExitCode {
    #[cfg(windows)]
    {
        win::main()
    }
    #[cfg(not(windows))]
    {
        eprintln!(
            "rustdeck-tray is for Windows. Here, run streamdeckd directly, or \
             `streamdeck-cli autostart enable` to start it at login."
        );
        std::process::ExitCode::from(2)
    }
}
