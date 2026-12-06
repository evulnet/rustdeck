//! Validated identifiers. Each is checked on deserialize, so a value of these
//! types is always safe to use in a file name or URL path.

use serde::{Deserialize, Deserializer, Serialize};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdError(pub String);

impl std::fmt::Display for IdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for IdError {}

macro_rules! id_type {
    ($(#[$m:meta])* $name:ident, $check:expr) => {
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new(s: impl Into<String>) -> Result<Self, IdError> {
                let s = s.into();
                let check: fn(&str) -> Result<(), String> = $check;
                check(&s).map_err(IdError)?;
                Ok($name(s))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl std::str::FromStr for $name {
            type Err = IdError;
            fn from_str(s: &str) -> Result<Self, IdError> {
                $name::new(s)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                $name::new(String::deserialize(d)?).map_err(serde::de::Error::custom)
            }
        }
    };
}

id_type!(
    /// Live tile id, e.g. `nas.disk`: 1–64 of `[A-Za-z0-9._-]`, not starting with `.`.
    TileId,
    |s| {
        let ok = (1..=64).contains(&s.len())
            && !s.starts_with('.')
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
        if ok {
            Ok(())
        } else {
            Err(format!(
                "bad tile id {s:?}: 1-64 of [A-Za-z0-9._-], not starting with '.'"
            ))
        }
    }
);

id_type!(
    /// Profile name, used as the file stem: 1–64 of `[a-z0-9_-]`.
    ProfileName,
    |s| {
        let ok = (1..=64).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b));
        if ok {
            Ok(())
        } else {
            Err(format!("bad profile name {s:?}: 1-64 of [a-z0-9_-]"))
        }
    }
);

id_type!(
    /// Content-addressed asset: `<64 lowercase hex sha256>.<png|jpg|gif|svg>`.
    AssetId,
    |s| {
        let ok = match s.split_once('.') {
            Some((hash, ext)) => {
                hash.len() == 64
                    && hash
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                    && matches!(ext, "png" | "jpg" | "gif" | "svg")
            }
            None => false,
        };
        if ok {
            Ok(())
        } else {
            Err(format!(
                "bad asset id {s:?}: <sha256 hex>.<png|jpg|gif|svg>"
            ))
        }
    }
);

#[cfg(feature = "schema")]
impl schemars::JsonSchema for AssetId {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "AssetId".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "pattern": "^[0-9a-f]{64}\\.(png|jpg|gif|svg)$",
            "description": "An image in the deck's asset store: its SHA-256 and extension.",
        })
    }
}

impl AssetId {
    pub fn extension(&self) -> &str {
        self.0.rsplit('.').next().unwrap_or("")
    }

    pub fn is_gif(&self) -> bool {
        self.extension() == "gif"
    }
}

impl Default for ProfileName {
    fn default() -> Self {
        ProfileName("default".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_ids() {
        for ok in ["nas.disk", "a", "backup-status_2", &"x".repeat(64)] {
            assert!(TileId::new(ok).is_ok(), "{ok}");
        }
        for bad in ["", ".hidden", "a/b", "a b", "..", &"x".repeat(65), "ü"] {
            assert!(TileId::new(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn profile_names_are_lowercase_file_safe() {
        assert!(ProfileName::new("work-2").is_ok());
        for bad in ["Work", "a.b", "../x", "", "con fig"] {
            assert!(ProfileName::new(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn asset_ids() {
        let h = "a".repeat(64);
        assert!(AssetId::new(format!("{h}.png")).is_ok());
        assert!(AssetId::new(format!("{h}.gif")).unwrap().is_gif());
        for bad in [
            format!("{h}.exe"),
            format!("{}.png", "A".repeat(64)),
            h.clone(),
            "../../etc.png".into(),
        ] {
            assert!(AssetId::new(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn deserialize_validates() {
        let r: Result<TileId, _> = serde_json::from_str("\"../x\"");
        assert!(r.is_err());
    }
}
