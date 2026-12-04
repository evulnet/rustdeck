//! Shared types (Profile, Tile, Action, TileState, API). See PLAN.md §3.

#[cfg(test)]
mod tests {
    #[derive(PartialEq, Debug)]
    struct TileId(&'static str);

    #[test]
    fn workspace_smoke() {
        assert_eq!(TileId("nas.disk_free"), TileId("nas.disk_free")); // real type tests at M1
    }
}
