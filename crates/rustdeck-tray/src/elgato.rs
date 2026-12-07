//! Is Elgato's Stream Deck app running? Both it and rustdeck can open the
//! deck (the HID driver shares it), and then they fight: keys flicker
//! between the two and presses go to both. The tray says so.

#![cfg_attr(not(windows), allow(dead_code))]

/// Elgato's app (`C:\Program Files\Elgato\StreamDeck\StreamDeck.exe`).
const EXE: &str = "streamdeck.exe";

/// Whether a process's exe name is Elgato's app.
pub fn is_elgato(exe: &str) -> bool {
    exe.eq_ignore_ascii_case(EXE)
}

/// Whether Elgato's app is running now (false if processes can't be listed).
#[cfg(windows)]
pub fn running() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    // SAFETY: a process snapshot, walked with a correctly sized entry, then closed.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut e = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = false;
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        while ok && !found {
            let len = e
                .szExeFile
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(e.szExeFile.len());
            found = is_elgato(&String::from_utf16_lossy(&e.szExeFile[..len]));
            ok = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_elgatos_app_counts() {
        assert!(is_elgato("StreamDeck.exe"));
        assert!(is_elgato("streamdeck.exe"));
        assert!(!is_elgato("rustdeck-tray.exe"));
        assert!(!is_elgato("streamdeck-ui.exe"), "ours");
        assert!(!is_elgato("streamdeckd.exe"), "ours");
    }
}
