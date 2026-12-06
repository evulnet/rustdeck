//! The published JSON Schemas (`docs/schema/`) match the types the daemon
//! reads: regenerate with `UPDATE_SCHEMAS=1 cargo test -p sd-daemon --test
//! schema` after changing them, and look at the diff.

use std::path::PathBuf;

use sd_proto::schemars::{schema_for, Schema};

fn check(name: &str, mut schema: Schema, id: &str) {
    schema.insert(
        "$id".into(),
        format!("https://raw.githubusercontent.com/evulnet/rustdeck/main/docs/schema/{id}").into(),
    );
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/schema")
        .join(id);
    let text = serde_json::to_string_pretty(&schema).unwrap() + "\n";
    if std::env::var_os("UPDATE_SCHEMAS").is_some() {
        std::fs::write(&path, &text).unwrap();
        return;
    }
    let committed = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert!(
        committed == text,
        "{name}: docs/schema/{id} is out of date; run UPDATE_SCHEMAS=1 cargo test -p sd-daemon --test schema"
    );
}

#[test]
fn published_schemas_match_the_types() {
    check(
        "push body",
        schema_for!(sd_proto::TileState),
        "push.schema.json",
    );
    check("look", schema_for!(sd_proto::Look), "look.schema.json");
}

/// The template's example push (integrations/template/AGENTS.md) is one the
/// daemon accepts.
#[test]
fn the_documented_example_push_is_valid() {
    let doc = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../integrations/template/AGENTS.md"),
    )
    .unwrap()
    // A Windows checkout may have CRLF line ends.
    .replace("\r\n", "\n");
    let start = doc.find("```json\n").expect("a json example") + 8;
    let end = start + doc[start..].find("```").unwrap();
    let mut example: serde_json::Value = serde_json::from_str(&doc[start..end]).unwrap();
    // The example's image is a placeholder.
    example.as_object_mut().unwrap().remove("image");
    let state: sd_proto::TileState = serde_json::from_value(example).unwrap();
    state.validate().unwrap();
}
