//! The crop/pan widget: a custom iced `Widget` (AGENTS.md: "don't fake it with
//! buttons"). Shows the source image with a square crop window. Drag to pan,
//! scroll to zoom. Keys are square, so the crop is too.
//!
//! The math lives in [`SquareCrop`] (pure, tested); the widget only maps the
//! mouse to it.

use iced::advanced::image::{self as adv_image, Handle};
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{tree, Tree, Widget};
use iced::advanced::{mouse, Clipboard, Shell};
use iced::{Border, Color, Element, Event, Length, Point, Rectangle, Size, Vector};
use sd_proto::Crop;

/// A square crop in source pixels: centre and side.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SquareCrop {
    pub cx: f32,
    pub cy: f32,
    pub side: f32,
}

pub const MIN_SIDE_PX: f32 = 8.0;

impl SquareCrop {
    /// The largest centred square.
    pub fn full(w: u32, h: u32) -> SquareCrop {
        SquareCrop {
            cx: w as f32 / 2.0,
            cy: h as f32 / 2.0,
            side: w.min(h) as f32,
        }
    }

    /// From a stored crop (its larger pixel extent is taken as the side).
    pub fn from_crop(c: Crop, w: u32, h: u32) -> SquareCrop {
        let (wf, hf) = (w as f32, h as f32);
        let side = (c.w * wf).max(c.h * hf);
        SquareCrop {
            cx: (c.x + c.w / 2.0) * wf,
            cy: (c.y + c.h / 2.0) * hf,
            side,
        }
        .clamped(w, h)
    }

    /// Keep the square inside the image and its side within limits.
    pub fn clamped(self, w: u32, h: u32) -> SquareCrop {
        let (wf, hf) = (w as f32, h as f32);
        let max = wf.min(hf);
        let side = self.side.clamp(MIN_SIDE_PX.min(max), max);
        let half = side / 2.0;
        SquareCrop {
            cx: self.cx.clamp(half, wf - half),
            cy: self.cy.clamp(half, hf - half),
            side,
        }
    }

    pub fn to_crop(self, w: u32, h: u32) -> Crop {
        let s = self.clamped(w, h);
        let (wf, hf) = (w as f32, h as f32);
        let half = s.side / 2.0;
        Crop {
            x: ((s.cx - half) / wf).clamp(0.0, 1.0),
            y: ((s.cy - half) / hf).clamp(0.0, 1.0),
            w: (s.side / wf).min(1.0),
            h: (s.side / hf).min(1.0),
        }
    }

    pub fn panned(self, dx: f32, dy: f32, w: u32, h: u32) -> SquareCrop {
        SquareCrop {
            cx: self.cx + dx,
            cy: self.cy + dy,
            ..self
        }
        .clamped(w, h)
    }

    /// `factor` < 1 zooms in (smaller square), keeping the centre.
    pub fn zoomed(self, factor: f32, w: u32, h: u32) -> SquareCrop {
        SquareCrop {
            side: self.side * factor,
            ..self
        }
        .clamped(w, h)
    }
}

/// Where a `w`×`h` image lands when contained in `bounds` (centred).
pub fn image_rect(bounds: Rectangle, w: u32, h: u32) -> Rectangle {
    let s = (bounds.width / w.max(1) as f32).min(bounds.height / h.max(1) as f32);
    let size = Size::new(w as f32 * s, h as f32 * s);
    Rectangle::new(
        Point::new(
            bounds.x + (bounds.width - size.width) / 2.0,
            bounds.y + (bounds.height - size.height) / 2.0,
        ),
        size,
    )
}

pub struct CropBox<'a, Message> {
    handle: Handle,
    img_w: u32,
    img_h: u32,
    crop: Crop,
    on_change: Box<dyn Fn(Crop) -> Message + 'a>,
    size: f32,
}

impl<'a, Message> CropBox<'a, Message> {
    pub fn new(
        handle: Handle,
        img_w: u32,
        img_h: u32,
        crop: Crop,
        on_change: impl Fn(Crop) -> Message + 'a,
    ) -> Self {
        CropBox {
            handle,
            img_w,
            img_h,
            crop,
            on_change: Box::new(on_change),
            size: 360.0,
        }
    }

    pub fn size(mut self, px: f32) -> Self {
        self.size = px;
        self
    }

    fn crop_screen_rect(&self, img: Rectangle) -> Rectangle {
        Rectangle::new(
            Point::new(
                img.x + self.crop.x * img.width,
                img.y + self.crop.y * img.height,
            ),
            Size::new(self.crop.w * img.width, self.crop.h * img.height),
        )
    }
}

#[derive(Default)]
struct State {
    /// Cursor position and crop at drag start.
    drag: Option<(Point, SquareCrop)>,
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer> for CropBox<'_, Message>
where
    Renderer: adv_image::Renderer<Handle = Handle>,
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.size), Length::Fixed(self.size))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.resolve(self.size, self.size, Size::new(self.size, self.size)))
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        renderer.fill_quad(
            Quad {
                bounds,
                ..Quad::default()
            },
            Color::from_rgb8(24, 24, 28),
        );
        let img = image_rect(bounds, self.img_w, self.img_h);
        renderer.draw_image(adv_image::Image::new(self.handle.clone()), img, bounds);
        // Images draw above quads within a layer, so the overlay gets its own.
        renderer.with_layer(bounds, |renderer| {
            let c = self.crop_screen_rect(img);
            let dim = Color::from_rgba(0.0, 0.0, 0.0, 0.6);
            let shades = [
                Rectangle::new(img.position(), Size::new(img.width, c.y - img.y)),
                Rectangle::new(
                    Point::new(img.x, c.y + c.height),
                    Size::new(img.width, img.y + img.height - c.y - c.height),
                ),
                Rectangle::new(Point::new(img.x, c.y), Size::new(c.x - img.x, c.height)),
                Rectangle::new(
                    Point::new(c.x + c.width, c.y),
                    Size::new(img.x + img.width - c.x - c.width, c.height),
                ),
            ];
            for r in shades {
                if r.width > 0.0 && r.height > 0.0 {
                    renderer.fill_quad(
                        Quad {
                            bounds: r,
                            ..Quad::default()
                        },
                        dim,
                    );
                }
            }
            renderer.fill_quad(
                Quad {
                    bounds: c,
                    border: Border {
                        color: Color::WHITE,
                        width: 2.0,
                        radius: 0.0.into(),
                    },
                    ..Quad::default()
                },
                Color::TRANSPARENT,
            );
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let img = image_rect(layout.bounds(), self.img_w, self.img_h);
        // Screen px → source px.
        let scale = self.img_w as f32 / img.width.max(1.0);
        let current = SquareCrop::from_crop(self.crop, self.img_w, self.img_h);
        let Event::Mouse(m) = event else { return };
        match m {
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                if let Some(p) = cursor.position_over(layout.bounds()) {
                    state.drag = Some((p, current));
                    shell.capture_event();
                }
            }
            mouse::Event::CursorMoved { position } => {
                if let Some((start, from)) = state.drag {
                    let d: Vector = *position - start;
                    let next = from.panned(d.x * scale, d.y * scale, self.img_w, self.img_h);
                    shell.publish((self.on_change)(next.to_crop(self.img_w, self.img_h)));
                    shell.capture_event();
                }
            }
            mouse::Event::ButtonReleased(mouse::Button::Left) => {
                if state.drag.take().is_some() {
                    shell.capture_event();
                }
            }
            mouse::Event::WheelScrolled { delta } if cursor.is_over(layout.bounds()) => {
                let y = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => *y,
                    mouse::ScrollDelta::Pixels { y, .. } => *y / 40.0,
                };
                if y != 0.0 {
                    let factor = 0.9f32.powf(y);
                    let next = current.zoomed(factor, self.img_w, self.img_h);
                    shell.publish((self.on_change)(next.to_crop(self.img_w, self.img_h)));
                    shell.capture_event();
                }
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        if tree.state.downcast_ref::<State>().drag.is_some() {
            return mouse::Interaction::Grabbing;
        }
        let img = image_rect(layout.bounds(), self.img_w, self.img_h);
        if cursor.is_over(self.crop_screen_rect(img)) {
            mouse::Interaction::Grab
        } else {
            mouse::Interaction::None
        }
    }
}

impl<'a, Message: 'a, Theme: 'a, Renderer> From<CropBox<'a, Message>>
    for Element<'a, Message, Theme, Renderer>
where
    Renderer: adv_image::Renderer<Handle = Handle> + 'a,
{
    fn from(c: CropBox<'a, Message>) -> Self {
        Element::new(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_is_largest_centered_square() {
        let c = SquareCrop::full(400, 200).to_crop(400, 200);
        assert_eq!((c.x, c.y, c.w, c.h), (0.25, 0.0, 0.5, 1.0));
        c.validate().unwrap();
    }

    #[test]
    fn pan_is_clamped_inside_image() {
        let s = SquareCrop::full(400, 200).panned(1000.0, 1000.0, 400, 200);
        assert_eq!((s.cx, s.cy), (300.0, 100.0));
        let c = s.to_crop(400, 200);
        assert!((c.x + c.w - 1.0).abs() < 1e-6);
        c.validate().unwrap();
    }

    #[test]
    fn zoom_shrinks_and_respects_limits() {
        let s = SquareCrop::full(400, 200).zoomed(0.5, 400, 200);
        assert_eq!(s.side, 100.0);
        assert_eq!(
            SquareCrop::full(400, 200).zoomed(10.0, 400, 200).side,
            200.0,
            "can't exceed image"
        );
        assert_eq!(
            SquareCrop::full(400, 200).zoomed(0.0001, 400, 200).side,
            MIN_SIDE_PX
        );
    }

    #[test]
    fn crop_round_trips() {
        let s = SquareCrop {
            cx: 150.0,
            cy: 80.0,
            side: 60.0,
        };
        let back = SquareCrop::from_crop(s.to_crop(400, 200), 400, 200);
        assert!(
            (back.cx - 150.0).abs() < 1e-3
                && (back.cy - 80.0).abs() < 1e-3
                && (back.side - 60.0).abs() < 1e-3
        );
    }

    #[test]
    fn image_rect_contains_and_centers() {
        let r = image_rect(
            Rectangle::new(Point::ORIGIN, Size::new(300.0, 300.0)),
            400,
            200,
        );
        assert_eq!((r.x, r.y, r.width, r.height), (0.0, 75.0, 300.0, 150.0));
    }
}
