include!("../../packaging/windows/build_icon.rs");

fn main() {
    windows_icon("streamdeckd", "rustdeck: Stream Deck daemon");
}
