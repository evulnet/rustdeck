//! Golden-image tests: render fixed inputs and compare with committed PNGs in
//! `tests/golden/`. Regenerate after an intended change with
//! `UPDATE_GOLDENS=1 cargo test -p sd-render --test golden`, then look at the
//! PNGs before committing them.

use std::path::PathBuf;

use image::{RgbImage, Rgba, RgbaImage};
use sd_hw::Kind;
use sd_proto::{Color, Content, Crop, Fit, Label, LabelPosition, Line, TileState};
use sd_render::{decode, encode_for_device, render_live, render_visual, Decoded};

const PX: u32 = 72;
/// Per-channel tolerance (float resampling may differ in the last bit across CPUs).
const TOLERANCE: u8 = 2;

fn golden(name: &str, img: &RgbImage) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(format!("{name}.png"));
    if std::env::var_os("UPDATE_GOLDENS").is_some() {
        img.save(&path).unwrap();
        return;
    }
    let want = image::open(&path)
        .unwrap_or_else(|e| {
            panic!(
                "{}: {e} (run with UPDATE_GOLDENS=1 to create)",
                path.display()
            )
        })
        .into_rgb8();
    assert_eq!(want.dimensions(), img.dimensions(), "{name}: size");
    let bad = want
        .pixels()
        .zip(img.pixels())
        .filter(|(a, b)| {
            a.0.iter()
                .zip(b.0.iter())
                .any(|(x, y)| x.abs_diff(*y) > TOLERANCE)
        })
        .count();
    assert_eq!(
        bad,
        0,
        "{name}: {bad} pixels differ from {}",
        path.display()
    );
}

/// 4-color quadrants with a diagonal gradient, so crops/fits are visible.
fn source(w: u32, h: u32) -> Decoded {
    Decoded::Still(RgbaImage::from_fn(w, h, |x, y| {
        let g = ((x + y) * 255 / (w + h)) as u8;
        match (x * 2 / w, y * 2 / h) {
            (0, 0) => Rgba([220, 40, g, 255]),
            (1, 0) => Rgba([40, 200, g, 255]),
            (0, _) => Rgba([g, 60, 220, 255]),
            _ => Rgba([230, 210, g, 255]),
        }
    }))
}

fn visual(fit: Fit, crop: Option<Crop>) -> Content {
    Content::Visual {
        image: None,
        fit,
        bg: Color([20, 20, 40]),
        crop,
        tint: None,
    }
}

#[test]
fn visual_cover() {
    let t = render_visual(PX, &visual(Fit::Cover, None), None, Some(&source(240, 120)));
    golden("visual_cover", t.first());
}

#[test]
fn visual_contain_with_label() {
    let l = Label {
        text: "Lights".into(),
        size: 14.0,
        color: Color::WHITE,
        position: LabelPosition::Bottom,
    };
    let t = render_visual(
        PX,
        &visual(Fit::Contain, None),
        Some(&l),
        Some(&source(240, 120)),
    );
    golden("visual_contain_label", t.first());
}

#[test]
fn visual_crop_stretch() {
    let c = Crop {
        x: 0.5,
        y: 0.0,
        w: 0.5,
        h: 0.5,
    };
    let t = render_visual(
        PX,
        &visual(Fit::Stretch, Some(c)),
        None,
        Some(&source(240, 120)),
    );
    golden("visual_crop_stretch", t.first());
}

#[test]
fn visual_bg_only_two_line_label() {
    let l = Label {
        text: "Backup\nstatus".into(),
        size: 16.0,
        color: Color([255, 220, 0]),
        position: LabelPosition::Middle,
    };
    let t = render_visual(PX, &visual(Fit::Cover, None), Some(&l), None);
    golden("visual_bg_label", t.first());
}

#[test]
fn live_full() {
    let s = TileState {
        fields: Default::default(),
        title: Some("NAS".into()),
        lines: vec![
            Line {
                text: "1.2 TB free".into(),
                color: None,
            },
            Line {
                text: "RAID ok".into(),
                color: Some(Color([0, 255, 120])),
            },
        ],
        progress: Some(0.62),
        bg: Some(Color([16, 24, 48])),
        fg: Some(Color::WHITE),
        image: None,
        value: None,
    };
    golden("live_full", render_live(PX, &s, None, None).first());
}

/// A rule's colours, text and tinted SVG icon on a live tile.
#[test]
fn live_rule_with_tinted_svg_icon() {
    let icon_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">
        <path d="M12 2 L22 21 L2 21 Z" fill="#000"/></svg>"##;
    let icon = sd_render::decode(icon_svg).unwrap();
    let state = TileState {
        title: Some("NAS".into()),
        value: Some(sd_proto::StateValue::Number(4.0)),
        ..TileState::default()
    };
    let rules = vec![
        sd_proto::Rule {
            max: Some(10.0),
            bg: Some(Color([40, 0, 0])),
            text: Some("FULL".into()),
            icon: None, // the icon is passed in, as the daemon resolves it
            tint: Some(Color([255, 60, 40])),
            ..sd_proto::Rule::default()
        },
        sd_proto::Rule::default(),
    ];
    let rule = sd_proto::rules::first_match(&rules, state.rule_value().as_ref());
    assert_eq!(rule, Some(&rules[0]));
    let t = sd_render::render_live_tile(
        PX,
        "nas.disk",
        sd_render::LiveLook::default(),
        Some(&state),
        None,
        rule,
        Some(&icon),
    );
    golden("live_rule_svg_tint", t.first());
}

/// A photo icon (opaque) as a live tile's resting look, washed by a rule's
/// tint; and a tile with nothing pushed and no look shows its id in grey.
#[test]
fn live_resting_icon_wash_and_waiting() {
    let photo = sd_render::Decoded::Still(image::RgbaImage::from_fn(60, 60, |x, y| {
        let v = ((x + y) * 2) as u8;
        image::Rgba([v, 255 - v, 120, 255])
    }));
    let look = sd_render::LiveLook {
        icon: Some(&photo),
        bg: Some(Color([30, 30, 60])),
        label: None,
        stale: false,
        tint: None,
    };
    let rule = sd_proto::Rule {
        tint: Some(Color([255, 0, 0])),
        ..sd_proto::Rule::default()
    };
    let resting = sd_render::render_live_tile(PX, "x", look, None, None, None, None);
    let washed = sd_render::render_live_tile(PX, "x", look, None, None, Some(&rule), None);
    let (r, w) = (resting.first(), washed.first());
    let c = (PX / 2, PX / 2);
    assert!(
        w.get_pixel(c.0, c.1).0[0] > r.get_pixel(c.0, c.1).0[0],
        "redder"
    );
    assert_ne!(
        r.get_pixel(c.0, c.1).0,
        [0, 0, 0],
        "the icon shows before any push"
    );
    golden("live_resting_wash", w);
    let st = TileState::default();
    let old = sd_render::render_live_tile(
        PX,
        "x",
        sd_render::LiveLook {
            stale: true,
            ..look
        },
        Some(&st),
        None,
        Some(&rule),
        None,
    );
    let o = old.first().get_pixel(c.0, c.1).0;
    let n = w.get_pixel(c.0, c.1).0;
    assert!(
        o.iter().map(|&v| u32::from(v)).sum::<u32>()
            < n.iter().map(|&v| u32::from(v)).sum::<u32>() / 2 + 40,
        "stale is darker"
    );
    assert!(o[0].abs_diff(o[1]) < n[0].abs_diff(n[1]), "and greyer");
    let waiting =
        sd_render::render_live_tile(PX, "test", Default::default(), None, None, None, None);
    let lit = waiting
        .first()
        .pixels()
        .filter(|p| p.0 != [0, 0, 0])
        .count();
    assert!(lit > 20, "the id is drawn");
    golden("live_waiting", waiting.first());
}

#[test]
fn device_encoding_round_trips() {
    let t = render_visual(PX, &visual(Fit::Cover, None), None, Some(&source(240, 120)));
    let img = t.first();
    let jpeg = encode_for_device(Kind::Mk2, img);
    assert_eq!(&jpeg[..3], &[0xFF, 0xD8, 0xFF], "JPEG");
    let back = match decode(&jpeg).unwrap() {
        Decoded::Still(i) => image::DynamicImage::ImageRgba8(i).into_rgb8(),
        Decoded::Animated(_) => panic!("still expected"),
    };
    // The MK.2 wants the image rotated 180°: undo it and compare.
    let back = image::imageops::rotate180(&back);
    let err: u64 = img
        .as_raw()
        .iter()
        .zip(back.as_raw())
        .map(|(a, b)| a.abs_diff(*b) as u64)
        .sum();
    let mean = err as f64 / img.as_raw().len() as f64;
    assert!(mean < 4.0, "mean abs error {mean}");
}

#[test]
fn press_feedback_variants() {
    use sd_proto::PressFeedback;
    let t = render_visual(PX, &visual(Fit::Cover, None), None, Some(&source(240, 120)));
    for (fb, name) in [
        (PressFeedback::Dim, "press_dim"),
        (PressFeedback::Brighten, "press_brighten"),
        (PressFeedback::ZoomOut, "press_zoom_out"),
        (PressFeedback::ZoomIn, "press_zoom_in"),
    ] {
        golden(name, &sd_render::press_frame(t.first(), fb).unwrap());
    }
}

/// The built-in looks with typical values, side by side in one image:
/// meter (memory at 61 %), meter with a "red at 95 %" rule, disk, clock,
/// big-number.
#[test]
fn builtin_looks() {
    use sd_proto::look::builtin_looks;
    use sd_proto::{Rule, StateValue};
    use sd_render::{render_look, LiveLook, LookInput};
    use std::collections::{BTreeMap, HashMap};
    let lib = builtin_looks();
    let st = |title: &str, fields: &[(&str, StateValue)]| TileState {
        title: Some(title.into()),
        value: Some(StateValue::Number(42.0)),
        fields: fields
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
        ..Default::default()
    };
    let n = StateValue::Number;
    let t = |s: &str| StateValue::Text(s.into());
    let mem = |p: f64| st("RAM", &[("percent", n(p)), ("detail", t("9.8 of 16.0 GB"))]);
    let red = Rule {
        field: Some("percent".into()),
        min: Some(95.0),
        colors: BTreeMap::from([("accent".to_string(), Color([0xe0, 0x30, 0x30]))]),
        ..Default::default()
    };
    let cases: Vec<(&str, TileState, Option<&Rule>)> = vec![
        ("meter", mem(61.0), None),
        ("meter", mem(97.0), Some(&red)),
        (
            "disk",
            st("SSD", &[("free", t("120 GB")), ("used_percent", n(70.0))]),
            None,
        ),
        (
            "clock",
            st("", &[("time", t("09:07")), ("date", t("Sat 5 Dec"))]),
            None,
        ),
        ("big-number", st("Users", &[]), None),
        ("graph", st("CPU", &[("percent", n(48.0))]), None),
    ];
    // A fixed CPU-like history for the graph.
    let series: Vec<f64> = (0..30)
        .map(|i| 30.0 + 25.0 * ((i as f64) * 0.7).sin() + i as f64 * 0.5)
        .collect();
    let history = sd_proto::state::History::from([("percent".to_string(), series)]);
    let icons = HashMap::new();
    let mut sheet = RgbImage::new(PX * cases.len() as u32, PX);
    for (i, (name, state, rule)) in cases.iter().enumerate() {
        let r = render_look(
            PX,
            &LookInput {
                look: &lib[*name],
                state: Some(state),
                state_image: None,
                rule: *rule,
                rule_icon: None,
                icons: &icons,
                tile: LiveLook::default(),
                history: Some(&history),
            },
        );
        image::imageops::replace(&mut sheet, r.first(), i64::from(PX) * i as i64, 0);
    }
    golden("builtin_looks", &sheet);
}
