//! The Looks tab: the look library and its editor.

use super::*;
// Explicit: macros don't resolve through the glob.
use iced::widget::{column, row};

impl App {
    pub(super) fn edit_lib(&mut self, e: LibEdit) -> Task<Message> {
        use crate::looks::{apply_elem_edit, ElemForm, LookEditor};
        let ed = &mut self.lib;
        match e {
            LibEdit::Open(n) => {
                if let Some(l) = self.looks.get(&n) {
                    self.lib = LookEditor::open(&n, l);
                }
                self.lib_canvas = Default::default();
            }
            LibEdit::CanvasMove(p) => {
                let pct = |v: f32| v / BIG_PX * 100.0;
                let at = (pct(p.x), pct(p.y));
                self.lib_canvas.at = Some(at);
                if let Some(g) = self.lib_canvas.drag {
                    if let Some(e) = ed.elements.get_mut(g.elem) {
                        let d = (at.0 - g.from.0, at.1 - g.from.1);
                        crate::looks::drag_elem(e, g.was, d, at.0);
                    }
                }
            }
            LibEdit::CanvasDown => {
                let c = &mut self.lib_canvas;
                c.selected =
                    c.at.and_then(|(x, y)| crate::looks::hit(&ed.elements, x, y));
                c.drag = c.selected.zip(c.at).map(|(i, at)| ElemDrag {
                    elem: i,
                    from: at,
                    was: (ed.elements[i].x, ed.elements[i].y),
                });
            }
            LibEdit::CanvasUp => self.lib_canvas.drag = None,
            LibEdit::New => {
                self.lib_canvas = Default::default();
                self.lib = LookEditor {
                    name: "my-look".into(),
                    colors: vec![("accent".into(), "#30c060".into())],
                    elements: vec![
                        ElemForm::from_element(&sd_proto::look::Element::Text {
                            text: "{title}".into(),
                            y: 4.0,
                            size: 14.0,
                            color: None,
                            align: sd_proto::look::Align::Center,
                        }),
                        ElemForm::from_element(&sd_proto::look::Element::Text {
                            text: "{value}".into(),
                            y: 34.0,
                            size: 24.0,
                            color: Some("accent".into()),
                            align: sd_proto::look::Align::Center,
                        }),
                    ],
                    ..Default::default()
                };
            }
            LibEdit::Name(v) => ed.name = v,
            LibEdit::ColorName(i, v) => {
                if let Some(c) = ed.colors.get_mut(i) {
                    c.0 = v;
                }
            }
            LibEdit::Color(i, v) => {
                if let Some(c) = ed.colors.get_mut(i) {
                    c.1 = v;
                }
            }
            LibEdit::ColorAdd => ed.colors.push((String::new(), "#ffffff".into())),
            LibEdit::ColorRemove(i) => {
                if i < ed.colors.len() {
                    ed.colors.remove(i);
                }
            }
            LibEdit::Bg(v) => ed.bg = v,
            LibEdit::Add(k) => ed.elements.push(ElemForm::new(k)),
            LibEdit::Elem(i, edit) => {
                use crate::looks::ElemEdit::{Down, Remove, Up};
                // The list order changes: what was picked may be elsewhere.
                if matches!(edit, Up | Down | Remove) {
                    self.lib_canvas = Default::default();
                }
                apply_elem_edit(&mut ed.elements, i, edit)
            }
            LibEdit::StopAdd => {
                // Start from the look's first bar value and colour, if any.
                let field = ed
                    .elements
                    .iter()
                    .find(|e| e.kind == crate::looks::ElemKind::Bar)
                    .map(|e| e.text.clone())
                    .unwrap_or_else(|| "percent".into());
                let color = ed
                    .colors
                    .first()
                    .map(|c| c.0.clone())
                    .unwrap_or_else(|| "accent".into());
                ed.stops.push(crate::looks::StopForm {
                    field,
                    min: "90".into(),
                    max: String::new(),
                    colors: vec![(color, "#e03030".into())],
                });
            }
            LibEdit::Stop(i, edit) => crate::looks::apply_stop_edit(&mut ed.stops, i, edit),
            LibEdit::Sample(v) => self.lib_sample = v,
            LibEdit::Save => {
                let name = ed.name.trim().to_string();
                if let Err(e) = sd_proto::look::check_library_name(&name) {
                    self.error = Some(e.to_string());
                    return Task::none();
                }
                match ed.to_look() {
                    Ok(look) => {
                        return ask(
                            Q::PutLook {
                                name: name.clone(),
                                look,
                            },
                            Reply::LookSaved("look saved", Some(name)),
                        )
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            LibEdit::Duplicate => {
                let base = ed
                    .loaded
                    .clone()
                    .unwrap_or_else(|| ed.name.trim().to_string());
                let base = if sd_proto::look::check_look_name(&base).is_ok() {
                    base
                } else {
                    "look".to_string()
                };
                let name = crate::looks::copy_name(&base, |n| {
                    self.looks.contains_key(n) || n == sd_proto::look::CLASSIC
                });
                match ed.to_look() {
                    Ok(look) => {
                        return ask(
                            Q::PutLook {
                                name: name.clone(),
                                look,
                            },
                            Reply::LookSaved("copy saved: change it as you like", Some(name)),
                        )
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            LibEdit::Delete => {
                if let Some(n) = ed.loaded.clone() {
                    let builtin = self.builtin_looks.contains(&n);
                    return ask(
                        Q::DeleteLook { name: n.clone() },
                        Reply::LookSaved(
                            if builtin {
                                "back to the built-in look"
                            } else {
                                "look deleted; keys that named it show the classic layout"
                            },
                            builtin.then_some(n),
                        ),
                    );
                }
            }
            LibEdit::Export => {
                let name = format!("{}.toml", ed.name.trim());
                return Task::perform(
                    async move {
                        rfd::AsyncFileDialog::new()
                            .add_filter("Look", &["toml"])
                            .set_file_name(name)
                            .save_file()
                            .await
                            .map(|f| f.path().to_path_buf())
                    },
                    |p| Message::Lib(LibEdit::ExportTo(p)),
                );
            }
            LibEdit::ExportTo(Some(path)) => {
                let out = ed
                    .to_look()
                    .and_then(|l| toml::to_string(&l).map_err(|e| e.to_string()))
                    .and_then(|t| std::fs::write(&path, t).map_err(|e| e.to_string()));
                match out {
                    Ok(()) => self.notice = Some(format!("look written to {}", path.display())),
                    Err(e) => self.error = Some(e),
                }
            }
            LibEdit::Import => {
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .add_filter("Look", &["toml"])
                            .pick_file()
                            .await
                            .map(|f| f.path().to_path_buf())
                    },
                    |p| Message::Lib(LibEdit::ImportFrom(p)),
                );
            }
            LibEdit::ImportFrom(Some(path)) => {
                let read = std::fs::read_to_string(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|t| toml::from_str::<sd_proto::Look>(&t).map_err(|e| e.to_string()))
                    .and_then(|l| l.validate().map(|_| l).map_err(|e| e.to_string()));
                match read {
                    Ok(l) => {
                        let stem = path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("imported")
                            .to_lowercase()
                            .replace([' ', '_'], "-");
                        self.lib = LookEditor::open(&stem, &l);
                        // Not in the library until saved.
                        self.lib.loaded = None;
                        self.notice = Some("imported: check it, then Save".into());
                    }
                    Err(e) => self.error = Some(format!("{}: {e}", path.display())),
                }
            }
            LibEdit::ExportTo(None) | LibEdit::ImportFrom(None) => {}
        }
        Task::none()
    }

    /// A Looks tab look drawn with its sample values (and the typed ones).
    pub(super) fn render_lib(&self, ed: &crate::looks::LookEditor) -> image::RgbImage {
        let look = ed.to_look().unwrap_or_default();
        self.render_sample(&look, &self.lib_sample)
    }

    pub(super) fn render_sample(&self, look: &sd_proto::Look, typed: &str) -> image::RgbImage {
        let state = crate::looks::sample_state(look, typed);
        let history = crate::looks::sample_history(look, &state);
        sd_render::render_look(
            72,
            &sd_render::LookInput {
                look,
                state: Some(&state),
                state_image: None,
                rule: None,
                rule_icon: None,
                icons: &self.picker_assets,
                tile: Default::default(),
                history: Some(&history),
            },
        )
        .first()
        .clone()
    }

    /// The Looks tab: the library on the left, the open look on the right.
    pub(super) fn view_looks(&self) -> Element<'_, Message> {
        let to_handle = |rgb: image::RgbImage| {
            let (w, h) = rgb.dimensions();
            img::Handle::from_rgba(
                w,
                h,
                image::DynamicImage::ImageRgb8(rgb).into_rgba8().into_raw(),
            )
        };
        let thumbs = {
            let mut cache = self.look_thumbs.borrow_mut();
            if cache.as_ref().map(|c| c.0) != Some(self.looks_gen) {
                let list = self
                    .looks
                    .iter()
                    .map(|(n, l)| (n.clone(), to_handle(self.render_sample(l, ""))))
                    .collect();
                *cache = Some((self.looks_gen, list));
            }
            cache.as_ref().map(|c| c.1.clone()).unwrap_or_default()
        };
        let mut list = column![row![
            button("New look").on_press(Message::Lib(LibEdit::New)),
            button("Import…").on_press(Message::Lib(LibEdit::Import)),
        ]
        .spacing(6)]
        .spacing(6)
        .width(Length::Fixed(230.0));
        let builtins = sd_proto::look::builtin_looks();
        for (n, h) in thumbs {
            let open = self.lib.loaded.as_deref() == Some(n.as_str());
            let tag = if !self.builtin_looks.contains(&n) {
                ""
            } else if self.looks.get(&n) != builtins.get(&n) {
                "built in, changed"
            } else {
                "built in"
            };
            list = list.push(
                button(
                    row![
                        img(h).width(48).height(48),
                        column![text(n.clone()).size(14), text(tag).size(11)],
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .style(if open {
                    button::primary
                } else {
                    button::secondary
                })
                .width(Length::Fill)
                .on_press(Message::Lib(LibEdit::Open(n))),
            );
        }
        for p in &self.look_problems {
            list = list.push(text(p.clone()).size(11).style(text::warning));
        }
        let ed = &self.lib;
        let picked = self.lib_canvas.selected.and_then(|i| ed.elements.get(i));
        let stamp = format!(
            "{ed:?}|{}|{}|{picked:?}",
            self.lib_sample,
            self.picker_assets.len()
        );
        let big = {
            let mut cache = self.lib_preview.borrow_mut();
            if cache.as_ref().map(|c| &c.0) != Some(&stamp) {
                let mut im = self.render_lib(ed);
                if let Some(e) = picked {
                    outline(&mut im, crate::looks::elem_box(e));
                }
                *cache = Some((stamp, to_handle(im)));
            }
            cache.as_ref().map(|c| c.1.clone())
        };
        let problem = ed.to_look().err();
        let mut right = column![row![
            text(match &ed.loaded {
                Some(n) => format!("Look: {n}"),
                None => "New look".into(),
            })
            .size(18),
            button("Duplicate")
                .on_press(Message::Lib(LibEdit::Duplicate))
                .style(button::secondary),
            text("a copy to change, leaving this one as it is").size(12),
        ]
        .spacing(10)
        .align_y(Alignment::Center),]
        .spacing(10);
        let mut side = column![
            labeled(
                "Name",
                text_input("my-look", &ed.name)
                    .on_input(|s| Message::Lib(LibEdit::Name(s)))
                    .width(180)
                    .into(),
            ),
            labeled(
                "Try values",
                text_input("percent=97, title=RAM", &self.lib_sample)
                    .on_input(|s| Message::Lib(LibEdit::Sample(s)))
                    .width(220)
                    .into(),
            ),
        ]
        .spacing(8);
        if let Ok(l) = ed.to_look() {
            let names = crate::looks::names_in(&l);
            if !names.is_empty() {
                side = side.push(text(format!("Shows: {}", names.join(", "))).size(12));
            }
        }
        if let Some(p) = &problem {
            side = side.push(text(p.clone()).size(12).style(text::warning));
        }
        let mut top = row![].spacing(12).align_y(Alignment::Center);
        if let Some(h) = big {
            // Drag an element to move it; a click picks it in the list.
            let c = self.lib_canvas;
            let over =
                c.at.and_then(|(x, y)| crate::looks::hit(&ed.elements, x, y));
            top = top.push(
                mouse_area(
                    img(h)
                        .width(BIG_PX)
                        .height(BIG_PX)
                        .filter_method(img::FilterMethod::Nearest),
                )
                .on_move(|p| Message::Lib(LibEdit::CanvasMove(p)))
                .on_press(Message::Lib(LibEdit::CanvasDown))
                .on_release(Message::Lib(LibEdit::CanvasUp))
                .on_exit(Message::Lib(LibEdit::CanvasUp))
                .interaction(match (c.drag, over) {
                    (Some(_), _) => iced::mouse::Interaction::Grabbing,
                    (None, Some(_)) => iced::mouse::Interaction::Grab,
                    _ => iced::mouse::Interaction::Idle,
                }),
            );
        }
        right = right.push(top.push(side));
        let mut colors = column![].spacing(6);
        for (i, (name, hex)) in ed.colors.iter().enumerate() {
            colors = colors.push(
                row![
                    text_input("name", name)
                        .on_input(move |s| Message::Lib(LibEdit::ColorName(i, s)))
                        .width(110),
                    picker::field(
                        "#rrggbb",
                        hex,
                        100.0,
                        move |s| Message::Lib(LibEdit::Color(i, s)),
                        Message::OpenPicker(ColorTarget::LibColor(i)),
                    ),
                    button(text("×").size(12)).on_press(Message::Lib(LibEdit::ColorRemove(i))),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        colors = colors
            .push(button("+ Colour").on_press(Message::Lib(LibEdit::ColorAdd)))
            .push(labeled(
                "Background",
                text_input("the tile's resting background", &ed.bg)
                    .on_input(|s| Message::Lib(LibEdit::Bg(s)))
                    .width(220)
                    .into(),
            ));
        right = right.push(section(
            "Colours",
            Some("Elements and the background use these by name (or a #rrggbb). Tiles can override them, and rules change them by value."),
            colors,
        ));
        let mut stops = column![].spacing(6);
        for (i, st) in ed.stops.iter().enumerate() {
            use crate::looks::StopEdit as S;
            let mut r = row![
                text(format!("{}.", i + 1)).width(20),
                text("When").size(13),
                text_input("percent", &st.field)
                    .on_input(move |v| Message::Lib(LibEdit::Stop(i, S::Field(v))))
                    .width(100),
                text("from").size(13),
                text_input("", &st.min)
                    .on_input(move |v| Message::Lib(LibEdit::Stop(i, S::Min(v))))
                    .width(55),
                text("below").size(13),
                text_input("", &st.max)
                    .on_input(move |v| Message::Lib(LibEdit::Stop(i, S::Max(v))))
                    .width(55),
                text("set").size(13),
            ]
            .spacing(6)
            .align_y(Alignment::Center);
            for (j, (name, hex)) in st.colors.iter().enumerate() {
                r = r
                    .push(
                        text_input("name", name)
                            .on_input(move |v| Message::Lib(LibEdit::Stop(i, S::ColorName(j, v))))
                            .width(70),
                    )
                    .push(picker::field(
                        "#rrggbb",
                        hex,
                        70.0,
                        move |v| Message::Lib(LibEdit::Stop(i, S::Color(j, v))),
                        Message::OpenPicker(ColorTarget::StopColor(i, j)),
                    ));
                if st.colors.len() > 1 {
                    r = r.push(
                        button(text("×").size(12))
                            .on_press(Message::Lib(LibEdit::Stop(i, S::ColorRemove(j)))),
                    );
                }
            }
            r = r
                .push(
                    button(text("+").size(12))
                        .on_press(Message::Lib(LibEdit::Stop(i, S::ColorAdd))),
                )
                .push(space::horizontal())
                .push(button(text("↑").size(12)).on_press(Message::Lib(LibEdit::Stop(i, S::Up))))
                .push(button(text("↓").size(12)).on_press(Message::Lib(LibEdit::Stop(i, S::Down))))
                .push(
                    button(text("✕").size(12))
                        .style(button::danger)
                        .on_press(Message::Lib(LibEdit::Stop(i, S::Remove))),
                );
            stops = stops.push(r);
        }
        stops = stops.push(button("+ Threshold").on_press(Message::Lib(LibEdit::StopAdd)));
        right = right.push(section(
            "Thresholds",
            Some("Colours that change with a value, for every key using this look: e.g. accent yellow from 75, red from 90. All that match apply, in order, so a later one wins; a key's rules come after. Try it with \"Try values\" above (percent=95)."),
            stops,
        ));
        right = right.push(section(
            "Elements",
            Some("Drawn in order, top to bottom of the list; drag one on the preview to move it. Positions are percent of the key, text sizes are px on a 72 px key; both scale to every model. Text is a template: {title}, {percent:.0}%."),
            column![crate::looks::view_elements(
                &ed.elements,
                self.lib_canvas.selected,
                &ed.to_look().map(|l| l.colors).unwrap_or_default(),
                |i, e| Message::Lib(LibEdit::Elem(i, e)),
                |k| Message::Lib(LibEdit::Add(k)),
            )],
        ));
        let mut actions = row![button("Save")
            .on_press(Message::Lib(LibEdit::Save))
            .style(button::primary),]
        .spacing(8);
        if let Some(n) = &ed.loaded {
            let builtin = self.builtin_looks.contains(n);
            let changed = self.looks.get(n) != builtins.get(n);
            if !builtin {
                actions = actions.push(
                    button("Delete")
                        .style(button::danger)
                        .on_press(Message::Lib(LibEdit::Delete)),
                );
            } else if changed {
                actions = actions
                    .push(button("Back to built-in").on_press(Message::Lib(LibEdit::Delete)));
            }
        }
        actions = actions.push(button("Export…").on_press(Message::Lib(LibEdit::Export)));
        right = right.push(actions);
        row![
            scrollable(list).height(Length::Fill),
            scrollable(right.padding(4)).height(Length::Fill),
        ]
        .spacing(16)
        .into()
    }
}

/// A thin outline round `b` (percent of the key) on the preview, to show
/// the picked element. Only on the GUI's preview, never on the key.
fn outline(im: &mut image::RgbImage, (l, t, r, b): (f32, f32, f32, f32)) {
    let (w, h) = (im.width(), im.height());
    let px = |v: f32, n: u32| ((v / 100.0 * n as f32).round() as u32).min(n.saturating_sub(1));
    let (x0, y0, x1, y1) = (px(l, w), px(t, h), px(r, w), px(b, h));
    let c = image::Rgb([0xff, 0xc8, 0x00]);
    for x in x0..=x1 {
        // Dashed, so it reads on any background.
        if x % 4 < 2 {
            im.put_pixel(x, y0, c);
            im.put_pixel(x, y1, c);
        }
    }
    for y in y0..=y1 {
        if y % 4 < 2 {
            im.put_pixel(x0, y, c);
            im.put_pixel(x1, y, c);
        }
    }
}
