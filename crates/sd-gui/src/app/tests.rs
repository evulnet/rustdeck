use super::*;

fn app() -> App {
    App::new(DevHooks::default()).0
}

fn image_file(dir: &std::path::Path) -> PathBuf {
    let p = dir.join("cat.png");
    std::fs::write(&p, b"not really a png; the daemon checks").unwrap();
    p
}

#[test]
fn finished_notices_clear_after_a_while_but_progress_stays() {
    let mut a = app();
    let _ = a.update(Message::Reply(Reply::Saved("deck name saved"), Ok(R::Ok)));
    assert_eq!(a.notice.as_deref(), Some("deck name saved"));
    let _ = a.update(Message::Tick);
    assert!(a.notice.is_some(), "not yet");
    a.notice_at -= NOTICE_TTL;
    let _ = a.update(Message::Tick);
    assert!(a.notice.is_none());

    a.notice = Some("writing backup…".into());
    a.notice_at -= NOTICE_TTL;
    let _ = a.update(Message::Tick);
    assert!(a.notice.is_some(), "still working");
}

#[test]
fn a_tint_with_nothing_to_tint_is_flagged() {
    let mut a = app();
    a.form.kind = KindChoice::Live;
    a.form.rules.push(Default::default());
    assert!(a.tint_note(0, false).is_none(), "no tint, nothing to say");
    a.form.rules[0].tint = "#20c040".into();
    assert!(a.tint_note(0, false).unwrap().contains("needs an icon"));
    // The tile's resting icon counts: the tint recolours it.
    let id = AssetId::new(format!("{}.jpg", "b".repeat(64))).unwrap();
    a.form.image = Some(id.clone());
    assert!(a.tint_note(0, false).is_none());
    assert!(!a.bg_covered(Some(0)), "not decoded yet: no guess");
    let photo = image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 10, 10, 255]));
    a.picker_assets.insert(id, sd_render::Decoded::Still(photo));
    assert!(a.bg_covered(Some(0)), "an opaque icon hides the background");
    assert!(a.bg_covered(None));
    assert!(a
        .picker_note(ColorTarget::RuleTint(0))
        .unwrap()
        .contains("washed"));
}

/// A live tile on key 3 showing `sys.mem`, which a memory source feeds.
fn app_with_source() -> App {
    let mut a = app();
    let mut p = Profile::new(sd_proto::ProfileName::default());
    p.set_tile(sd_proto::Tile {
        key: 3,
        content: Content::Live {
            id: TileId::new("sys.mem").unwrap(),
            icon: None,
            bg: None,
            stale_after_secs: None,
            rules: vec![],
            look: None,
            tint: None,
        },
        ..sd_proto::Tile::visual(3)
    });
    a.profile = Some(p);
    let settings = DaemonSettings {
        sources: vec![
            sd_proto::Source {
                tile: TileId::new("sys.mem").unwrap(),
                kind: sd_proto::SourceKind::Memory,
                title: None,
                every_secs: None,
            },
            // A second one after it: an unchanged first one keeps its place.
            sd_proto::Source {
                tile: TileId::new("sys.clock").unwrap(),
                kind: sd_proto::SourceKind::Clock {
                    time: None,
                    date: None,
                },
                title: None,
                every_secs: None,
            },
        ],
        ..Default::default()
    };
    let _ = a.update(Message::Reply(
        Reply::Settings,
        Ok(R::Settings { settings }),
    ));
    let _ = a.update(Message::Reply(
        Reply::Looks,
        Ok(R::Looks {
            looks: sd_proto::look::builtin_looks(),
            builtin: vec![],
            problems: vec![],
        }),
    ));
    let _ = a.update(Message::SelectKey(3));
    a
}

#[test]
fn the_inspector_edits_a_tiles_source_in_place() {
    use crate::form::{DataChoice, SourceChoice};
    let mut a = app_with_source();
    assert_eq!(
        a.form.source.as_ref().map(|s| s.choice),
        Some(SourceChoice::Memory)
    );
    assert_eq!(a.unsaved_changes(), None);
    // The memory source's look is the default, and it's what the draft draws.
    assert_eq!(a.form.source_default_look(), Some("meter"));
    assert!(a.form_look(&a.form).is_some());
    let _ = a.update(Message::SrcField(SrcField::Title, "RAM".into()));
    assert_eq!(a.unsaved_changes(), Some(3));
    let list = a.source_change().unwrap().unwrap();
    assert_eq!(list[0].title.as_deref(), Some("RAM"));
    assert_eq!(list[1].tile.as_str(), "sys.clock");
    // Switching to CPU replaces the source on the same id.
    let _ = a.update(Message::DataFrom(DataChoice::Source(SourceChoice::Cpu)));
    let list = a.source_change().unwrap().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].kind, sd_proto::SourceKind::Cpu);
    // Pushed: the source goes.
    let _ = a.update(Message::DataFrom(DataChoice::Pushed));
    assert_eq!(a.source_change().unwrap().unwrap().len(), 1);
    // A new id gets a source; the old one stays (another profile may
    // show it).
    let _ = a.update(Message::DataFrom(DataChoice::Source(SourceChoice::Disk)));
    let _ = a.update(Message::LiveId("sys.disk".into()));
    let list = a.source_change().unwrap().unwrap();
    let ids: Vec<&str> = list.iter().map(|s| s.tile.as_str()).collect();
    assert_eq!(ids, ["sys.mem", "sys.clock", "sys.disk"]);
    // Applying sends the settings; nothing counts as saved until the
    // daemon takes them, then the profile follows.
    let _ = a.update(Message::Apply);
    assert!(a.error.is_none(), "{:?}", a.error);
    let saved = |a: &App| a.settings_saved.as_ref().unwrap().sources.len();
    assert_eq!(saved(&a), 2);
    let mut s = a.settings_saved.clone().unwrap();
    s.sources = list;
    let p = a.profile.clone().unwrap();
    let reply = |b| Reply::SourcesSaved(Box::new(b));
    let _ = a.update(Message::Reply(
        reply((s.clone(), p.clone(), "saved")),
        Err("bad clock format".into()),
    ));
    assert_eq!(saved(&a), 2, "refused: still unsaved");
    assert!(a.error.is_some());
    let _ = a.update(Message::Reply(reply((s, p, "saved")), Ok(R::Ok)));
    assert_eq!(saved(&a), 3);
}

#[test]
fn typing_an_id_shows_a_matching_source_only_while_it_matches() {
    use crate::form::{DataChoice, SourceChoice};
    let mut a = app_with_source();
    // A new key's draft: a CPU source on an id of its own.
    let _ = a.update(Message::DataFrom(DataChoice::Source(SourceChoice::Cpu)));
    let _ = a.update(Message::LiveId("sys.mem".into()));
    assert_eq!(
        a.form.source.as_ref().map(|s| s.choice),
        Some(SourceChoice::Memory),
        "the saved source on that id"
    );
    let _ = a.update(Message::LiveId("sys.mem2".into()));
    assert_eq!(
        a.form.source.as_ref().map(|s| s.choice),
        Some(SourceChoice::Cpu),
        "its own back"
    );
}

#[test]
fn dragging_on_the_looks_preview_moves_the_element_under_the_pointer() {
    let mut a = app_with_source();
    let _ = a.update(Message::Lib(LibEdit::Open("meter".into())));
    let bar = a
        .lib
        .elements
        .iter()
        .position(|e| e.kind == crate::looks::ElemKind::Bar)
        .unwrap();
    let at = |y_pct: f32| {
        Message::Lib(LibEdit::CanvasMove(iced::Point::new(
            BIG_PX / 2.0,
            y_pct / 100.0 * BIG_PX,
        )))
    };
    let _ = a.update(at(89.0));
    let _ = a.update(Message::Lib(LibEdit::CanvasDown));
    assert_eq!(a.lib_canvas.selected, Some(bar));
    let _ = a.update(at(59.0));
    let _ = a.update(Message::Lib(LibEdit::CanvasUp));
    assert_eq!(a.lib.elements[bar].y, 54.0);
    // Released: moving no longer drags.
    let _ = a.update(at(20.0));
    assert_eq!(a.lib.elements[bar].y, 54.0);
    assert!(a.lib.to_look().is_ok());
}

#[test]
fn recolouring_the_automatic_look_pins_it_and_rules_set_named_colours() {
    use crate::looks::LookPick;
    let mut a = app_with_source();
    let names = a.look_color_names();
    assert_eq!(names, vec!["accent".to_string()]);
    let _ = a.update(Message::TileLook(TileLookEdit::Color(
        "accent".into(),
        "#4090ff".into(),
    )));
    assert_eq!(a.form.look.pick, LookPick::Named("meter".into()));
    let _ = a.update(Message::RuleAdd);
    let _ = a.update(Message::Rule(0, RuleEdit::Cond(CondChoice::Range)));
    let _ = a.update(Message::Rule(0, RuleEdit::Min("95".into())));
    let _ = a.update(Message::Rule(0, RuleEdit::Field("percent".into())));
    let _ = a.update(Message::Rule(0, RuleEdit::ColorAdd));
    assert_eq!(a.form.rules[0].colors[0].0, "accent");
    let t = a.form.to_tile(3).unwrap().unwrap();
    let Content::Live { look, rules, .. } = &t.content else {
        panic!()
    };
    assert_eq!(
        look.as_ref().unwrap().colors["accent"],
        Color([0x40, 0x90, 0xff])
    );
    assert_eq!(rules[0].field.as_deref(), Some("percent"));
    assert!(rules[0].colors.contains_key("accent"));
    // Preview 97: the rule's red, in the bar.
    a.rule_test = "97".into();
    let img = a.render_form(&a.form, None).unwrap();
    assert_eq!(
        img.get_pixel(10, (0.89 * 72.0) as u32).0,
        [0xe0, 0x30, 0x30]
    );
    // Its own elements, then "Save as look" makes the tile use the new look.
    let _ = a.update(Message::TileLook(TileLookEdit::Customize));
    assert_eq!(a.form.look.elements.as_ref().unwrap().len(), 4);
    let _ = a.update(Message::TileLook(TileLookEdit::SaveName(
        "blue-meter".into(),
    )));
    let _ = a.update(Message::TileLook(TileLookEdit::SaveAs));
    assert!(a.error.is_none(), "{:?}", a.error);
    assert_ne!(
        a.form.look.pick,
        LookPick::Named("blue-meter".into()),
        "not before the daemon saved it"
    );
    let saved = |r| Message::Reply(Reply::TileLookSaved("blue-meter".into(), Some(3)), r);
    let _ = a.update(saved(Err("disk full".into())));
    assert_ne!(a.form.look.pick, LookPick::Named("blue-meter".into()));
    let _ = a.update(saved(Ok(R::Ok)));
    assert_eq!(a.form.look.pick, LookPick::Named("blue-meter".into()));
}

fn app_with_tiles() -> App {
    let mut a = app();
    let mut p = Profile::new(sd_proto::ProfileName::default());
    for key in [1, 2] {
        p.set_tile(sd_proto::Tile {
            key,
            content: Content::default_visual(),
            label: Some(sd_proto::Label::new("Hi")),
            action: Some(sd_proto::Action::Command {
                argv: vec!["notify-send".into(), "hi".into()],
                shell: false,
                cwd: None,
                env: Default::default(),
                timeout_secs: 10,
            }),
            press_feedback: None,
            cooldown_ms: None,
            long_press: None,
            toggle: None,
        });
    }
    a.profile = Some(p);
    let _ = a.update(Message::SelectKey(1));
    a
}

#[test]
fn quitting_with_unapplied_changes_asks_first() {
    let mut a = app_with_tiles();
    assert_eq!(a.unsaved_changes(), None, "just loaded");
    let id = iced::window::Id::unique();
    let _ = a.update(Message::CloseRequested(id));
    assert!(a.leaving.is_none(), "nothing to lose: closes");

    a.form.label_text = "Hello".into();
    assert_eq!(a.unsaved_changes(), Some(1));
    let _ = a.update(Message::CloseRequested(id));
    assert!(matches!(
        a.leaving.as_deref(),
        Some(Message::CloseRequested(_))
    ));
    let _ = a.update(Message::KeepEditing);
    assert!(a.leaving.is_none());
    assert_eq!(a.form.label_text, "Hello", "edits kept");

    // Applying clears it; a form that doesn't parse counts as a change.
    let _ = a.update(Message::Apply);
    assert_eq!(a.unsaved_changes(), None);
    a.form.bg = "not a colour".into();
    assert_eq!(a.unsaved_changes(), Some(1));
    let _ = a.update(Message::CloseRequested(id));
    let _ = a.update(Message::ApplyAndGo);
    assert!(a.error.is_some() && a.leaving.is_none(), "stays to fix it");
    assert!(a.after_save.is_none());
}

#[test]
fn a_click_selects_and_a_drag_moves_the_key() {
    let mut a = app_with_tiles();
    let _ = a.update(Message::KeyDown(2));
    let _ = a.update(Message::KeyUp(2));
    assert_eq!(
        a.selected,
        Some(2),
        "press and release on one key is a click"
    );

    let _ = a.update(Message::KeyDown(2));
    let _ = a.update(Message::KeyHover(4));
    assert_eq!(a.key_drag, Some((2, 4)));
    let _ = a.update(Message::KeyUp(4));
    assert_eq!(a.key_drag, None);
    assert_eq!(a.notice.as_deref(), Some("moved key 2 to 4"));
    assert_eq!(a.selected, Some(4), "the selection follows the tile");

    // Dragging an empty key does nothing; leaving the grid cancels a drag.
    a.notice = None;
    let _ = a.update(Message::KeyDown(0));
    let _ = a.update(Message::KeyUp(3));
    assert_eq!(a.notice, None);
    let _ = a.update(Message::KeyDown(1));
    let _ = a.update(Message::GridLeft);
    let _ = a.update(Message::KeyUp(2));
    assert_eq!(a.notice, None);
    assert_eq!(
        a.selected,
        Some(2),
        "a release after leaving is just a click"
    );
}

#[test]
fn moving_a_key_with_unapplied_changes_asks_first() {
    let mut a = app_with_tiles();
    a.form.label_text = "Edited".into();
    let _ = a.update(Message::KeyDown(2));
    let _ = a.update(Message::KeyUp(1));
    assert!(a.leaving.is_some());
    assert_eq!(a.selected, Some(1));
    assert_eq!(a.form.label_text, "Edited");
}

#[test]
fn switching_keys_with_unapplied_changes_asks_first() {
    let mut a = app_with_tiles();
    a.form.label_text = "Edited".into();
    let _ = a.update(Message::SelectKey(1));
    assert_eq!(
        a.form.label_text, "Edited",
        "clicking the same key keeps edits"
    );
    assert!(a.leaving.is_none());

    let _ = a.update(Message::SelectKey(2));
    assert_eq!(a.selected, Some(1), "held until the user decides");
    assert!(a.leaving.is_some());
    let _ = a.update(Message::DiscardAndGo);
    assert_eq!(a.selected, Some(2));
    assert_eq!(a.form.label_text, "Hi");
    assert_eq!(
        a.profile
            .as_ref()
            .unwrap()
            .tile(1)
            .unwrap()
            .label
            .as_ref()
            .unwrap()
            .text,
        "Hi",
        "discarded, not saved"
    );

    // Apply and switch: saved locally now, the switch waits for the reply.
    a.form.label_text = "Two".into();
    let _ = a.update(Message::SelectKey(1));
    let _ = a.update(Message::ApplyAndGo);
    assert_eq!(
        a.profile
            .as_ref()
            .unwrap()
            .tile(2)
            .unwrap()
            .label
            .as_ref()
            .unwrap()
            .text,
        "Two"
    );
    assert!(matches!(
        a.after_save.as_deref(),
        Some(Message::SelectKey(1))
    ));
    let _ = a.update(Message::Reply(Reply::Saved("saved"), Ok(R::Ok)));
    assert_eq!(a.selected, Some(1));
    assert!(a.after_save.is_none());

    // Switching profile is guarded too.
    a.form.label_text = "Three".into();
    let _ = a.update(Message::SwitchProfile(sd_proto::ProfileName::default()));
    assert!(matches!(
        a.leaving.as_deref(),
        Some(Message::SwitchProfile(_))
    ));
}

#[test]
fn the_icon_library_fills_the_chosen_slot() {
    let mut a = app();
    a.form.kind = KindChoice::Live;
    a.form.rules.push(Default::default());
    let _ = a.update(Message::OpenIcons(IconTarget::Rule(0)));
    assert_eq!(a.icon_previews.len(), sd_render::icons::ICONS.len());
    let _ = a.update(Message::IconChosen("check"));
    assert!(a.icons_for.is_none(), "closes once picked");
    let id = AssetId::new(format!("{}.svg", "d".repeat(64))).unwrap();
    let _ = a.update(Message::Reply(
        Reply::IconFor(IconTarget::Rule(0)),
        Ok(R::Asset { id: id.clone() }),
    ));
    assert_eq!(a.form.rules[0].icon.as_ref(), Some(&id));
    let _ = a.update(Message::Reply(
        Reply::IconFor(IconTarget::Image),
        Ok(R::Asset { id: id.clone() }),
    ));
    assert_eq!(
        (a.form.image.as_ref(), a.form.fit),
        (Some(&id), Fit::Contain)
    );
}

#[test]
fn a_library_icon_gets_a_colour_that_shows_and_it_saves() {
    let id = AssetId::new(format!("{}.svg", "d".repeat(64))).unwrap();
    let pick = |a: &mut App, t: IconTarget| {
        let _ = a.update(Message::Reply(
            Reply::IconFor(t),
            Ok(R::Asset { id: id.clone() }),
        ));
    };
    // A black key: white.
    let mut a = app();
    a.form.kind = KindChoice::Visual;
    pick(&mut a, IconTarget::Image);
    assert_eq!(a.form.tint, "#ffffff");
    let t = a.form.to_tile(7).unwrap().unwrap();
    assert!(matches!(t.content, Content::Visual { tint: Some(c), .. } if c == Color::WHITE));
    assert_eq!(crate::form::TileForm::from_tile(Some(&t)).tint, "#ffffff");
    // A light key: black. A colour already chosen stays.
    let mut a = app();
    a.form.kind = KindChoice::Visual;
    a.form.bg = "#f0f0f0".into();
    pick(&mut a, IconTarget::Image);
    assert_eq!(a.form.tint, "#000000");
    a.form.tint = "#ff8800".into();
    pick(&mut a, IconTarget::Image);
    assert_eq!(a.form.tint, "#ff8800");
    // A live tile's resting icon too.
    let mut a = app();
    a.form.kind = KindChoice::Live;
    a.form.live_id = "nas.disk".into();
    pick(&mut a, IconTarget::Resting);
    let t = a.form.to_tile(2).unwrap().unwrap();
    assert!(matches!(t.content, Content::Live { tint: Some(c), .. } if c == Color::WHITE));
    // A bad colour is refused, not dropped.
    a.form.tint = "nope".into();
    assert!(a.form.to_tile(2).is_err());
}

#[test]
fn an_unapplied_live_icon_shows_in_the_draft_preview_at_once() {
    let mut a = app();
    let mut p = Profile::new(sd_proto::ProfileName::default());
    p.set_tile(sd_proto::Tile {
        key: 3,
        content: Content::Live {
            id: TileId::new("nas.disk").unwrap(),
            icon: None,
            bg: None,
            stale_after_secs: None,
            rules: vec![],
            look: None,
            tint: None,
        },
        label: None,
        action: None,
        press_feedback: None,
        cooldown_ms: None,
        long_press: None,
        toggle: None,
    });
    a.profile = Some(p);
    a.selected = Some(3);
    a.load_form();
    assert!(a.unsaved_changes().is_none());
    let before = a.render_form(&a.form, None).unwrap();
    // Pick a red square as the resting icon; nothing applied yet.
    let id = AssetId::new(format!("{}.png", "e".repeat(64))).unwrap();
    let red = image::RgbaImage::from_pixel(8, 8, image::Rgba([220, 0, 0, 255]));
    a.picker_assets
        .insert(id.clone(), sd_render::Decoded::Still(red));
    let _ = a.update(Message::Reply(
        Reply::LiveIcon,
        Ok(R::Asset { id: id.clone() }),
    ));
    assert_eq!(a.unsaved_changes(), Some(3));
    let after = a.render_form(&a.form, None).unwrap();
    assert_ne!(before, after, "the draft shows the new icon");
    assert_eq!(after.get_pixel(36, 36).0, [220, 0, 0]);
    assert!(a.draft_handle().is_some());
    // Discard goes back to what's saved.
    let _ = a.update(Message::Discard);
    assert!(a.unsaved_changes().is_none());
}

#[test]
fn put_on_key_needs_an_empty_key_then_makes_a_live_tile() {
    let mut a = app();
    let mut p = Profile::new(sd_proto::ProfileName::default());
    p.set_tile(sd_proto::Tile {
        key: 2,
        content: Content::default_visual(),
        label: None,
        action: None,
        press_feedback: None,
        cooldown_ms: None,
        long_press: None,
        toggle: None,
    });
    a.profile = Some(p);
    let id = TileId::new("herdr.agent").unwrap();
    let _ = a.update(Message::PlaceLive(id.clone()));
    assert_eq!(a.tab, Tab::Keys);
    let _ = a.update(Message::SelectKey(2));
    assert!(a.error.is_some(), "key 2 is taken");
    assert_eq!(a.placing.as_ref(), Some(&id), "still placing");
    let _ = a.update(Message::SelectKey(5));
    assert!(a.placing.is_none());
    assert_eq!(a.selected, Some(5));
    assert_eq!(a.form.kind, KindChoice::Live);
    assert_eq!(a.form.live_id, "herdr.agent");
}

#[test]
fn dropping_on_a_key_targets_that_key_not_the_selected_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = app();
    a.selected = Some(0);
    let _ = a.update(Message::DropOn(image_file(dir.path()), Some(5)));
    assert_eq!(a.selected, Some(5));
    assert!(a.pending_drop.is_none());
    assert!(a.notice.as_deref().unwrap_or("").starts_with("uploading"));
}

#[test]
fn dropping_off_any_key_asks_which_key() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = app();
    a.selected = Some(0);
    a.tab = Tab::Tokens;
    let _ = a.update(Message::DropOn(image_file(dir.path()), None));
    assert_eq!(a.tab, Tab::Keys);
    assert!(a.pending_drop.is_some());
    assert_eq!(a.selected, Some(0), "nothing uploaded yet");
    assert!(a.notice.is_none());

    let _ = a.update(Message::SelectKey(3));
    assert_eq!(a.selected, Some(3));
    assert!(a.pending_drop.is_none());
    assert!(a.notice.as_deref().unwrap_or("").starts_with("uploading"));
}

#[test]
fn a_pending_drop_can_be_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = app();
    let _ = a.update(Message::DropOn(image_file(dir.path()), None));
    let _ = a.update(Message::CancelDrop);
    let _ = a.update(Message::SelectKey(2));
    assert!(
        a.notice.is_none(),
        "clicking a key after cancel just selects it"
    );
}

#[test]
fn only_the_first_file_of_a_drop_is_used() {
    let mut a = app();
    let _ = a.update(Message::DragHover);
    assert_eq!(a.drag, Some(None));
    let _ = a.update(Message::DragTarget(Some(4)));
    assert_eq!(a.drag, Some(Some(4)));
    let _ = a.update(Message::FileDropped("a.png".into()));
    assert!(a.drag.is_none() && a.drop_taken);
    // A new drag starts fresh.
    let _ = a.update(Message::DragHover);
    assert!(!a.drop_taken);
}

#[test]
fn app_rules_are_edited_in_the_settings_and_start_from_the_last_app() {
    let mut a = app();
    let _ = a.update(Message::Reply(
        Reply::Settings,
        Ok(R::Settings {
            settings: DaemonSettings::default(),
        }),
    ));
    let _ = a.update(Message::Reply(
        Reply::Focus,
        Ok(R::Focus {
            supported: true,
            current: Some("firefox".into()),
            recent: vec!["firefox".into(), "obs64".into()],
        }),
    ));
    let _ = a.update(Message::FocusAdd);
    let _ = a.update(Message::FocusAdd);
    let rules = |a: &App| a.settings.as_ref().unwrap().focus.rules.clone();
    assert_eq!(rules(&a)[0].app, "firefox");
    let _ = a.update(Message::FocusApp(1, "obs64".into()));
    let _ = a.update(Message::FocusDeck(1, DeckPick(Some("Left".into()))));
    let _ = a.update(Message::FocusRemove(0));
    let r = rules(&a);
    assert_eq!(r.len(), 1);
    assert_eq!(
        (r[0].app.as_str(), r[0].deck.as_deref()),
        ("obs64", Some("Left"))
    );
    let _ = a.update(Message::FocusFallback(FallbackPick(Some(
        ProfileName::default(),
    ))));
    assert_eq!(
        a.settings.as_ref().unwrap().focus.fallback,
        Some(ProfileName::default())
    );
    // Out of range: ignored.
    let _ = a.update(Message::FocusRemove(7));
    assert_eq!(rules(&a).len(), 1);
}

#[test]
fn slicing_shapes_the_crop_and_asks_before_replacing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wide.png");
    image::RgbaImage::from_pixel(600, 200, image::Rgba([200, 40, 40, 255]))
        .save(&path)
        .unwrap();
    let mut a = app();
    let mut p = Profile::new(sd_proto::ProfileName::default());
    let mut used = sd_proto::Tile::visual(1);
    used.action = Some(sd_proto::Action::Back);
    p.set_tile(used);
    a.profile = Some(p);
    // Keys 0..=2 on a 5-wide deck: a 3×1 block.
    for e in [SliceEdit::Down(0), SliceEdit::Hover(2), SliceEdit::Up] {
        let _ = a.update(Message::Slice(e));
    }
    let _ = a.update(Message::Slice(SliceEdit::Picked(Some(path))));
    let gap = sd_render::KEY_GAP;
    let shape = |a: &App| a.slicer_crop_px(600, 200);
    let want = sd_render::slice_aspect(3, 1, gap);
    assert!((shape(&a) - want).abs() < 1e-3, "{} vs {want}", shape(&a));
    // Stitched instead: exactly 3:1.
    let _ = a.update(Message::Slice(SliceEdit::Behind(false)));
    assert!((shape(&a) - 3.0).abs() < 1e-3);
    assert_eq!(a.slicer_previews(), 3);

    // Stored: Apply asks first, because key 1 has something on it.
    let id = AssetId::new(format!("{}.png", "c".repeat(64))).unwrap();
    let upload = a.slicer_upload();
    let _ = a.update(Message::Reply(
        Reply::SliceAsset(upload),
        Ok(R::Asset { id: id.clone() }),
    ));
    let _ = a.update(Message::Slice(SliceEdit::Apply));
    assert!(a.slicer_confirm().is_some_and(|k| k == [1]));
    let _ = a.update(Message::Slice(SliceEdit::Replace));
    let p = a.profile.as_ref().unwrap();
    for k in 0..3 {
        assert!(
            matches!(&p.tile(k).unwrap().content, Content::Visual { image: Some(i), crop: Some(_), .. } if *i == id),
            "key {k}"
        );
    }
    assert_eq!(p.tile(1).unwrap().action, Some(sd_proto::Action::Back));
    assert!(p.tile(3).is_none());
}
