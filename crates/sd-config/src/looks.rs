//! The look library: the built-in looks, plus `<config>/looks/<name>.toml`
//! (a file with a built-in's name replaces it).

use std::collections::BTreeMap;
use std::path::Path;

use sd_proto::look::{builtin_looks, check_library_name};
use sd_proto::Look;

/// Every look, by name. A file that doesn't parse or validate is skipped,
/// with the reason in `problems`, so one bad file can't blank the deck.
pub fn load(dir: &Path) -> (BTreeMap<String, Look>, Vec<String>) {
    let mut looks = builtin_looks();
    let mut problems = vec![];
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (looks, problems);
    };
    let mut files: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    files.sort();
    for path in files {
        if path.extension().and_then(|e| e.to_str()) != Some("toml") {
            continue;
        }
        let Some(name) = path.file_stem().and_then(|n| n.to_str()) else {
            continue;
        };
        if let Err(e) = check_library_name(name) {
            problems.push(format!("{}: {e}", path.display()));
            continue;
        }
        let parsed = std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|s| toml::from_str::<Look>(&s).map_err(|e| e.to_string()))
            .and_then(|l| l.validate().map(|_| l).map_err(|e| e.to_string()));
        match parsed {
            Ok(l) => {
                looks.insert(name.to_string(), l);
            }
            Err(e) => problems.push(format!("{}: {e}", path.display())),
        }
    }
    (looks, problems)
}

/// Save `look` as `<dir>/<name>.toml`.
pub fn save(dir: &Path, name: &str, look: &Look) -> Result<(), crate::ConfigError> {
    check_library_name(name).map_err(|e| crate::ConfigError::Invalid(e.to_string()))?;
    look.validate()
        .map_err(|e| crate::ConfigError::Invalid(e.to_string()))?;
    std::fs::create_dir_all(dir)?;
    let text = toml::to_string(look).map_err(|e| crate::ConfigError::Parse(e.to_string()))?;
    crate::atomic::write_atomic(&dir.join(format!("{name}.toml")), text.as_bytes())?;
    Ok(())
}

/// Delete `<dir>/<name>.toml` (a built-in look of that name comes back).
pub fn delete(dir: &Path, name: &str) -> Result<(), crate::ConfigError> {
    check_library_name(name).map_err(|e| crate::ConfigError::Invalid(e.to_string()))?;
    let path = dir.join(format!("{name}.toml"));
    if !path.is_file() {
        return Err(crate::ConfigError::NotFound(format!("no look file {name}")));
    }
    std::fs::remove_file(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_add_and_replace_looks_and_bad_ones_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("mine.toml"),
            "[[elements]]\ntype = \"text\"\ntext = \"{value}\"\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("meter.toml"), "bg = \"#112233\"\n").unwrap();
        std::fs::write(dir.path().join("broken.toml"), "elements = 5\n").unwrap();
        std::fs::write(dir.path().join("Bad Name.toml"), "").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "x").unwrap();
        let (looks, problems) = load(dir.path());
        assert!(looks.contains_key("mine"));
        assert!(looks.contains_key("clock"), "built-ins stay");
        assert_eq!(
            looks["meter"].bg.as_deref(),
            Some("#112233"),
            "a file replaces a built-in"
        );
        assert_eq!(problems.len(), 2, "{problems:?}");
        save(dir.path(), "saved", &looks["meter"]).unwrap();
        assert_eq!(load(dir.path()).0["saved"], looks["meter"], "round trip");
        assert!(save(dir.path(), "../x", &looks["meter"]).is_err());
        delete(dir.path(), "saved").unwrap();
        assert!(delete(dir.path(), "saved").is_err());
        let (looks, problems) = load(&dir.path().join("missing"));
        assert!(problems.is_empty() && looks.contains_key("meter"));
    }
}
