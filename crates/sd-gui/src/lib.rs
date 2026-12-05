//! `streamdeck-ui`: the rustdeck configuration GUI (iced, pinned 0.14.0).
//! It talks only to the daemon's local IPC and never opens the device.

pub mod anim;
pub mod app;
pub mod crop;
pub mod drop;
pub mod form;
pub mod ipc;

pub use app::{App, DevHooks};

pub fn run() -> iced::Result {
    let hooks = DevHooks::from_env();
    iced::application(move || App::new(hooks.clone()), App::update, App::view)
        .title(App::title)
        .subscription(App::subscription)
        .theme(|_: &App| iced::Theme::Dark)
        .window_size((1180.0, 760.0))
        .run()
}
