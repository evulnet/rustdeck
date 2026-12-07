include!("../../packaging/windows/build_icon.rs");

fn main() {
    windows_icon(
        "rustdeck-tray",
        "rustdeck: Stream Deck daemon in the notification area",
    );
}
