//! The colour picker dialog. A swatch button next to each colour field opens
//! it. While you pick, it shows the key as it is now next to the key with
//! the new colour, rendered with the same `sd-render` code the daemon uses,
//! so a background, label colour, rule colour or icon tint looks the way it will on
//! the deck. Nothing is saved until Apply, which writes the hex into the field.

use iced::widget::{
    button, column, container, image as img, mouse_area, row, space, text, text_input,
};
use iced::{Alignment, Element, Point};
use sd_proto::Color;

use crate::color::{draw_ring, draw_tick, hue_at, hue_bar, sv_at, sv_square, Hsv, SWATCHES};

pub const SV_PX: u32 = 200;
pub const HUE_W: u32 = 200;
pub const HUE_H: u32 = 16;
/// The before/after previews (keys render at 72 px, shown scaled).
pub const PREVIEW_PX: f32 = 144.0;

/// Which colour field the picker edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// A visual key's background.
    Bg,
    /// The label colour.
    Label,
    /// The live-tile simulator's pushed background.
    SimBg,
    RuleBg(usize),
    RuleFg(usize),
    RuleTint(usize),
    /// A toggle key's second-state background.
    ToggleBg,
    /// A visual key's image colour.
    Tint,
    /// A toggle key's second-state image colour.
    ToggleTint,
    /// The inspector's look: the n-th named colour it shows.
    LookColor(usize),
    /// Rule n's m-th named colour.
    RuleColor(usize, usize),
    /// The Looks tab: the n-th named colour.
    LibColor(usize),
    /// The Looks tab: threshold n's m-th colour.
    StopColor(usize, usize),
}

impl Target {
    pub fn title(self) -> String {
        match self {
            Target::Bg => "Background colour".into(),
            Target::Label => "Label colour".into(),
            Target::SimBg => "Simulated background".into(),
            Target::RuleBg(i) => format!("Rule {}: background", i + 1),
            Target::RuleFg(i) => format!("Rule {}: text colour", i + 1),
            Target::RuleTint(i) => format!("Rule {}: icon tint", i + 1),
            Target::ToggleBg => "Second state: background".into(),
            Target::Tint => "Image colour".into(),
            Target::ToggleTint => "Second state: image colour".into(),
            Target::LookColor(_) => "Look colour".into(),
            Target::RuleColor(i, _) => format!("Rule {}: look colour", i + 1),
            Target::LibColor(_) => "Look colour".into(),
            Target::StopColor(i, _) => format!("Threshold {}: colour", i + 1),
        }
    }

    /// Fields that may be left empty ("keep what was pushed" / "no tint").
    pub fn optional(self) -> bool {
        !matches!(
            self,
            Target::Bg | Target::Label | Target::LibColor(_) | Target::StopColor(..)
        )
    }
}

#[derive(Debug, Clone)]
pub enum Msg {
    SvMove(Point),
    SvPress,
    HueMove(Point),
    HuePress,
    Release,
    Hex(String),
    Swatch(Color),
    /// Empty the field (optional fields only).
    Clear,
    Apply,
    Cancel,
}

/// What the app should do after a picker message.
pub enum Outcome {
    /// Keep the dialog open; re-render the "after" preview.
    Changed,
    /// Nothing visible changed.
    Same,
    /// Close, writing this into the field (`None` empties it).
    Apply(Option<Color>),
    Cancel,
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Sv,
    Hue,
}

pub struct Picker {
    pub target: Target,
    pub hsv: Hsv,
    /// `None` = the field is (or will be) empty.
    pub color: Option<Color>,
    pub hex: String,
    sv_img: img::Handle,
    /// The square for the current hue, without its marker.
    sv_base: Vec<u8>,
    sv_hue: f32,
    hue_base: Vec<u8>,
    hue_img: img::Handle,
    drag: Option<Drag>,
    pub before: img::Handle,
    pub after: img::Handle,
    /// A caveat shown under the previews (e.g. a tint that can't show).
    pub note: Option<String>,
}

impl Picker {
    /// `current` is the field's text; empty or invalid starts on a neutral grey.
    pub fn new(target: Target, current: &str) -> Picker {
        let color = Color::parse(current.trim());
        let hsv = Hsv::from_color(color.unwrap_or(Color([0x80, 0x80, 0x80])));
        let blank = img::Handle::from_rgba(1, 1, vec![0; 4]);
        let mut p = Picker {
            target,
            hsv,
            color,
            hex: color.map(|c| c.to_string()).unwrap_or_default(),
            sv_img: blank.clone(),
            sv_base: sv_square(hsv.h, SV_PX),
            sv_hue: hsv.h,
            hue_base: hue_bar(HUE_W, HUE_H),
            hue_img: blank.clone(),
            drag: None,
            before: blank.clone(),
            note: None,
            after: blank,
        };
        p.redraw_markers();
        p
    }

    /// Put the ring on the square and the tick on the bar at the current colour.
    fn redraw_markers(&mut self) {
        let mut sv = self.sv_base.clone();
        let max = (SV_PX - 1) as f32;
        draw_ring(
            &mut sv,
            SV_PX,
            self.hsv.s * max,
            (1.0 - self.hsv.v) * max,
            6.0,
        );
        self.sv_img = img::Handle::from_rgba(SV_PX, SV_PX, sv);
        let mut bar = self.hue_base.clone();
        draw_tick(&mut bar, HUE_W, self.hsv.h / 360.0 * (HUE_W - 1) as f32);
        self.hue_img = img::Handle::from_rgba(HUE_W, HUE_H, bar);
    }

    fn set_hsv(&mut self, hsv: Hsv) {
        self.hsv = hsv;
        let c = hsv.to_color();
        self.color = Some(c);
        self.hex = c.to_string();
        // Regenerate the square only when the hue moved.
        if (hsv.h - self.sv_hue).abs() > 0.01 {
            self.sv_hue = hsv.h;
            self.sv_base = sv_square(hsv.h, SV_PX);
        }
        self.redraw_markers();
    }

    fn set_color(&mut self, c: Color) {
        let mut hsv = Hsv::from_color(c);
        // Greys have no hue: keep the current one, so the square doesn't jump to red.
        if hsv.s == 0.0 {
            hsv.h = self.hsv.h;
        }
        self.set_hsv(hsv);
        // set_hsv recomputed the colour from HSV; keep the exact one asked for.
        self.color = Some(c);
        self.hex = c.to_string();
    }

    pub fn update(&mut self, msg: Msg) -> Outcome {
        let before = self.color;
        match msg {
            Msg::SvPress => self.drag = Some(Drag::Sv),
            Msg::HuePress => self.drag = Some(Drag::Hue),
            Msg::Release => self.drag = None,
            Msg::SvMove(p) => {
                if self.drag == Some(Drag::Sv) {
                    let (s, v) = sv_at(p.x, p.y, SV_PX as f32);
                    self.set_hsv(Hsv { s, v, ..self.hsv });
                }
            }
            Msg::HueMove(p) => {
                if self.drag == Some(Drag::Hue) {
                    let h = hue_at(p.x, HUE_W as f32);
                    // Picking a hue on a grey means "this hue, vivid".
                    let (s, v) = if self.hsv.s == 0.0 {
                        (1.0, self.hsv.v.max(0.5))
                    } else {
                        (self.hsv.s, self.hsv.v)
                    };
                    self.set_hsv(Hsv { h, s, v });
                }
            }
            Msg::Hex(s) => {
                if let Some(c) = Color::parse(s.trim()) {
                    self.set_color(c);
                }
                self.hex = s;
            }
            Msg::Swatch(c) => self.set_color(c),
            Msg::Clear => {
                self.color = None;
                self.hex.clear();
            }
            Msg::Apply => {
                return if self.color.is_none() && !self.target.optional() {
                    Outcome::Same
                } else {
                    Outcome::Apply(self.color)
                };
            }
            Msg::Cancel => return Outcome::Cancel,
        }
        if self.color == before {
            Outcome::Same
        } else {
            Outcome::Changed
        }
    }

    pub fn view<'a, M: Clone + 'a>(
        &'a self,
        wrap: impl Fn(Msg) -> M + Copy + 'a,
    ) -> Element<'a, M> {
        let w = move |m: Msg| wrap(m);
        // Mouse: press starts a drag, moves while dragging pick, release or
        // leaving the area ends it. A press with no move picks the press point.
        let sv = mouse_area(
            img(self.sv_img.clone())
                .width(SV_PX as f32)
                .height(SV_PX as f32),
        )
        .on_press(w(Msg::SvPress))
        .on_move(move |p| w(Msg::SvMove(p)))
        .on_release(w(Msg::Release))
        .on_exit(w(Msg::Release));
        let hue = mouse_area(
            img(self.hue_img.clone())
                .width(HUE_W as f32)
                .height(HUE_H as f32),
        )
        .on_press(w(Msg::HuePress))
        .on_move(move |p| w(Msg::HueMove(p)))
        .on_release(w(Msg::Release))
        .on_exit(w(Msg::Release));
        let swatches = row(SWATCHES
            .iter()
            .map(|&c| swatch(Some(c), 18.0, Some(w(Msg::Swatch(c))))))
        .spacing(4)
        .wrap();
        let mut hex_row = row![
            swatch(self.color, 24.0, None),
            text_input("#rrggbb", &self.hex)
                .on_input(move |s| w(Msg::Hex(s)))
                .on_submit(w(Msg::Apply))
                .width(110),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if self.target.optional() {
            hex_row = hex_row.push(button("None").on_press(w(Msg::Clear)));
        }
        let previews = row![
            preview("Now", &self.before),
            preview("With this colour", &self.after)
        ]
        .spacing(16);
        let help = if self.target.optional() {
            "Drag in the square and the bar, type a hex code, or pick a swatch. None leaves the field empty."
        } else {
            "Drag in the square and the bar, type a hex code, or pick a swatch."
        };
        column![
            text(self.target.title()).size(18),
            text(help).size(12),
            row![
                column![sv, hue, container(swatches).width(SV_PX as f32)].spacing(10),
                column![
                    previews,
                    hex_row,
                    text(self.note.clone().unwrap_or_default())
                        .size(13)
                        .width(340)
                        .style(text::warning),
                ]
                .spacing(14),
            ]
            .spacing(24),
            row![
                button("Apply").on_press(w(Msg::Apply)),
                button("Cancel")
                    .on_press(w(Msg::Cancel))
                    .style(button::secondary),
            ]
            .spacing(8),
        ]
        .spacing(12)
        .into()
    }
}

fn preview<'a, M: 'a>(label: &'a str, h: &img::Handle) -> Element<'a, M> {
    column![
        text(label).size(12),
        container(img(h.clone()).width(PREVIEW_PX).height(PREVIEW_PX))
            .padding(3)
            .style(container::bordered_box),
    ]
    .spacing(4)
    .into()
}

/// A square of `color` (a hatched-looking grey outline when `None`). With
/// `on_press` it's a button.
pub fn swatch<'a, M: Clone + 'a>(
    color: Option<Color>,
    side: f32,
    on_press: Option<M>,
) -> Element<'a, M> {
    let fill = color.map(|c| iced::Color::from_rgb8(c.0[0], c.0[1], c.0[2]));
    let style = move |_: &iced::Theme| container::Style {
        background: fill.map(iced::Background::Color),
        border: iced::Border {
            color: iced::Color::from_rgb8(0x90, 0x90, 0x90),
            width: 1.0,
            radius: 3.0.into(),
        },
        ..container::Style::default()
    };
    let body = container(space().width(side).height(side)).style(style);
    match on_press {
        Some(m) => button(body)
            .padding(0)
            .style(button::text)
            .on_press(m)
            .into(),
        None => body.into(),
    }
}

/// A colour text field with a swatch button that opens the picker.
pub fn field<'a, M: Clone + 'a>(
    placeholder: &'a str,
    value: &'a str,
    width: f32,
    on_input: impl Fn(String) -> M + 'a,
    open: M,
) -> Element<'a, M> {
    row![
        swatch(Color::parse(value.trim()), 20.0, Some(open)),
        text_input(placeholder, value)
            .on_input(on_input)
            .width(width),
    ]
    .spacing(4)
    .align_y(Alignment::Center)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragging_picks_and_apply_returns_the_colour() {
        let mut p = Picker::new(Target::Bg, "#ff0000");
        // Moving without a press does nothing.
        assert!(matches!(
            p.update(Msg::SvMove(Point::new(0.0, 0.0))),
            Outcome::Same
        ));
        p.update(Msg::SvPress);
        assert!(matches!(
            p.update(Msg::SvMove(Point::new(0.0, 0.0))),
            Outcome::Changed
        ));
        assert_eq!(p.color, Some(Color([255, 255, 255])), "top-left is white");
        p.update(Msg::Release);
        p.update(Msg::SvMove(Point::new(100.0, 100.0)));
        assert_eq!(p.color, Some(Color([255, 255, 255])), "released: no change");
        match p.update(Msg::Apply) {
            Outcome::Apply(c) => assert_eq!(c, Some(Color([255, 255, 255]))),
            _ => panic!("apply"),
        }
    }

    #[test]
    fn hex_and_swatches_set_the_exact_colour() {
        let mut p = Picker::new(Target::Label, "");
        assert_eq!(p.color, None);
        p.update(Msg::Hex("#12345".into()));
        assert_eq!(p.color, None, "incomplete hex is ignored");
        assert_eq!(p.hex, "#12345", "but stays in the box");
        p.update(Msg::Hex("#123456".into()));
        assert_eq!(p.color, Some(Color([0x12, 0x34, 0x56])));
        p.update(Msg::Swatch(SWATCHES[3]));
        assert_eq!(p.color, Some(SWATCHES[3]));
        assert_eq!(p.hex, SWATCHES[3].to_string());
    }

    #[test]
    fn only_optional_fields_can_be_cleared() {
        let mut p = Picker::new(Target::RuleTint(0), "#00ff00");
        p.update(Msg::Clear);
        assert!(matches!(p.update(Msg::Apply), Outcome::Apply(None)));
        let mut p = Picker::new(Target::Bg, "");
        assert!(
            matches!(p.update(Msg::Apply), Outcome::Same),
            "bg needs a colour"
        );
    }

    #[test]
    fn hue_on_a_grey_makes_it_vivid() {
        let mut p = Picker::new(Target::Bg, "#808080");
        p.update(Msg::HuePress);
        p.update(Msg::HueMove(Point::new(0.0, 5.0)));
        let c = p.color.unwrap();
        assert!(c.0[0] > 100 && c.0[1] < 10 && c.0[2] < 10, "{c}");
    }
}
