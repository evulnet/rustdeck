//! One GUI per config. Two windows editing the same profile would overwrite
//! each other's changes, so a second launch brings the open window to the
//! front (Windows) or says where it is, then exits.
//!
//! The claim is an OS file lock on `<runtime>/gui.lock`, released when the
//! process exits for any reason, so a crash never leaves a stale lock.

use std::fs::{File, OpenOptions, TryLockError};
use std::io;

use sd_config::Paths;

pub enum Claim {
    /// We're the only GUI. Keep this alive for the life of the app.
    First(#[allow(dead_code)] File),
    /// Another GUI holds the lock; its process id, if it recorded one.
    Running(Option<u32>),
}

pub fn claim(paths: &Paths) -> io::Result<Claim> {
    std::fs::create_dir_all(&paths.runtime)?;
    let lock = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(paths.runtime.join("gui.lock"))?;
    // The pid lives in its own file: on Windows a locked file can't be read
    // through another handle.
    let pid_file = paths.runtime.join("gui.pid");
    match lock.try_lock() {
        Ok(()) => {
            std::fs::write(&pid_file, std::process::id().to_string())?;
            Ok(Claim::First(lock))
        }
        Err(TryLockError::WouldBlock) => Ok(Claim::Running(
            std::fs::read_to_string(&pid_file)
                .ok()
                .and_then(|s| s.trim().parse().ok()),
        )),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// Bring the other GUI's window to the front. Returns whether one was found.
#[cfg(windows)]
pub fn raise(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        SetForegroundWindow, ShowWindow, GW_OWNER, SW_RESTORE,
    };

    struct Find {
        pid: u32,
        hwnd: HWND,
    }
    unsafe extern "system" fn each(hwnd: HWND, lparam: LPARAM) -> i32 {
        // SAFETY: lparam is the &mut Find passed to EnumWindows below.
        let find = unsafe { &mut *(lparam as *mut Find) };
        let mut owner_pid = 0u32;
        // SAFETY: hwnd comes from EnumWindows; out pointer is valid.
        unsafe { GetWindowThreadProcessId(hwnd, &mut owner_pid) };
        // A visible top-level window (not a tool/owned popup) of that process.
        let top = unsafe { GetWindow(hwnd, GW_OWNER) }.is_null();
        if owner_pid == find.pid && top && unsafe { IsWindowVisible(hwnd) } != 0 {
            find.hwnd = hwnd;
            return 0; // stop
        }
        1
    }

    let mut find = Find {
        pid,
        hwnd: std::ptr::null_mut(),
    };
    // SAFETY: the callback only touches `find`, which outlives the call.
    unsafe { EnumWindows(Some(each), &mut find as *mut Find as LPARAM) };
    if find.hwnd.is_null() {
        return false;
    }
    // SAFETY: a live window handle found above.
    unsafe {
        if IsIconic(find.hwnd) != 0 {
            ShowWindow(find.hwnd, SW_RESTORE);
        }
        SetForegroundWindow(find.hwnd);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_claim_sees_the_first() {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::under(d.path());
        let first = claim(&paths).unwrap();
        assert!(matches!(first, Claim::First(_)));
        match claim(&paths).unwrap() {
            Claim::Running(pid) => assert_eq!(pid, Some(std::process::id())),
            Claim::First(_) => panic!("second claim must not succeed"),
        }
        drop(first);
        assert!(
            matches!(claim(&paths).unwrap(), Claim::First(_)),
            "released when the holder goes away"
        );
    }
}
