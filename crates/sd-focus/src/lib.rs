//! Which app has the keyboard focus, as a short name: the program's file
//! name without its extension (`firefox`, `Code`, `obs64`). For switching
//! profiles by app.
//!
//! - Windows: the foreground window's process (`GetForegroundWindow`).
//! - Linux: X11 only (`_NET_ACTIVE_WINDOW` and `_NET_WM_PID`, set by every
//!   common window manager; else the window's `WM_CLASS`). A Wayland
//!   session has no common way to ask, so there it finds nothing.
//! - macOS: not yet.

/// Something that can be asked, again and again, which app has the focus.
/// Holds what it needs between calls (the X11 connection).
pub struct Watcher {
    #[cfg(target_os = "linux")]
    x11: Option<linux::X11>,
}

impl Watcher {
    /// `None` when this system can't say (no X display, macOS).
    pub fn new() -> Option<Watcher> {
        #[cfg(windows)]
        return Some(Watcher {});
        #[cfg(target_os = "linux")]
        return linux::X11::connect().map(|x| Watcher { x11: Some(x) });
        #[cfg(not(any(windows, target_os = "linux")))]
        return None;
    }

    /// The focused app's name, if there is one and it can be found.
    pub fn focused(&mut self) -> Option<String> {
        #[cfg(windows)]
        return windows::focused();
        #[cfg(target_os = "linux")]
        return self.x11.as_mut()?.focused();
        #[cfg(not(any(windows, target_os = "linux")))]
        return None;
    }
}

pub use sd_proto::focus::{app_name, same_app};

#[cfg(windows)]
mod windows {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };

    pub fn focused() -> Option<String> {
        // SAFETY: plain Win32 calls; every pointer is to a local that
        // outlives the call, and the process handle is closed once.
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                return None;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == 0 {
                return None;
            }
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
            CloseHandle(h);
            if ok == 0 {
                return None;
            }
            super::app_name(&String::from_utf16_lossy(&buf[..len as usize]))
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt, Window};
    use x11rb::rust_connection::RustConnection;

    pub struct X11 {
        conn: RustConnection,
        root: Window,
        active: Atom,
        pid: Atom,
    }

    impl X11 {
        pub fn connect() -> Option<X11> {
            let (conn, screen) = x11rb::connect(None).ok()?;
            let root = conn.setup().roots.get(screen)?.root;
            let atom = |name: &[u8]| -> Option<Atom> {
                Some(conn.intern_atom(false, name).ok()?.reply().ok()?.atom)
            };
            let (active, pid) = (atom(b"_NET_ACTIVE_WINDOW")?, atom(b"_NET_WM_PID")?);
            Some(X11 {
                conn,
                root,
                active,
                pid,
            })
        }

        fn prop32(&self, win: Window, prop: Atom, ty: AtomEnum) -> Option<u32> {
            let r = self
                .conn
                .get_property(false, win, prop, ty, 0, 1)
                .ok()?
                .reply()
                .ok()?;
            let v = r.value32()?.next();
            v
        }

        pub fn focused(&mut self) -> Option<String> {
            let win = self
                .prop32(self.root, self.active, AtomEnum::WINDOW)
                .filter(|w| *w != 0)?;
            // The process's program, like on Windows; else the window class.
            if let Some(pid) = self.prop32(win, self.pid, AtomEnum::CARDINAL) {
                if let Ok(exe) = std::fs::read_link(format!("/proc/{pid}/exe")) {
                    if let Some(n) = super::app_name(&exe.to_string_lossy()) {
                        return Some(n);
                    }
                }
            }
            let r = self
                .conn
                .get_property(false, win, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 64)
                .ok()?
                .reply()
                .ok()?;
            // "instance\0Class\0": the class.
            let class = r.value.split(|b| *b == 0).nth(1)?;
            let class = String::from_utf8_lossy(class).trim().to_string();
            (!class.is_empty()).then_some(class)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asking_never_panics_even_without_a_display() {
        if let Some(mut w) = Watcher::new() {
            let _ = w.focused();
        }
    }
}
