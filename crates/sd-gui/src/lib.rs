//! `streamdeck-ui`: the rustdeck configuration GUI (iced, pinned 0.14.0).
//! It talks only to the daemon's local IPC and never opens the device.

pub mod anim;
pub mod app;
pub mod color;
pub mod crop;
pub mod drop;
pub mod form;
pub mod ipc;
pub mod picker;
pub mod single;

pub use app::{App, DevHooks};

pub fn run() -> iced::Result {
    let hooks = DevHooks::from_env();
    // Screenshot runs are headless one-shots; they may run beside a real window.
    let _claim = if hooks.screenshot.is_none() {
        match single::claim(&sd_config::Paths::from_env()) {
            Ok(single::Claim::Running(pid)) => {
                #[cfg(windows)]
                if pid.is_some_and(single::raise) {
                    return Ok(());
                }
                eprintln!(
                    "streamdeck-ui is already open{}",
                    pid.map(|p| format!(" (pid {p})")).unwrap_or_default()
                );
                return Ok(());
            }
            Ok(c) => Some(c),
            // Can't tell (unwritable runtime dir): don't refuse to start.
            Err(e) => {
                eprintln!("single-instance check: {e}");
                None
            }
        }
    } else {
        None
    };
    iced::application(move || App::new(hooks.clone()), App::update, App::view)
        .title(App::title)
        .subscription(App::subscription)
        .theme(|_: &App| iced::Theme::Dark)
        .window_size((1180.0, 760.0))
        // The app decides: it asks first when a key has unapplied changes.
        .exit_on_close_request(false)
        .run()
}
