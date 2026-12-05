//! Dropping an image file onto a key.
//!
//! winit 0.30 (under iced 0.14) reports a file drag and drop with no cursor
//! position, and the window gets no mouse moves while the drag is going on.
//! So the drop target is found by asking the OS where the cursor is (Windows
//! only for now) and matching that against the key containers' bounds.
//! Where the cursor can't be read, the app asks which key the file goes on.

use iced::advanced::widget::operation::Outcome;
use iced::advanced::widget::{self, Operation};
use iced::widget::Id;
use iced::{Point, Rectangle, Task};

/// The container id of key `k` in the grid.
pub fn key_id(k: u8) -> Id {
    Id::from(format!("rustdeck-key-{k}"))
}

/// Collects the bounds of the key containers (keys `0..count`).
struct KeyBounds {
    ids: Vec<(u8, Id)>,
    found: Vec<(u8, Rectangle)>,
}

impl Operation<Vec<(u8, Rectangle)>> for KeyBounds {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<Vec<(u8, Rectangle)>>)) {
        operate(self);
    }

    fn container(&mut self, id: Option<&widget::Id>, bounds: Rectangle) {
        let Some(id) = id else { return };
        if let Some((k, _)) = self.ids.iter().find(|(_, i)| i == id) {
            self.found.push((*k, bounds));
        }
    }

    fn finish(&self) -> Outcome<Vec<(u8, Rectangle)>> {
        Outcome::Some(self.found.clone())
    }
}

/// The key whose bounds contain `p`.
pub fn key_at(bounds: &[(u8, Rectangle)], p: Point) -> Option<u8> {
    bounds.iter().find(|(_, b)| b.contains(p)).map(|(k, _)| *k)
}

/// The key under the cursor right now, if the platform lets us read the
/// cursor during a file drag (`None` otherwise, or when not over a key).
pub fn key_under_cursor(key_count: u8) -> Task<Option<u8>> {
    if !cursor_supported() {
        return Task::done(None);
    }
    iced::window::latest()
        .then(|id| match id {
            None => Task::done(None),
            Some(id) => iced::window::scale_factor(id).then(move |scale| {
                iced::window::run(id, move |w| {
                    cursor_in_window(w).map(|(x, y)| Point::new(x / scale, y / scale))
                })
            }),
        })
        .then(move |cursor| match cursor {
            None => Task::done(None),
            Some(p) => widget::operate(KeyBounds {
                ids: (0..key_count).map(|k| (k, key_id(k))).collect(),
                found: Vec::new(),
            })
            .map(move |b| key_at(&b, p)),
        })
}

/// Whether [`key_under_cursor`] can ever find a key on this platform.
pub const fn cursor_supported() -> bool {
    cfg!(windows)
}

/// The cursor in the window's client area, in physical pixels.
#[cfg(windows)]
fn cursor_in_window(w: &dyn iced::window::Window) -> Option<(f32, f32)> {
    use iced::window::raw_window_handle::RawWindowHandle;
    use windows_sys::Win32::Foundation::{HWND, POINT};
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;

    let RawWindowHandle::Win32(h) = w.window_handle().ok()?.as_raw() else {
        return None;
    };
    let hwnd = h.hwnd.get() as HWND;
    let mut pt = POINT { x: 0, y: 0 };
    // SAFETY: plain Win32 calls with a valid out-pointer and the window's own
    // handle, which stays valid for the duration of this callback.
    unsafe {
        if GetCursorPos(&mut pt) == 0 || ScreenToClient(hwnd, &mut pt) == 0 {
            return None;
        }
    }
    Some((pt.x as f32, pt.y as f32))
}

#[cfg(not(windows))]
fn cursor_in_window(_w: &dyn iced::window::Window) -> Option<(f32, f32)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_test_finds_the_key_under_a_point() {
        let b = vec![
            (
                0,
                Rectangle::new(Point::new(10.0, 10.0), [90.0, 90.0].into()),
            ),
            (
                1,
                Rectangle::new(Point::new(108.0, 10.0), [90.0, 90.0].into()),
            ),
        ];
        assert_eq!(key_at(&b, Point::new(50.0, 50.0)), Some(0));
        assert_eq!(key_at(&b, Point::new(150.0, 99.0)), Some(1));
        // The gap between keys and outside the grid are no key.
        assert_eq!(key_at(&b, Point::new(104.0, 50.0)), None);
        assert_eq!(key_at(&b, Point::new(500.0, 500.0)), None);
    }

    #[test]
    fn key_ids_are_distinct() {
        assert_ne!(key_id(1), key_id(11));
    }
}
