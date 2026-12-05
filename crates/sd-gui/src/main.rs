// Release builds on Windows get no console window (debug builds keep one for output).
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() -> iced::Result {
    sd_gui::run()
}
