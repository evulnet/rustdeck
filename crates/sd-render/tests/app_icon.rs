//! The Windows exes' icon, `packaging/windows/rustdeck.ico`, is generated
//! from `packaging/windows/rustdeck.svg` (the tray icon's deck, drawn as a
//! vector). This fails while the committed file is stale; regenerate with
//! `UPDATE_ICON=1 cargo test -p sd-render --test app_icon`.

use image::codecs::ico::{IcoEncoder, IcoFrame};
use image::ExtendedColorType;

const SIZES: [u32; 6] = [16, 24, 32, 48, 64, 256];

#[test]
fn the_windows_icon_is_generated_from_the_svg() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/windows");
    let svg = std::fs::read(dir.join("rustdeck.svg")).unwrap();
    let frames: Vec<IcoFrame> = SIZES
        .iter()
        .map(|&s| {
            let img = sd_render::svg::rasterize(&svg, s).unwrap();
            assert_eq!(img.dimensions(), (s, s));
            IcoFrame::as_png(img.as_raw(), s, s, ExtendedColorType::Rgba8).unwrap()
        })
        .collect();
    let mut ico = Vec::new();
    IcoEncoder::new(&mut ico).encode_images(&frames).unwrap();
    let path = dir.join("rustdeck.ico");
    if std::env::var_os("UPDATE_ICON").is_some() {
        std::fs::write(&path, &ico).unwrap();
    }
    let committed = std::fs::read(&path).unwrap_or_default();
    assert!(
        committed == ico,
        "{} is stale: UPDATE_ICON=1 cargo test -p sd-render --test app_icon",
        path.display()
    );
}
