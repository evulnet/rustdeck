//! The Keys tab's inspector: the selected key's form (picture, live data,
//! look, rules, actions) and its draft preview.

use super::*;
// Explicit: macros don't resolve through the glob.
use iced::widget::{column, row};

impl App {
    pub(super) fn edit_tile_look(&mut self, e: TileLookEdit) -> Task<Message> {
        use crate::looks::{apply_elem_edit, ElemForm};
        let auto = self.form.source_default_look();
        let l = &mut self.form.look;
        match e {
            TileLookEdit::Pick(p) => {
                // A different look: its own colours and elements.
                *l = crate::looks::TileLookForm {
                    pick: p,
                    ..Default::default()
                };
            }
            TileLookEdit::Color(name, v) => {
                l.pin(auto);
                l.colors.insert(name, v);
            }
            TileLookEdit::Bg(v) => {
                l.pin(auto);
                l.bg = v;
            }
            TileLookEdit::Customize => {
                l.pin(auto);
                let base = l.base(auto).and_then(|b| self.looks.get(b));
                l.elements = Some(
                    base.map(|b| b.elements.iter().map(ElemForm::from_element).collect())
                        .unwrap_or_default(),
                );
            }
            TileLookEdit::Reset => l.elements = None,
            TileLookEdit::Add(k) => {
                l.pin(auto);
                l.elements
                    .get_or_insert_with(Vec::new)
                    .push(ElemForm::new(k));
            }
            TileLookEdit::Elem(i, edit) => {
                if let Some(els) = l.elements.as_mut() {
                    apply_elem_edit(els, i, edit);
                }
            }
            TileLookEdit::SaveName(n) => self.look_save_name = n,
            TileLookEdit::SaveAs => {
                let name = self.look_save_name.trim().to_string();
                if let Err(e) = sd_proto::look::check_library_name(&name) {
                    self.error = Some(e.to_string());
                    return Task::none();
                }
                if let Err(e) = self.form.look.to_tile_look() {
                    self.error = Some(e);
                    return Task::none();
                }
                let Some(look) = self.form_look(&self.form) else {
                    self.error = Some("the classic layout isn't a look to save".into());
                    return Task::none();
                };
                return ask(
                    Q::PutLook {
                        name: name.clone(),
                        look,
                    },
                    Reply::TileLookSaved(name, self.selected),
                );
            }
        }
        Task::none()
    }

    /// The form `f` drawn at device size the way the deck would draw it.
    /// `t`: the colour being picked, which picks what a live tile shows;
    /// `None` = the draft (the value in "Preview a value", else the resting look).
    pub(super) fn render_form(
        &self,
        f: &TileForm,
        t: Option<ColorTarget>,
    ) -> Option<image::RgbImage> {
        const PX: u32 = 72;
        let asset = |id: Option<&AssetId>| id.and_then(|id| self.picker_assets.get(id));
        let label = (!f.label_text.trim().is_empty()).then(|| sd_proto::Label {
            text: f.label_text.clone(),
            size: f.label_size,
            color: Color::parse(f.label_color.trim()).unwrap_or(Color::WHITE),
            position: f.label_pos,
        });
        Some(match f.kind {
            KindChoice::Visual => {
                let content = Content::Visual {
                    image: f.image.clone(),
                    fit: f.fit,
                    bg: Color::parse(f.bg.trim()).unwrap_or(Color::BLACK),
                    crop: f.crop,
                    tint: Color::parse(f.tint.trim()),
                };
                sd_render::render_visual(PX, &content, label.as_ref(), asset(f.image.as_ref()))
                    .first()
                    .clone()
            }
            KindChoice::Live if self.form_look(f).is_some() => {
                let look = self.form_look(f)?;
                let rules = f.live_rules().unwrap_or_default();
                let state = self.preview_state(f, &look, &rules);
                let rule = match t {
                    Some(
                        ColorTarget::RuleBg(i)
                        | ColorTarget::RuleFg(i)
                        | ColorTarget::RuleTint(i)
                        | ColorTarget::RuleColor(i, _),
                    ) => f.rules.get(i).and_then(|r| r.to_rule(i + 1).ok()),
                    Some(ColorTarget::Bg) => None,
                    _ => sd_proto::rules::first_match_state(&rules, Some(&state)).cloned(),
                };
                let history = self.preview_history(f, &look, &state);
                sd_render::render_look(
                    PX,
                    &sd_render::LookInput {
                        look: &look,
                        state: Some(&state),
                        state_image: None,
                        rule: rule.as_ref(),
                        rule_icon: asset(rule.as_ref().and_then(|r| r.icon.as_ref())),
                        icons: &self.picker_assets,
                        tile: sd_render::LiveLook {
                            icon: asset(f.image.as_ref()),
                            bg: Color::parse(f.bg.trim()),
                            tint: Color::parse(f.tint.trim()),
                            label: label.as_ref(),
                            stale: false,
                        },
                        history: Some(&history),
                    },
                )
                .first()
                .clone()
            }
            KindChoice::Live => {
                let state = TileState {
                    // Only what a rule shows, except a sample title to
                    // show off a text colour.
                    title: matches!(t, Some(ColorTarget::RuleFg(_))).then(|| "Sample".to_string()),
                    value: parse_value(&self.rule_test),
                    ..TileState::default()
                };
                // The draft with no value to try: as before the first push.
                let resting = t.is_none() && self.rule_test.trim().is_empty();
                // A rule's own colour: show that rule, whatever the test value.
                let rule = match t {
                    Some(
                        ColorTarget::RuleBg(i) | ColorTarget::RuleFg(i) | ColorTarget::RuleTint(i),
                    ) => f.rules.get(i).and_then(|r| r.to_rule(i + 1).ok()),
                    _ => f.live_rules().ok().and_then(|rs| {
                        sd_proto::rules::first_match(&rs, state.rule_value().as_ref()).cloned()
                    }),
                };
                let icon = asset(rule.as_ref().and_then(|r| r.icon.as_ref()));
                // The resting look's own colour: show it with no rule.
                let rule = if t == Some(ColorTarget::Bg) || resting {
                    None
                } else {
                    rule
                };
                sd_render::render_live_tile(
                    PX,
                    f.live_id.trim(),
                    sd_render::LiveLook {
                        icon: asset(f.image.as_ref()),
                        bg: Color::parse(f.bg.trim()),
                        tint: Color::parse(f.tint.trim()),
                        label: label.as_ref(),
                        stale: false,
                    },
                    (!resting).then_some(&state),
                    None,
                    rule.as_ref(),
                    icon,
                )
                .first()
                .clone()
            }
            KindChoice::Empty => return None,
        })
    }

    /// What a draft with a look is drawn with: the tile's current values
    /// (else made-up ones, to show the layout), with "Preview a value" put
    /// in the main value and in every value a rule tests.
    pub(super) fn preview_state(
        &self,
        f: &TileForm,
        look: &sd_proto::Look,
        rules: &[sd_proto::Rule],
    ) -> TileState {
        let mut state = self
            .live_state
            .as_ref()
            .filter(|(id, _)| id == f.live_id.trim())
            .map(|(_, s)| s.clone())
            .unwrap_or_else(|| crate::looks::sample_state(look, ""));
        if let Some(v) = parse_value(&self.rule_test) {
            state.value = Some(v.clone());
            for r in rules {
                if let Some(name) = &r.field {
                    state.fields.insert(name.clone(), v.clone());
                }
            }
        }
        state
    }

    /// The readings a draft's graphs show: the tile's own, once it has
    /// some, else made-up ones ending at `state`'s values.
    pub(super) fn preview_history(
        &self,
        f: &TileForm,
        look: &sd_proto::Look,
        state: &TileState,
    ) -> sd_proto::state::History {
        let real = self
            .live_state
            .as_ref()
            .is_some_and(|(id, _)| id == f.live_id.trim())
            && self.live_history.values().any(|v| v.len() >= 2);
        if real && self.rule_test.trim().is_empty() {
            self.live_history.clone()
        } else {
            crate::looks::sample_history(look, state)
        }
    }

    pub(super) fn view_inspector(&self) -> Element<'_, Message> {
        let Some(key) = self.selected else {
            return column![text("Select a key").size(18)].into();
        };
        if key >= self.key_count() {
            return text("key out of range").into();
        }
        let f = &self.form;
        let unsaved = self.unsaved_changes().is_some();
        let mut c = column![text(format!("Key {key}")).size(18)].spacing(10);
        c = c.push(self.view_preview(key, unsaved));
        c = c.push(labeled(
            "Shows",
            pick_list(KindChoice::ALL, Some(f.kind), Message::Kind).into(),
        ));
        match f.kind {
            KindChoice::Empty => {}
            KindChoice::Visual => {
                let img_line = match &f.image {
                    Some(id) => format!(
                        "image {}…{}",
                        &id.as_str()[..8],
                        if id.is_gif() { " (animated GIF)" } else { "" }
                    ),
                    None => "no image (background colour only)".into(),
                };
                let mut btns = row![
                    button("Choose image…").on_press(Message::PickImage),
                    button("Icon library…").on_press(Message::OpenIcons(IconTarget::Image)),
                ]
                .spacing(6);
                if f.image.is_some() {
                    btns = btns.push(button("Crop…").on_press(Message::EditCrop));
                }
                c = c.push(section(
                    "Look",
                    None,
                    column![
                        text(img_line).size(13),
                        btns,
                        labeled("Fit", pick_list(Fit::ALL, Some(f.fit), Message::Fit).into()),
                        labeled(
                            "Background",
                            picker::field(
                                "#000000",
                                &f.bg,
                                100.0,
                                Message::Bg,
                                Message::OpenPicker(ColorTarget::Bg),
                            ),
                        ),
                        labeled(
                            "Image colour",
                            picker::field(
                                "as it is",
                                &f.tint,
                                100.0,
                                Message::Tint,
                                Message::OpenPicker(ColorTarget::Tint),
                            ),
                        ),
                        text(self.tint_hint()).size(12),
                    ],
                ));
            }
            KindChoice::Live => {
                use crate::form::DataChoice;
                let seen = self
                    .live_list
                    .iter()
                    .find(|t| t.id.as_str() == f.live_id.trim());
                let from = match &f.source {
                    Some(s) => DataChoice::Source(s.choice),
                    None => DataChoice::Pushed,
                };
                let mut id_row = row![text_input("nas.disk", &f.live_id)
                    .on_input(Message::LiveId)
                    .width(200)]
                .spacing(6)
                .align_y(Alignment::Center);
                let incoming: Vec<String> = self
                    .live_list
                    .iter()
                    .filter(|t| t.last.is_some())
                    .map(|t| t.id.to_string())
                    .collect();
                if f.source.is_none() && !incoming.is_empty() {
                    id_row = id_row.push(
                        pick_list(incoming, None::<String>, Message::LiveId)
                            .placeholder("incoming…")
                            .width(150),
                    );
                }
                let mut data = column![
                    labeled(
                        "Comes from",
                        pick_list(DataChoice::all(), Some(from), Message::DataFrom).into(),
                    ),
                    labeled("Tile id", id_row.into()),
                ];
                match &f.source {
                    None => {
                        data = data.push(
                            text(match seen.and_then(|t| t.last.as_ref()) {
                                Some(p) => format!("Last push: {}", describe_push(p)),
                                None => "Nothing pushed to this id yet. Machines push to it with a token (Live tiles → Incoming).".into(),
                            })
                            .size(13),
                        );
                    }
                    Some(sf) => data = data.push(source_fields(sf)),
                }
                if let Some((id, st)) = &self.live_state {
                    if id == f.live_id.trim() {
                        let now = describe_state(st);
                        if !now.is_empty() {
                            data = data
                                .push(text(format!("Now: {now}")).size(12).style(text::secondary));
                        }
                    }
                }
                data = data.push(labeled(
                    "Grey out after",
                    row![
                        text_input("never", &f.stale_after)
                            .on_input(Message::StaleAfter)
                            .width(90),
                        text("without new values, e.g. 10m or 2h").size(12),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into(),
                ));
                c = c.push(section("Data", None, data));
                c = c.push(self.view_tile_look());
                let icon_line = match &f.image {
                    Some(id) => format!("icon {}…", &id.as_str()[..8]),
                    None => "no icon".into(),
                };
                let mut icon_row = row![
                    text(icon_line).size(13),
                    button("Choose…").on_press(Message::PickLiveIcon),
                    button("Library…").on_press(Message::OpenIcons(IconTarget::Resting)),
                ]
                .spacing(6)
                .align_y(Alignment::Center);
                if f.image.is_some() {
                    icon_row = icon_row.push(button("×").on_press(Message::ClearLiveIcon));
                }
                c = c.push(section(
                    "Resting look",
                    Some("Before the first push, and whenever no rule matches."),
                    column![
                        labeled("Icon", icon_row.into()),
                        labeled(
                            "Icon colour",
                            picker::field(
                                "as it is",
                                &f.tint,
                                100.0,
                                Message::Tint,
                                Message::OpenPicker(ColorTarget::Tint),
                            ),
                        ),
                        text("The resting icon's colour, and a rule icon's when its rule has no tint. A pushed picture is left alone.").size(12),
                        labeled(
                            "Background",
                            self.bg_control(
                                None,
                                &f.bg,
                                Message::Bg,
                                Message::OpenPicker(ColorTarget::Bg),
                                Message::Bg(String::new()),
                            ),
                        ),
                    ],
                ));
                c = c.push(self.view_rules());
            }
        }
        if f.kind != KindChoice::Empty {
            c = c.push(section(
                "Label",
                (f.kind == KindChoice::Live)
                    .then_some("Drawn over the tile; a pushed title is drawn as well."),
                column![
                    labeled(
                        "Text",
                        text_input("(none)", &f.label_text)
                            .on_input(Message::LabelText)
                            .into(),
                    ),
                    labeled(
                        "Size",
                        row![
                            slider(6.0..=48.0, f.label_size, Message::LabelSize).width(160),
                            text(format!("{:.0}px", f.label_size))
                        ]
                        .spacing(8)
                        .into(),
                    ),
                    labeled(
                        "Colour",
                        picker::field(
                            "#ffffff",
                            &f.label_color,
                            100.0,
                            Message::LabelColor,
                            Message::OpenPicker(ColorTarget::Label),
                        ),
                    ),
                    labeled(
                        "Position",
                        pick_list(LabelPosition::ALL, Some(f.label_pos), Message::LabelPos).into(),
                    ),
                ],
            ));
            let mut press = column![
                labeled(
                    "Looks",
                    row![
                        pick_list(PressChoice::all(), Some(f.press), Message::Press),
                        text(match (f.press.0, &self.profile) {
                            (None, Some(p)) => format!("({})", p.press_feedback),
                            _ => String::new(),
                        })
                        .size(13),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into(),
                ),
                labeled(
                    "Cooldown",
                    row![
                        text_input("profile's", &f.cooldown)
                            .on_input(Message::Cooldown)
                            .width(90),
                        text(match &self.profile {
                            Some(p) if f.cooldown.trim().is_empty() => {
                                format!("ms (profile: {} ms)", p.cooldown_ms)
                            }
                            _ => "ms".into(),
                        })
                        .size(13),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into(),
                ),
                self.view_action(Slot::Main, "Action"),
                self.view_action(Slot::Long, "Long press"),
            ];
            if f.kind == KindChoice::Visual {
                press = press.push(self.view_toggle());
            }
            c = c.push(section("On press", None, press));
        }
        let mut actions = row![
            button("Apply")
                .on_press(Message::Apply)
                .style(button::primary),
            button("Clear key").on_press(Message::ClearKey)
        ]
        .spacing(8);
        if f.action.choice != ActionChoice::None {
            actions = actions.push(button("Test action").on_press(Message::TestAction));
        }
        c = c.push(actions);
        if let Some(o) = &self.outcome {
            let head = format!(
                "{} {} ({} ms)",
                if o.ok { "✔" } else { "✘" },
                o.summary,
                o.duration_ms
            );
            c = c.push(text(head).size(13));
            if !o.output.is_empty() {
                c = c.push(
                    container(text(o.output.clone()).size(12).font(iced::Font::MONOSPACE))
                        .padding(6)
                        .style(container::bordered_box),
                );
            }
        }
        c.padding(4).into()
    }

    /// The inspector's preview: the form as it would look (drawn here, so an
    /// edit shows at once), or what the key shows when nothing is unapplied.
    pub(super) fn view_preview(&self, key: u8, unsaved: bool) -> Element<'_, Message> {
        let live = self.form.kind == KindChoice::Live;
        let trying = live && !self.rule_test.trim().is_empty();
        let draft = (unsaved || trying).then(|| self.draft_handle()).flatten();
        let shown = draft.clone().or_else(|| self.preview_handle(key));
        let mut side = column![].spacing(8).width(Length::Fixed(300.0));
        if unsaved {
            side = side
                .push(
                    text("Not applied yet: the deck still shows the saved key.")
                        .size(13)
                        .style(text::warning),
                )
                .push(
                    row![
                        button("Apply")
                            .on_press(Message::Apply)
                            .style(button::primary),
                        button("Discard").on_press(Message::Discard),
                    ]
                    .spacing(8),
                );
        } else {
            side = side.push(
                text(match self.anims.get(&key) {
                    Some(a) => format!(
                        "As on the key: {} frames, {:.1} s loop.",
                        a.len(),
                        a.total().as_secs_f32()
                    ),
                    None if trying => "Preview with the value below.".into(),
                    None => "As shown on the key.".into(),
                })
                .size(13),
            );
        }
        if live {
            side = side.push(
                row![
                    text("Preview a value").size(13),
                    text_input("e.g. 87 or ok", &self.rule_test)
                        .on_input(Message::RuleTest)
                        .width(120),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
            side = side.push(text(self.rule_verdict()).size(12));
        }
        let mut r = row![].spacing(12).align_y(Alignment::Center);
        if let Some(h) = shown {
            r = r.push(
                img(h)
                    .width(BIG_PX)
                    .height(BIG_PX)
                    .filter_method(img::FilterMethod::Nearest),
            );
        }
        r.push(side).into()
    }

    /// Which rule the "Preview a value" box matches.
    pub(super) fn rule_verdict(&self) -> String {
        let look = self.form_look(&self.form);
        if self.rule_test.trim().is_empty() {
            return match look {
                Some(_) => "Empty: the tile's current values.".into(),
                None => "Empty: the resting look, as before the first push.".into(),
            };
        }
        match self.form.live_rules() {
            Err(e) => e,
            Ok(built) => {
                let hit = match &look {
                    Some(l) => {
                        let st = self.preview_state(&self.form, l, &built);
                        sd_proto::rules::first_match_state(&built, Some(&st))
                    }
                    None => {
                        let v = parse_value(&self.rule_test);
                        sd_proto::rules::first_match(&built, v.as_ref())
                    }
                };
                match hit {
                    Some(r) => {
                        let i = built.iter().position(|x| x == r).unwrap_or(0);
                        format!("→ rule {} matches", i + 1)
                    }
                    None if built.is_empty() => "No rules: shown as pushed.".into(),
                    None => "→ no rule matches: shown as pushed".into(),
                }
            }
        }
    }

    /// The form drawn the way the deck would draw it, cached until the form
    /// (or a decoded image) changes.
    pub(super) fn draft_handle(&self) -> Option<img::Handle> {
        let stamp = format!(
            "{:?}|{}|{}|{}|{:?}",
            self.form,
            self.rule_test,
            self.picker_assets.len(),
            self.looks_gen,
            self.live_state
        );
        if let Some((s, h)) = &*self.draft.borrow() {
            if *s == stamp {
                return Some(h.clone());
            }
        }
        let rgb = self.render_form(&self.form, None)?;
        let (w, hgt) = rgb.dimensions();
        let rgba = image::DynamicImage::ImageRgb8(rgb).into_rgba8();
        let h = img::Handle::from_rgba(w, hgt, rgba.into_raw());
        *self.draft.borrow_mut() = Some((stamp, h.clone()));
        Some(h)
    }

    /// A visual key's second state: on, its look and its action.
    pub(super) fn view_toggle(&self) -> Element<'_, Message> {
        let f = &self.form;
        let mut c = column![checkbox(f.toggle_on)
            .label("Toggle key (two states)")
            .on_toggle(Message::ToggleOn)]
        .spacing(8);
        if !f.toggle_on {
            return c.into();
        }
        let img_line = match &f.toggle_image {
            Some(id) => format!("image {}…", &id.as_str()[..8]),
            None => "same image".into(),
        };
        let mut btns = row![
            text(img_line).size(13),
            button("Choose…").on_press(Message::PickToggleImage),
            button("Library…").on_press(Message::OpenIcons(IconTarget::Toggle)),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        if f.toggle_image.is_some() {
            btns = btns.push(button("×").on_press(Message::ClearToggleImage));
        }
        c = c
            .push(text("Each press runs the current state's action and flips to the other state. Empty fields keep the first state's look.").size(12))
            .push(labeled("Image", btns.into()))
            .push(labeled(
                "Background",
                picker::field(
                    "same",
                    &f.toggle_bg,
                    100.0,
                    Message::ToggleBg,
                    Message::OpenPicker(ColorTarget::ToggleBg),
                ),
            ))
            .push(labeled(
                "Image colour",
                picker::field(
                    "same",
                    &f.toggle_tint,
                    100.0,
                    Message::ToggleTint,
                    Message::OpenPicker(ColorTarget::ToggleTint),
                ),
            ))
            .push(labeled(
                "Label",
                text_input("same", &f.toggle_label)
                    .on_input(Message::ToggleLabel)
                    .width(220)
                    .into(),
            ))
            .push(self.view_action(Slot::Second, "Second state's action"));
        c.into()
    }

    /// One of the key's actions: the kind, then its fields.
    pub(super) fn view_action(&self, slot: Slot, title: &'static str) -> Element<'_, Message> {
        let a = self.act(slot);
        let ed = &self.editors[slot.i()];
        let m = move |e: fn(String) -> ActEdit| move |v: String| Message::Act(slot, e(v));
        let mut c = column![labeled(
            title,
            pick_list(ActionChoice::ALL, Some(a.choice), move |x| {
                Message::Act(slot, ActEdit::Choice(x))
            })
            .into(),
        )]
        .spacing(8);
        let timeout = || {
            labeled(
                "Timeout (s)",
                text_input("10", &a.timeout)
                    .on_input(m(ActEdit::Timeout))
                    .width(80)
                    .into(),
            )
        };
        match a.choice {
            ActionChoice::None => {}
            ActionChoice::Command => {
                c = c
                    .push(text("Program and arguments, one per line (no shell unless enabled). Runs as the daemon's user with its environment.").size(12))
                    .push(text_editor(&ed.argv).on_action(move |x| Message::Act(slot, ActEdit::Argv(x))).height(90))
                    .push(checkbox(a.shell).label("Run through the shell (sh -c / cmd /C)").on_toggle(move |b| Message::Act(slot, ActEdit::Shell(b))))
                    .push(labeled("Working dir", text_input("(daemon's)", &a.cwd).on_input(m(ActEdit::Cwd)).into()))
                    .push(timeout());
            }
            ActionChoice::Http => {
                c = c
                    .push(labeled("Method", pick_list(HttpMethod::ALL, Some(a.method), move |x| Message::Act(slot, ActEdit::Method(x))).into()))
                    .push(labeled("URL", text_input("http://host/path", &a.url).on_input(m(ActEdit::Url)).into()))
                    .push(text("Headers, `Name: value` per line").size(12))
                    .push(text_editor(&ed.headers).on_action(move |x| Message::Act(slot, ActEdit::Headers(x))).height(60))
                    .push(text("Body. {{tile.title}}, {{tile.progress}}, {{tile.lines.0}} insert live state.").size(12))
                    .push(text_editor(&ed.body).on_action(move |x| Message::Act(slot, ActEdit::Body(x))).height(80))
                    .push(timeout());
            }
            ActionChoice::Page => {
                let here = self.profile.as_ref().map(|p| p.name.clone());
                let pages: Vec<ProfileName> = self
                    .profiles
                    .iter()
                    .filter(|p| Some(*p) != here.as_ref())
                    .cloned()
                    .collect();
                c = c
                    .push(labeled(
                        "Page",
                        pick_list(pages, a.page.clone(), move |p| Message::Act(slot, ActEdit::Page(p)))
                            .placeholder("choose a profile…")
                            .into(),
                    ))
                    .push(text("Pages are profiles: this deck switches to that profile and keeps its brightness. Put a Back key on the page to return. Create profiles under Settings.").size(12));
            }
            ActionChoice::Back => {
                c = c.push(
                    text("Returns this deck to the page it came from (it remembers up to 16).")
                        .size(12),
                );
            }
            ActionChoice::Brightness => {
                c = c.push(labeled(
                    "Step (%)",
                    row![
                        text_input("10", &a.step)
                            .on_input(m(ActEdit::Step))
                            .width(80),
                        text("e.g. 10 for brighter, -10 for dimmer. Saved to the profile.")
                            .size(12),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into(),
                ));
            }
            ActionChoice::OpenUrl => {
                c = c
                    .push(labeled(
                        "URL",
                        text_input("https://…", &a.target)
                            .on_input(m(ActEdit::Target))
                            .into(),
                    ))
                    .push(
                        text("Opened in this computer's default browser (or the app for its scheme, e.g. mailto:), as the daemon's user.")
                            .size(12),
                    );
            }
            ActionChoice::OpenFile => {
                c = c
                    .push(labeled(
                        "File",
                        row![
                            text_input("a full path", &a.target)
                                .on_input(m(ActEdit::Target))
                                .width(Length::Fill),
                            button("Choose file…")
                                .on_press(Message::Act(slot, ActEdit::PickTarget { folder: false })),
                            button("Folder…")
                                .on_press(Message::Act(slot, ActEdit::PickTarget { folder: true })),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center)
                        .into(),
                    ))
                    .push(
                        text("Opened like a double-click, as the daemon's user: a document in its app, a folder in the file manager. A program (.exe, .bat, a shortcut) runs. On Linux a program usually opens in the file manager instead; use \"Run a command\" to run one.")
                            .size(12),
                    );
            }
            ActionChoice::Sequence => {
                c = c.push(text("Runs each step in turn and stops at the first that fails. Commands are split on spaces (\"quote\" words with spaces); their working dir and timeout are the defaults.").size(12));
                let pages: Vec<ProfileName> = self.profiles.clone();
                for (i, s) in a.steps.iter().enumerate() {
                    use crate::form::StepChoice;
                    let mut r = row![text(format!("{}.", i + 1)).width(22)]
                        .spacing(6)
                        .align_y(Alignment::Center);
                    if s.kept.is_some() {
                        r = r.push(text(s.summary()).size(13).width(Length::Fill)).push(
                            button(text("Edit here").size(12))
                                .on_press(Message::Act(slot, ActEdit::SeqSimplify(i))),
                        );
                    } else {
                        r = r.push(
                            pick_list(StepChoice::ALL, Some(s.choice), move |k| {
                                Message::Act(slot, ActEdit::SeqKind(i, k))
                            })
                            .width(120),
                        );
                        match s.choice {
                            StepChoice::Page => {
                                r = r.push(
                                    pick_list(pages.clone(), s.page.clone(), move |p| {
                                        Message::Act(slot, ActEdit::SeqPage(i, p))
                                    })
                                    .placeholder("profile…")
                                    .width(Length::Fill),
                                );
                            }
                            StepChoice::Back => {
                                r = r.push(
                                    text("to the previous page").size(13).width(Length::Fill),
                                );
                            }
                            k => {
                                if k == StepChoice::Http {
                                    r = r.push(
                                        pick_list(HttpMethod::ALL, Some(s.method), move |m| {
                                            Message::Act(slot, ActEdit::SeqMethod(i, m))
                                        })
                                        .width(90),
                                    );
                                }
                                r = r.push(
                                    text_input(k.hint(), &s.text)
                                        .on_input(move |t| {
                                            Message::Act(slot, ActEdit::SeqText(i, t))
                                        })
                                        .width(Length::Fill),
                                );
                            }
                        }
                    }
                    r = r
                        .push(button(text("↑").size(12)).on_press_maybe(
                            (i > 0).then_some(Message::Act(slot, ActEdit::SeqUp(i))),
                        ))
                        .push(
                            button(text("×").size(12))
                                .style(button::danger)
                                .on_press(Message::Act(slot, ActEdit::SeqRemove(i))),
                        );
                    c = c.push(r);
                }
                if a.steps.len() < sd_proto::profile::MAX_SEQUENCE_STEPS {
                    c = c.push(button("+ Add step").on_press(Message::Act(slot, ActEdit::SeqAdd)));
                }
            }
        }
        c.into()
    }

    /// The inspector's Look section: which look, its colours, the elements.
    pub(super) fn view_tile_look(&self) -> Element<'_, Message> {
        use crate::looks::LookPick;
        let f = &self.form;
        let auto = f.source_default_look();
        let mut picks = vec![LookPick::Auto, LookPick::Classic];
        picks.extend(self.looks.keys().map(|n| LookPick::Named(n.clone())));
        picks.push(LookPick::Blank);
        let mut c = column![labeled(
            "Look",
            row![
                pick_list(picks, Some(f.look.pick.clone()), |p| Message::TileLook(
                    TileLookEdit::Pick(p)
                )),
                text(match (&f.look.pick, auto) {
                    (LookPick::Auto, Some(a)) => format!("({a}, the source's look)"),
                    (LookPick::Auto, None) => "(classic)".into(),
                    _ => String::new(),
                })
                .size(12),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into(),
        )];
        let look = self.form_look(f);
        let Some(look) = look else {
            c = c.push(
                text("The classic layout: the pushed title, lines and progress bar. Pick a look to lay out named values your own way.")
                    .size(12),
            );
            return section("Look", None, c);
        };
        let names = crate::looks::names_in(&look);
        if !names.is_empty() {
            c = c.push(text(format!("Shows: {}", names.join(", "))).size(12));
        }
        if !look.stops.is_empty() {
            c = c.push(
                text(format!(
                    "Thresholds (edit them on the Looks tab): {}",
                    crate::looks::describe_stops(&look.stops)
                ))
                .size(12),
            );
        }
        let base = f.look.base(auto).and_then(|b| self.looks.get(b));
        for (i, n) in self.look_color_names().into_iter().enumerate() {
            let own = base
                .and_then(|b| b.colors.get(&n))
                .map(|c| c.to_string())
                .unwrap_or_default();
            let v = f.look.colors.get(&n).cloned().unwrap_or_default();
            let name = n.clone();
            c = c.push(
                row![
                    text(n).width(110),
                    swatch_field(
                        own,
                        v,
                        move |s| Message::TileLook(TileLookEdit::Color(name.clone(), s)),
                        Message::OpenPicker(ColorTarget::LookColor(i)),
                    ),
                    text("empty = the look's").size(12),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
        match &f.look.elements {
            None => {
                c = c.push(
                    row![
                        text(format!("{} elements from the look.", look.elements.len())).size(13),
                        button("Edit elements for this key")
                            .on_press(Message::TileLook(TileLookEdit::Customize)),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                );
            }
            Some(els) => {
                c = c
                    .push(
                        row![
                            text("This key's own elements:").size(13),
                            button("Use the look's again")
                                .on_press(Message::TileLook(TileLookEdit::Reset)),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    )
                    .push(crate::looks::view_elements(
                        els,
                        None,
                        &look.colors,
                        |i, e| Message::TileLook(TileLookEdit::Elem(i, e)),
                        |k| Message::TileLook(TileLookEdit::Add(k)),
                    ));
            }
        }
        c = c.push(
            row![
                text_input("my-look", &self.look_save_name)
                    .on_input(|s| Message::TileLook(TileLookEdit::SaveName(s)))
                    .width(140),
                button("Save as look").on_press(Message::TileLook(TileLookEdit::SaveAs)),
                text("to reuse it on other keys").size(12),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
        section(
            "Look",
            Some("How the values are laid out. Rules below can change its named colours by value."),
            c,
        )
    }

    pub(super) fn view_rules(&self) -> Element<'_, Message> {
        let rules = &self.form.rules;
        let mut c = column![].spacing(6);
        for (i, r) in rules.iter().enumerate() {
            let e = move |f: fn(String) -> RuleEdit| move |v: String| Message::Rule(i, f(v));
            let cond: Element<_> = match r.cond {
                CondChoice::Always => text("").into(),
                CondChoice::Equals => text_input("ok", &r.pattern)
                    .on_input(e(RuleEdit::Pattern))
                    .width(160)
                    .into(),
                CondChoice::Regex => text_input("^warn|err", &r.pattern)
                    .on_input(e(RuleEdit::Pattern))
                    .width(160)
                    .into(),
                CondChoice::Range => row![
                    text_input("min", &r.min)
                        .on_input(e(RuleEdit::Min))
                        .width(70),
                    text("and"),
                    text_input("max", &r.max)
                        .on_input(e(RuleEdit::Max))
                        .width(70),
                ]
                .spacing(4)
                .align_y(Alignment::Center)
                .into(),
            };
            let icon: Element<_> = match &r.icon {
                Some(id) => row![
                    text(format!("icon {}…", &id.as_str()[..6])).size(12),
                    button("×").on_press(Message::Rule(i, RuleEdit::ClearIcon)),
                ]
                .spacing(4)
                .align_y(Alignment::Center)
                .into(),
                None => row![
                    button("Choose…").on_press(Message::Rule(i, RuleEdit::PickIcon)),
                    button("Library…").on_press(Message::OpenIcons(IconTarget::Rule(i))),
                    text(if self.form.image.is_some() {
                        "(the resting icon)"
                    } else {
                        "(none)"
                    })
                    .size(12),
                ]
                .spacing(4)
                .align_y(Alignment::Center)
                .into(),
            };
            let head = row![
                text(format!("{}.", i + 1)).width(22),
                text("When"),
                text_input("value", &r.field)
                    .on_input(e(RuleEdit::Field))
                    .width(90),
                pick_list(CondChoice::ALL, Some(r.cond), move |c| Message::Rule(
                    i,
                    RuleEdit::Cond(c)
                )),
                cond,
                space::horizontal(),
                button("↑").on_press(Message::Rule(i, RuleEdit::Up)),
                button("↓").on_press(Message::Rule(i, RuleEdit::Down)),
                button("✕")
                    .on_press(Message::Rule(i, RuleEdit::Remove))
                    .style(button::danger),
            ]
            .spacing(6)
            .align_y(Alignment::Center);
            let small = |t: &'static str| text(t).size(13);
            let look = row![
                small("Background"),
                self.bg_control(
                    Some(i),
                    &r.bg,
                    e(RuleEdit::Bg),
                    Message::OpenPicker(ColorTarget::RuleBg(i)),
                    Message::Rule(i, RuleEdit::Bg(String::new())),
                ),
                small("Text colour"),
                picker::field(
                    "#rrggbb",
                    &r.fg,
                    80.0,
                    e(RuleEdit::Fg),
                    Message::OpenPicker(ColorTarget::RuleFg(i)),
                ),
                small("Title"),
                text_input("as pushed", &r.text)
                    .on_input(e(RuleEdit::Text))
                    .width(110),
            ]
            .spacing(6)
            .align_y(Alignment::Center);
            let look2 = row![
                small("Icon"),
                icon,
                small("Icon tint"),
                picker::field(
                    "#rrggbb",
                    &r.tint,
                    80.0,
                    e(RuleEdit::Tint),
                    Message::OpenPicker(ColorTarget::RuleTint(i)),
                ),
            ]
            .spacing(6)
            .align_y(Alignment::Center);
            let mut rule_col = column![head, look, look2].spacing(6);
            if self.form_look(&self.form).is_some() {
                let mut colors = row![small("Look colours")]
                    .spacing(6)
                    .align_y(Alignment::Center);
                for (j, (name, hex)) in r.colors.iter().enumerate() {
                    colors = colors.push(
                        text_input("name", name)
                            .on_input(move |v| Message::Rule(i, RuleEdit::ColorName(j, v)))
                            .width(70),
                    );
                    colors = colors.push(picker::field(
                        "#rrggbb",
                        hex,
                        70.0,
                        move |v| Message::Rule(i, RuleEdit::ColorValue(j, v)),
                        Message::OpenPicker(ColorTarget::RuleColor(i, j)),
                    ));
                    colors = colors.push(
                        button(text("×").size(12))
                            .on_press(Message::Rule(i, RuleEdit::ColorRemove(j))),
                    );
                }
                colors = colors.push(
                    button(text("+").size(12)).on_press(Message::Rule(i, RuleEdit::ColorAdd)),
                );
                rule_col = rule_col.push(colors);
            }
            if let Some(n) = self.tint_note(i, false) {
                rule_col = rule_col.push(text(n).size(12).style(text::warning));
            }
            c = c.push(
                container(rule_col)
                    .padding(6)
                    .style(container::bordered_box)
                    .width(Length::Fill),
            );
        }
        c = c.push(button("+ Add rule").on_press(Message::RuleAdd));
        section(
            "Rules",
            Some("Tried in order; the first match changes the look. Each tests a value: the one named after When (e.g. percent), else the pushed value (or the title if there's none). Empty fields keep the look and what was pushed. Try one with \"Preview a value\" above."),
            c,
        )
    }
}

/// A built-in source's fields (the inspector's Data section).
pub(super) fn source_fields(f: &crate::form::SourceForm) -> iced::widget::Column<'_, Message> {
    use crate::form::SourceChoice as C;
    let input = |ph: &'static str, v: &str, field: SrcField, w: f32| {
        text_input(ph, v)
            .on_input(move |x| Message::SrcField(field, x))
            .width(w)
    };
    let mut form = column![].spacing(6);
    match f.choice {
        C::Http => {
            form = form
                .push(labeled(
                    "URL",
                    input(
                        "https://example.com/stats.json",
                        &f.url,
                        SrcField::Url,
                        320.0,
                    )
                    .into(),
                ))
                .push(labeled(
                    "Value at",
                    row![
                        input("/data/count", &f.value, SrcField::Value, 160.0),
                        text("JSON pointer; empty = the whole reply").size(12),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into(),
                ))
                .push(labeled(
                    "Header",
                    input(
                        "Authorization: Bearer …",
                        &f.header,
                        SrcField::Header,
                        320.0,
                    )
                    .into(),
                ))
                .push(labeled(
                    "Line",
                    row![
                        input("{value} online", &f.line, SrcField::Line, 160.0),
                        text("bar of value /").size(12),
                        input("max", &f.max, SrcField::Max, 70.0),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into(),
                ));
            if !f.fields.is_empty() {
                let names: Vec<String> =
                    f.fields.iter().map(|(k, v)| format!("{k} = {v}")).collect();
                form = form.push(
                    text(format!(
                        "Named values (set with the CLI): {}",
                        names.join(", ")
                    ))
                    .size(12),
                );
            }
        }
        C::Command => {
            form = form
                .push(labeled(
                    "Command",
                    input(
                        if f.shell {
                            "df -h / | tail -1"
                        } else {
                            "sensors -j"
                        },
                        &f.command,
                        SrcField::Command,
                        320.0,
                    )
                    .into(),
                ))
                .push(labeled(
                    "",
                    row![
                        checkbox(f.shell)
                            .label(if cfg!(windows) {
                                "Through cmd /C (pipes, built-ins)"
                            } else {
                                "Through sh -c (pipes, $VARS)"
                            })
                            .on_toggle(Message::SrcShell),
                        text("Kill after").size(12),
                        input("10", &f.timeout, SrcField::Timeout, 50.0),
                        text("s").size(12),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into(),
                ))
                .push(labeled(
                    "Value at",
                    row![
                        input("/temp", &f.value, SrcField::Value, 160.0),
                        text("JSON pointer; empty = the first line of output").size(12),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into(),
                ))
                .push(labeled(
                    "Line",
                    row![
                        input("{value} °C", &f.line, SrcField::Line, 160.0),
                        text("bar of value /").size(12),
                        input("max", &f.max, SrcField::Max, 70.0),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into(),
                ));
            if !f.fields.is_empty() {
                let names: Vec<String> =
                    f.fields.iter().map(|(k, v)| format!("{k} = {v}")).collect();
                form = form.push(
                    text(format!(
                        "Named values (set with the CLI): {}",
                        names.join(", ")
                    ))
                    .size(12),
                );
            }
        }
        C::Clock => {
            form = form.push(labeled(
                "Format",
                row![
                    input("%H:%M", &f.time, SrcField::Time, 100.0),
                    input("%a %-d %b", &f.date, SrcField::Date, 120.0),
                    text("time and date, strftime").size(12),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .into(),
            ));
        }
        C::Disk => {
            form = form.push(labeled(
                "Disk holding",
                input(
                    if cfg!(windows) { "C:\\" } else { "/" },
                    &f.path,
                    SrcField::Path,
                    240.0,
                )
                .into(),
            ));
        }
        C::Cpu | C::Memory => {}
        C::Gpu | C::GpuMemory => {
            form = form.push(
                text("Windows: any graphics card. Linux: an AMD card, or NVIDIA with nvidia-smi installed. With several cards, the one with the most video memory.")
                    .size(12)
                    .width(420),
            );
        }
    }
    let every_hint = match f.choice {
        C::Http => "default 60 s, at least 5",
        C::Command => "default 60 s, at least 2",
        C::Clock => "a clock ticks every second",
        C::Cpu => "default 2 s",
        C::Memory | C::GpuMemory => "default 5 s",
        C::Gpu => "default 2 s",
        C::Disk => "default 60 s",
    };
    form.push(labeled(
        "Title",
        input(
            match f.choice {
                C::Cpu => "CPU",
                C::Memory => "RAM",
                C::Gpu => "GPU",
                C::GpuMemory => "VRAM",
                C::Disk => "Disk",
                C::Clock => "none",
                C::Http | C::Command => "none: the value is the title",
            },
            &f.title,
            SrcField::Title,
            160.0,
        )
        .into(),
    ))
    .push(labeled(
        "Every",
        row![
            input("default", &f.every, SrcField::Every, 80.0),
            text(every_hint).size(12),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into(),
    ))
    .push(
        text(match f.choice {
            C::Http => "The value goes to the rules, like a pushed one. A failed fetch shows value \"error\" and why.",
            C::Command => "Runs on this machine as you, every few seconds: the program itself, not a shell, unless ticked. A non-zero exit shows value \"error\" and the first line it printed to stderr.",
            C::Disk => "Values: free, used, total, free_percent, used_percent (the rules' value is the % free); free_gb, used_gb, total_gb as numbers, for a look's own rounding ({free_gb:.0} GB).",
            C::Clock => "Values: time, date.",
            C::Memory => "Values: percent, used, total, free, detail; used_gb, total_gb, free_gb as numbers, for a look's own rounding ({used_gb:.1} GB).",
            C::Cpu => "Values: percent.",
            C::Gpu => "Values: percent, name (the card).",
            C::GpuMemory => "Values: percent, used, total, free, detail, name; used_gb, total_gb, free_gb as numbers (GiB), for a look's own rounding ({used_gb:.1} / {total_gb:.0} GB).",
        })
        .size(12),
    )
}
