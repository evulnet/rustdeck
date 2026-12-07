//! The Windows tray: a plain Win32 message loop on the main thread (tray-icon
//! needs one), the daemon on a tokio runtime alongside it.

use std::io;
use std::os::windows::io::IntoRawHandle;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

use clap::Parser;
use sd_config::{autostart, Paths};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MessageBoxW, SetTimer, TranslateMessage, MB_ICONERROR,
    MB_ICONINFORMATION, MB_OK, MSG, WM_TIMER,
};

/// Start a child process without flashing a console window.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const REFRESH_MS: u32 = 2000;

#[derive(Parser)]
#[command(
    name = "rustdeck-tray",
    version,
    about = "rustdeck in the notification area"
)]
struct Args {
    /// Keep all config/data/runtime files under this directory
    /// (default: the per-user locations, or $RUSTDECK_HOME).
    #[arg(long)]
    home: Option<PathBuf>,
}

pub fn main() -> ExitCode {
    let args = match Args::try_parse() {
        Ok(a) => a,
        Err(e) => {
            // --help / --version land here too; there's no console to print to.
            message(&e.to_string(), !e.use_stderr());
            return ExitCode::from(2);
        }
    };
    // A non-default home is passed on to the GUI and to the login entry.
    let home = args
        .home
        .clone()
        .or_else(|| std::env::var_os("RUSTDECK_HOME").map(PathBuf::from));
    let paths = home
        .clone()
        .map(Paths::under)
        .unwrap_or_else(Paths::from_env);

    let log_path = match crate::log::open(&paths.data.join("logs")) {
        Ok((file, path)) => {
            redirect_output(file);
            path
        }
        Err(e) => {
            message(&format!("rustdeck can't open its log: {e}"), false);
            return ExitCode::FAILURE;
        }
    };
    eprintln!(
        "rustdeck-tray {} - config {}",
        env!("CARGO_PKG_VERSION"),
        paths.config.display()
    );

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("tokio: {e}");
            message(&format!("rustdeck could not start: {e}"), false);
            return ExitCode::FAILURE;
        }
    };
    // No config yet: a first run. Open the window, so a new user isn't left
    // looking for an icon in the notification area.
    let first_run = !paths.config.exists();
    let host = match rt.block_on(host::start(paths)) {
        Ok(h) => h,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            // Started again (the Start-menu shortcut, say): show the window.
            eprintln!("already running; opening the window");
            let mut c = Command::new(sibling("streamdeck-ui.exe"));
            if let Some(h) = &home {
                c.env("RUSTDECK_HOME", h);
            }
            spawn(&mut c, "the rustdeck window");
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("start: {e}");
            message(
                &format!(
                    "rustdeck could not start: {e}\n\nLog: {}",
                    log_path.display()
                ),
                false,
            );
            return ExitCode::FAILURE;
        }
    };

    let code = match Tray::new(home, log_path) {
        Ok(mut tray) => {
            if first_run {
                eprintln!("first run: opening the window");
                tray.open_gui();
            }
            tray.run(&host);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("tray: {e}");
            message(
                &format!("rustdeck could not create its tray icon: {e}"),
                false,
            );
            ExitCode::FAILURE
        }
    };
    eprintln!("shutting down");
    host.shutdown();
    // Give the device thread a moment to reset the deck to its logo.
    // (The timer must be created inside the runtime, so inside the async block.)
    rt.block_on(async { tokio::time::sleep(std::time::Duration::from_millis(300)).await });
    code
}

struct Tray {
    icon: TrayIcon,
    status: MenuItem,
    open: MenuItem,
    autostart: CheckMenuItem,
    log: MenuItem,
    quit: MenuItem,
    home: Option<PathBuf>,
    log_path: PathBuf,
    shown: Option<host::Status>,
    /// Elgato's app was running at the last refresh.
    elgato: bool,
}

impl Tray {
    fn new(home: Option<PathBuf>, log_path: PathBuf) -> Result<Tray, String> {
        let status = MenuItem::new("Starting…", false, None);
        let open = MenuItem::new("Open rustdeck", true, None);
        let autostart = CheckMenuItem::new(
            "Start at login",
            true,
            autostart::is_enabled().unwrap_or(false),
            None,
        );
        let log = MenuItem::new("Open log", true, None);
        let quit = MenuItem::new("Quit rustdeck", true, None);
        let menu = Menu::new();
        menu.append_items(&[
            &status,
            &PredefinedMenuItem::separator(),
            &open,
            &autostart,
            &log,
            &PredefinedMenuItem::separator(),
            &quit,
        ])
        .map_err(|e| e.to_string())?;
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            // Left click opens the GUI; the menu is on the right button.
            .with_menu_on_left_click(false)
            .with_tooltip("rustdeck")
            .with_icon(icon(false)?)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Tray {
            icon,
            status,
            open,
            autostart,
            log,
            quit,
            home,
            log_path,
            shown: None,
            elgato: false,
        })
    }

    /// Pump messages until Quit.
    fn run(&mut self, host: &host::Host) {
        // A thread timer: WM_TIMER wakes GetMessageW so the status refreshes.
        // SAFETY: no window, no callback; the timer lives as long as the thread.
        unsafe { SetTimer(std::ptr::null_mut(), 0, REFRESH_MS, None) };
        self.refresh(host);
        // SAFETY: MSG is plain data; zeroed is a valid initial value.
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        loop {
            // SAFETY: standard message pump on the thread that owns the tray window.
            let r = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
            if r == 0 || r == -1 {
                return;
            }
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            while let Ok(ev) = MenuEvent::receiver().try_recv() {
                if ev.id == *self.quit.id() {
                    return;
                } else if ev.id == *self.open.id() {
                    self.open_gui();
                } else if ev.id == *self.autostart.id() {
                    self.toggle_autostart();
                } else if ev.id == *self.log.id() {
                    spawn(Command::new("notepad.exe").arg(&self.log_path), "the log");
                }
            }
            while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = ev
                {
                    self.open_gui();
                }
            }
            if msg.message == WM_TIMER {
                self.refresh(host);
            }
        }
    }

    fn refresh(&mut self, host: &host::Host) {
        let now = host.status();
        let elgato = crate::elgato::running();
        if elgato && !self.elgato {
            eprintln!("Elgato's Stream Deck app is running");
            // Off the message loop, so the tray keeps working meanwhile.
            std::thread::spawn(|| {
                message(
                    "Elgato's Stream Deck app is running too. Both drive the deck at once: \
                     keys flicker between them and presses go to both.\n\n\
                     Quit it (right-click its icon in the notification area → Quit), and \
                     turn off its own start at login, to use rustdeck.",
                    true,
                )
            });
        }
        if self.shown.as_ref() == Some(&now) && elgato == self.elgato {
            return;
        }
        self.elgato = elgato;
        let line = match (&now.device, elgato) {
            (_, true) => "Elgato's Stream Deck app is running: quit it".into(),
            (Some(model), false) => format!("{model} connected"),
            (None, false) => "No Stream Deck connected".into(),
        };
        self.status.set_text(&line);
        let _ = self.icon.set_tooltip(Some(format!("rustdeck: {line}")));
        if let Ok(i) = icon(now.device.is_some()) {
            let _ = self.icon.set_icon(Some(i));
        }
        self.shown = Some(now);
    }

    fn open_gui(&self) {
        let exe = sibling("streamdeck-ui.exe");
        let mut c = Command::new(&exe);
        if let Some(h) = &self.home {
            c.env("RUSTDECK_HOME", h);
        }
        spawn(&mut c, "the rustdeck window");
    }

    fn toggle_autostart(&self) {
        let want = !autostart::is_enabled().unwrap_or(false);
        let result = if want {
            std::env::current_exe().and_then(|exe| {
                autostart::enable(
                    &autostart::Entry::new(exe, self.home.as_deref()),
                    &self.log_path,
                )
            })
        } else {
            autostart::disable().map(|_| "rustdeck won't start at login".into())
        };
        match result {
            Ok(note) => eprintln!("autostart: {note}"),
            Err(e) => {
                eprintln!("autostart: {e}");
                message(&format!("Couldn't change Start at login: {e}"), false);
            }
        }
        // Show the real state, whatever the menu toggled itself to.
        self.autostart
            .set_checked(autostart::is_enabled().unwrap_or(false));
    }
}

fn icon(connected: bool) -> Result<Icon, String> {
    Icon::from_rgba(
        crate::icon::rgba(connected),
        crate::icon::SIZE,
        crate::icon::SIZE,
    )
    .map_err(|e| e.to_string())
}

/// A file next to this executable.
fn sibling(name: &str) -> PathBuf {
    std::env::current_exe()
        .map(|p| p.with_file_name(name))
        .unwrap_or_else(|_| PathBuf::from(name))
}

fn spawn(c: &mut Command, what: &str) {
    if let Err(e) = c.creation_flags(CREATE_NO_WINDOW).spawn() {
        eprintln!("open {what}: {e}");
        message(&format!("Couldn't open {what}: {e}"), false);
    }
}

/// Send this process's stdout and stderr to `file`. A windows-subsystem app
/// has none, and Rust's std looks the handle up on every write.
fn redirect_output(file: std::fs::File) {
    let h = file.into_raw_handle();
    // SAFETY: `h` is a valid handle we own and deliberately leak for the
    // process's lifetime.
    unsafe {
        SetStdHandle(STD_ERROR_HANDLE, h);
        SetStdHandle(STD_OUTPUT_HANDLE, h);
    }
}

fn message(text: &str, info: bool) {
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (text, title) = (wide(text), wide("rustdeck"));
    let flags = MB_OK
        | if info {
            MB_ICONINFORMATION
        } else {
            MB_ICONERROR
        };
    // SAFETY: NUL-terminated UTF-16 strings; no owner window.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), flags) };
}

#[cfg(feature = "daemon")]
mod host {
    use super::*;

    #[derive(Debug, Clone, PartialEq)]
    pub struct Status {
        pub device: Option<String>,
    }

    pub struct Host(sd_daemon::Running);

    pub async fn start(paths: Paths) -> io::Result<Host> {
        sd_daemon::start(sd_daemon::Options {
            paths,
            mock: Vec::new(),
            mock_dump: None,
            ipc: sd_daemon::IpcMode::platform_default(),
        })
        .await
        .map(Host)
    }

    impl Host {
        pub fn status(&self) -> Status {
            let c = self.0.daemon.core();
            let attached: Vec<String> = c
                .decks
                .iter()
                .filter(|d| d.device.is_some())
                .map(|d| c.deck_info(d).label())
                .collect();
            Status {
                device: match attached.len() {
                    0 => None,
                    1 => c
                        .decks
                        .iter()
                        .find_map(|d| d.device.as_ref().map(|s| s.model.clone())),
                    n => Some(format!("{n} decks")),
                },
            }
        }

        pub fn shutdown(self) {
            self.0.shutdown();
        }
    }
}

/// Without the daemon (type-checking only): starting always fails.
#[cfg(not(feature = "daemon"))]
mod host {
    use super::*;

    #[derive(Debug, Clone, PartialEq)]
    pub struct Status {
        pub device: Option<String>,
    }

    pub struct Host;

    pub async fn start(_paths: Paths) -> io::Result<Host> {
        Err(io::Error::other("built without the daemon feature"))
    }

    impl Host {
        pub fn status(&self) -> Status {
            Status { device: None }
        }

        pub fn shutdown(self) {}
    }
}
