//! The tray app has no console, so the daemon's output goes to a file.

#![cfg_attr(not(windows), allow(dead_code))]

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

pub const FILE: &str = "streamdeckd.log";
/// At startup, a log bigger than this becomes `streamdeckd.old.log`
/// (replacing any older one), so the logs stay under about 2 × this size.
pub const ROTATE_BYTES: u64 = 4 * 1024 * 1024;

/// Open `<dir>/streamdeckd.log` for appending, rotating it first if it's big.
pub fn open(dir: &Path) -> io::Result<(File, PathBuf)> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(FILE);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > ROTATE_BYTES) {
        std::fs::rename(&path, dir.join("streamdeckd.old.log"))?;
    }
    let f = OpenOptions::new().create(true).append(true).open(&path)?;
    Ok((f, path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn appends_and_rotates_when_big() {
        let d = tempfile::tempdir().unwrap();
        let (mut f, p) = open(d.path()).unwrap();
        writeln!(f, "one").unwrap();
        drop(f);
        let (mut f, _) = open(d.path()).unwrap();
        writeln!(f, "two").unwrap();
        drop(f);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "one\ntwo\n");

        std::fs::write(&p, vec![b'x'; ROTATE_BYTES as usize + 1]).unwrap();
        let (_f, p) = open(d.path()).unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().len(), 0);
        assert_eq!(
            std::fs::metadata(d.path().join("streamdeckd.old.log"))
                .unwrap()
                .len(),
            ROTATE_BYTES + 1
        );
    }
}
