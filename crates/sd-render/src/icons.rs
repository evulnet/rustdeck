//! The built-in icon set: simple, original SVGs on a transparent
//! background, so a tint fills their shape. Imported like any other image
//! (it becomes a normal asset), e.g. from the GUI's icon library or
//! `streamdeck-cli asset add --icon check`.

/// `(name, svg)`, sorted by name.
pub const ICONS: &[(&str, &str)] = &[
    ("back", include_str!("../icons/back.svg")),
    ("battery", include_str!("../icons/battery.svg")),
    ("bell", include_str!("../icons/bell.svg")),
    ("bolt", include_str!("../icons/bolt.svg")),
    ("check", include_str!("../icons/check.svg")),
    ("clock", include_str!("../icons/clock.svg")),
    ("cloud", include_str!("../icons/cloud.svg")),
    ("cross", include_str!("../icons/cross.svg")),
    ("disk", include_str!("../icons/disk.svg")),
    ("download", include_str!("../icons/download.svg")),
    ("error", include_str!("../icons/error.svg")),
    ("folder", include_str!("../icons/folder.svg")),
    ("forward", include_str!("../icons/forward.svg")),
    ("gear", include_str!("../icons/gear.svg")),
    ("heart", include_str!("../icons/heart.svg")),
    ("home", include_str!("../icons/home.svg")),
    ("info", include_str!("../icons/info.svg")),
    ("link", include_str!("../icons/link.svg")),
    ("lock", include_str!("../icons/lock.svg")),
    ("mic", include_str!("../icons/mic.svg")),
    ("mic-off", include_str!("../icons/mic-off.svg")),
    ("minus", include_str!("../icons/minus.svg")),
    ("moon", include_str!("../icons/moon.svg")),
    ("mute", include_str!("../icons/mute.svg")),
    ("pause", include_str!("../icons/pause.svg")),
    ("play", include_str!("../icons/play.svg")),
    ("plus", include_str!("../icons/plus.svg")),
    ("power", include_str!("../icons/power.svg")),
    ("question", include_str!("../icons/question.svg")),
    ("record", include_str!("../icons/record.svg")),
    ("robot", include_str!("../icons/robot.svg")),
    ("server", include_str!("../icons/server.svg")),
    ("speaker", include_str!("../icons/speaker.svg")),
    ("star", include_str!("../icons/star.svg")),
    ("stop", include_str!("../icons/stop.svg")),
    ("sun", include_str!("../icons/sun.svg")),
    ("terminal", include_str!("../icons/terminal.svg")),
    ("thermometer", include_str!("../icons/thermometer.svg")),
    ("unlock", include_str!("../icons/unlock.svg")),
    ("upload", include_str!("../icons/upload.svg")),
    ("warning", include_str!("../icons/warning.svg")),
    ("wifi", include_str!("../icons/wifi.svg")),
];

pub fn get(name: &str) -> Option<&'static str> {
    ICONS.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_renders_with_a_transparent_background_and_some_shape() {
        assert!(ICONS.windows(2).all(|w| w[0].0 < w[1].0), "sorted, unique");
        for (name, svg) in ICONS {
            let img = crate::svg::rasterize(svg.as_bytes(), 48).unwrap();
            let opaque = img.pixels().filter(|p| p.0[3] > 128).count();
            let total = (img.width() * img.height()) as usize;
            assert!(
                img.get_pixel(0, 0).0[3] == 0,
                "{name}: corner is transparent"
            );
            assert!(opaque > total / 30, "{name}: draws something ({opaque} px)");
            assert_eq!(
                crate::svg::tint_effect(&img),
                crate::svg::TintEffect::Shape,
                "{name} tints as a shape"
            );
            // Cut-outs are holes, not white paint, so a tint keeps them.
            assert!(
                img.pixels().all(|p| p.0[3] < 20 || p.0[0] < 40),
                "{name}: no white paint"
            );
        }
        assert!(get("check").is_some() && get("nope").is_none());
    }
}
