//! The Slice tab: one picture across a block of keys. Pick the keys, pick a
//! picture, crop it to the block's shape; Apply gives each key its slice, as
//! an ordinary image key with a crop.

use super::*;
// Explicit: macros don't resolve through the glob.
use iced::widget::{column, row};

use crate::slice::{self, Block};

/// Keys on the tab's grid.
const PICK_PX: f32 = 56.0;
/// Keys in the preview.
const SLICE_PREVIEW_PX: f32 = 72.0;
/// The slider's range for the gap, in key widths.
const GAP_MAX: f32 = 0.8;

pub(super) struct Slicer {
    /// The block's corners: where the drag started and where it is now.
    anchor: Option<u8>,
    corner: Option<u8>,
    dragging: bool,
    image: Option<SliceImage>,
    crop: Crop,
    /// The picture continues behind the gaps (else: stitched edge to edge).
    behind: bool,
    /// The gap between keys, in key widths.
    gap: f32,
    /// Apply found these keys in use: waiting for "Replace".
    confirm: Option<Vec<u8>>,
    /// Bumped per picked picture, so a late upload reply can't land on the
    /// next one.
    upload: u64,
    previews: Vec<img::Handle>,
}

impl Default for Slicer {
    fn default() -> Self {
        Slicer {
            anchor: None,
            corner: None,
            dragging: false,
            image: None,
            crop: Crop::FULL,
            behind: true,
            gap: sd_render::KEY_GAP,
            confirm: None,
            upload: 0,
            previews: Vec::new(),
        }
    }
}

struct SliceImage {
    name: String,
    /// Set once the daemon has stored it.
    asset: Option<AssetId>,
    handle: img::Handle,
    w: u32,
    h: u32,
    /// Shrunk, for the previews.
    src: image::RgbaImage,
}

#[derive(Debug, Clone)]
pub enum SliceEdit {
    /// The mouse went down on / moved over a key of the tab's grid.
    Down(u8),
    Hover(u8),
    /// It came up (or left the grid).
    Up,
    Pick,
    Picked(Option<PathBuf>),
    Crop(Crop),
    Reset,
    Behind(bool),
    Gap(f32),
    Apply,
    /// Apply over keys that had something on them.
    Replace,
    CancelReplace,
    /// Start again: no keys, no picture.
    Clear,
}

impl App {
    fn deck_cols(&self) -> u8 {
        self.status.as_ref().map(|s| s.cols).unwrap_or(5)
    }

    /// The selected block, if it's on this deck.
    fn slice_block(&self) -> Option<Block> {
        let (a, b) = (self.slicer.anchor?, self.slicer.corner?);
        let n = self.key_count();
        (a < n && b < n).then(|| Block::spanning(a, b, self.deck_cols()))
    }

    fn slice_gap(&self) -> f32 {
        if self.slicer.behind {
            self.slicer.gap
        } else {
            0.0
        }
    }

    fn slice_aspect(&self) -> f32 {
        let b = self.slice_block().unwrap_or(Block {
            row: 0,
            col: 0,
            rows: 1,
            cols: 1,
        });
        sd_render::slice_aspect(b.cols, b.rows, self.slice_gap())
    }

    /// Bring the crop to the block's shape (around its centre) and redraw
    /// the preview.
    fn slice_reshape(&mut self) {
        let aspect = self.slice_aspect();
        if let Some(i) = &self.slicer.image {
            self.slicer.crop =
                FrameCrop::from_crop(self.slicer.crop, i.w, i.h, aspect).to_crop(i.w, i.h);
        }
        self.slice_refresh();
    }

    fn slice_crops(&self) -> Option<(Block, Vec<Crop>)> {
        let b = self.slice_block()?;
        self.slicer.image.as_ref()?;
        let crops = sd_render::slice_crop(self.slicer.crop, b.cols, b.rows, self.slice_gap());
        Some((b, crops))
    }

    fn slice_refresh(&mut self) {
        let previews = match (self.slice_crops(), &self.slicer.image) {
            (Some((_, crops)), Some(i)) => crops
                .iter()
                .map(|c| {
                    let out = sd_render::fit_image(&i.src, 72, Fit::Cover, Color::BLACK, Some(*c));
                    let rgba = image::DynamicImage::ImageRgb8(out).into_rgba8();
                    img::Handle::from_rgba(72, 72, rgba.into_raw())
                })
                .collect(),
            _ => Vec::new(),
        };
        self.slicer.previews = previews;
    }

    pub(super) fn edit_slice(&mut self, e: SliceEdit) -> Task<Message> {
        match e {
            SliceEdit::Down(k) => {
                self.slicer.anchor = Some(k);
                self.slicer.corner = Some(k);
                self.slicer.dragging = true;
                self.slicer.confirm = None;
                self.slice_reshape();
            }
            SliceEdit::Hover(k) => {
                if self.slicer.dragging && self.slicer.corner != Some(k) {
                    self.slicer.corner = Some(k);
                    self.slice_reshape();
                }
            }
            SliceEdit::Up => self.slicer.dragging = false,
            SliceEdit::Pick => {
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .add_filter("Images", &["png", "jpg", "jpeg", "gif", "svg"])
                            .pick_file()
                            .await
                            .map(|f| f.path().to_path_buf())
                    },
                    |p| Message::Slice(SliceEdit::Picked(p)),
                );
            }
            SliceEdit::Picked(None) => {}
            SliceEdit::Picked(Some(path)) => return self.slice_load(path),
            SliceEdit::Crop(c) => {
                self.slicer.crop = c;
                self.slice_refresh();
            }
            SliceEdit::Reset => {
                if let Some(i) = &self.slicer.image {
                    self.slicer.crop =
                        FrameCrop::full(i.w, i.h, self.slice_aspect()).to_crop(i.w, i.h);
                }
                self.slice_refresh();
            }
            SliceEdit::Behind(b) => {
                self.slicer.behind = b;
                self.slice_reshape();
            }
            SliceEdit::Gap(g) => {
                self.slicer.gap = g.clamp(0.0, GAP_MAX);
                self.slice_reshape();
            }
            SliceEdit::Apply => {
                let Some(b) = self.slice_block() else {
                    self.error = Some("drag across the keys the picture goes on".into());
                    return Task::none();
                };
                let Some(p) = &self.profile else {
                    return Task::none();
                };
                let used = slice::occupied(p, &b.keys(self.deck_cols()));
                if !used.is_empty() {
                    self.slicer.confirm = Some(used);
                    return Task::none();
                }
                return self.slice_save();
            }
            SliceEdit::Replace => return self.slice_save(),
            SliceEdit::CancelReplace => self.slicer.confirm = None,
            SliceEdit::Clear => self.slicer = Slicer::default(),
        }
        Task::none()
    }

    fn slice_load(&mut self, path: PathBuf) -> Task<Message> {
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                self.error = Some(format!("{}: {e}", path.display()));
                return Task::none();
            }
        };
        let decoded = match sd_render::decode(&bytes) {
            Ok(d) => d,
            Err(e) => {
                self.error = Some(format!("can't read image: {e}"));
                return Task::none();
            }
        };
        if decoded.frame_count() > 1 {
            self.error = Some(
                "an animated GIF can't be sliced: its keys would drift apart. Pick a still image."
                    .into(),
            );
            return Task::none();
        }
        let first = decoded.first().clone();
        let (w, h) = first.dimensions();
        self.slicer.image = Some(SliceImage {
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            asset: None,
            src: shrink_to(&first, 512),
            handle: img::Handle::from_rgba(w, h, first.into_raw()),
            w,
            h,
        });
        self.slicer.crop = FrameCrop::full(w, h, self.slice_aspect()).to_crop(w, h);
        self.slicer.confirm = None;
        self.slice_refresh();
        self.slicer.upload += 1;
        self.notice = Some(format!("uploading {}…", path.display()));
        ask(
            Q::PutAsset {
                data_b64: B64.encode(&bytes),
            },
            Reply::SliceAsset(self.slicer.upload),
        )
    }

    /// The daemon stored picture number `upload`.
    pub(super) fn slice_uploaded(&mut self, upload: u64, id: AssetId) {
        if upload == self.slicer.upload {
            if let Some(i) = &mut self.slicer.image {
                i.asset = Some(id);
            }
            self.notice = None;
        }
    }

    /// Whether Apply would save straight away (no keys to ask about).
    pub(super) fn slice_saves_now(&self) -> bool {
        match (self.slice_block(), &self.profile) {
            (Some(b), Some(p)) => slice::occupied(p, &b.keys(self.deck_cols())).is_empty(),
            _ => false,
        }
    }

    fn slice_save(&mut self) -> Task<Message> {
        self.slicer.confirm = None;
        // The deck may have changed since the crop was shaped.
        self.slice_reshape();
        let (Some((b, crops)), Some(p)) = (self.slice_crops(), &self.profile) else {
            return Task::none();
        };
        let Some(asset) = self.slicer.image.as_ref().and_then(|i| i.asset.clone()) else {
            self.error = Some("the picture is still uploading".into());
            return Task::none();
        };
        let keys = b.keys(self.deck_cols());
        let p = slice::apply(p, &keys, &asset, &crops);
        self.profile = Some(p.clone());
        ask(
            Q::PutProfile { profile: p },
            Reply::Saved("sliced: each key is now an ordinary image key"),
        )
    }

    pub(super) fn view_slice(&self) -> Element<'_, Message> {
        let s = &self.slicer;
        let (rows, cols) = self
            .status
            .as_ref()
            .map(|s| (s.rows, s.cols))
            .unwrap_or((3, 5));
        let block = self.slice_block();
        let edit = Message::Slice;

        // The keys to slice across: drag a rectangle.
        let mut grid = column![].spacing(6);
        for r in 0..rows {
            let mut line = row![].spacing(6);
            for c in 0..cols {
                let k = r * cols + c;
                let face: Element<_> = match self.preview_handle(k) {
                    Some(h) => img(h)
                        .width(PICK_PX)
                        .height(PICK_PX)
                        .filter_method(img::FilterMethod::Nearest)
                        .into(),
                    None => container(text(k.to_string()).size(12))
                        .width(PICK_PX)
                        .height(PICK_PX)
                        .center(PICK_PX)
                        .into(),
                };
                let inside = block.is_some_and(|b| b.contains(k, cols));
                let cell = mouse_area(container(face).padding(3).style(move |t: &Theme| {
                    let p = t.extended_palette();
                    container::Style::default()
                        .background(if inside {
                            p.primary.base.color
                        } else {
                            p.secondary.base.color
                        })
                        .border(iced::border::rounded(2))
                }))
                .on_press(edit(SliceEdit::Down(k)))
                .on_enter(edit(SliceEdit::Hover(k)))
                .on_release(edit(SliceEdit::Up))
                .interaction(iced::mouse::Interaction::Pointer);
                line = line.push(cell);
            }
            grid = grid.push(line);
        }
        let grid = mouse_area(grid)
            .on_exit(edit(SliceEdit::Up))
            .on_release(edit(SliceEdit::Up));
        let picked = match block {
            Some(b) => format!(
                "{} keys: {} wide, {} high",
                u16::from(b.cols) * u16::from(b.rows),
                b.cols,
                b.rows
            ),
            None => "Drag across the keys the picture goes on.".into(),
        };
        let left = column![
            text("1. Keys").size(16),
            grid,
            text(picked).size(13),
            text("2. Picture").size(16),
            row![
                button("Choose image…").on_press(edit(SliceEdit::Pick)),
                text(
                    s.image
                        .as_ref()
                        .map(|i| match i.asset {
                            Some(_) => i.name.clone(),
                            None => format!("{} (uploading…)", i.name),
                        })
                        .unwrap_or_else(|| "A still image: PNG, JPEG, SVG or a one-frame GIF.".into())
                )
                .size(13),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            text("3. Gaps").size(16),
            checkbox(s.behind)
                .label("The picture continues behind the gaps")
                .on_toggle(move |b| edit(SliceEdit::Behind(b))),
            text(if s.behind {
                "Like looking through the deck at one picture: lines stay straight, and the strips under the bars between keys are hidden."
            } else {
                "Every pixel lands on a key: nothing is hidden, but lines jump at each gap."
            })
            .size(12)
            .width(360),
            labeled(
                "Gap",
                row![
                    slider(0.0..=GAP_MAX, s.gap, move |g| edit(SliceEdit::Gap(g)))
                        .step(0.01_f32)
                        .width(200),
                    text(format!("{:.2} of a key", s.gap)).size(13),
                    button("Default")
                        .on_press(edit(SliceEdit::Gap(sd_render::KEY_GAP)))
                        .style(button::secondary),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .into(),
            ),
            text("How wide the bars between keys' screens are, in key widths: the preview's spacing, and (with the box above ticked) how much is hidden. The default is measured on an MK.2.").size(12).width(360),
            row![
                button("Apply to the keys")
                    .on_press_maybe(
                        (block.is_some() && s.image.as_ref().is_some_and(|i| i.asset.is_some()))
                            .then(|| edit(SliceEdit::Apply))
                    )
                    .style(button::primary),
                button("Start again")
                    .on_press(edit(SliceEdit::Clear))
                    .style(button::secondary),
            ]
            .spacing(8),
        ]
        .spacing(10)
        .width(Length::Shrink);

        let right: Element<_> = match &s.image {
            None => text("Choose a picture to crop it to the keys' shape.")
                .size(13)
                .into(),
            Some(i) => {
                let cropper = CropBox::new(i.handle.clone(), i.w, i.h, s.crop, move |c| {
                    edit(SliceEdit::Crop(c))
                })
                .aspect(self.slice_aspect())
                .size(420.0);
                let mut col = column![
                    text("Crop").size(16),
                    text("Drag to pan, scroll to zoom. The box keeps the keys' shape.").size(12),
                    cropper,
                    button("Reset crop")
                        .on_press(edit(SliceEdit::Reset))
                        .style(button::secondary),
                ]
                .spacing(8);
                if let (Some(b), false) = (block, s.previews.is_empty()) {
                    let space = s.gap * SLICE_PREVIEW_PX;
                    let mut prev = column![].spacing(space);
                    for r in 0..b.rows {
                        let mut line = row![].spacing(space);
                        for c in 0..b.cols {
                            if let Some(h) = s.previews.get(usize::from(r * b.cols + c)) {
                                line = line.push(
                                    img(h.clone())
                                        .width(SLICE_PREVIEW_PX)
                                        .height(SLICE_PREVIEW_PX),
                                );
                            }
                        }
                        prev = prev.push(line);
                    }
                    col = col.push(text("On the deck").size(16)).push(
                        container(prev).padding(10).style(|_: &Theme| {
                            container::Style::default().background(iced::Color::BLACK)
                        }),
                    );
                }
                col.into()
            }
        };
        let page = column![
            text("Slice a picture across keys").size(18),
            text("Each key gets its part of the picture and is then an ordinary image key: change it on the Keys tab like any other.").size(13),
            row![left, right].spacing(24),
        ]
        .spacing(12);

        match &s.confirm {
            None => page.into(),
            Some(used) => {
                let list = used
                    .iter()
                    .map(u8::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                column![
                    container(
                        column![
                            text(format!(
                                "Key{} {list} already {} something on {}. Its picture and label are replaced; what pressing it does stays.",
                                if used.len() == 1 { "" } else { "s" },
                                if used.len() == 1 { "has" } else { "have" },
                                if used.len() == 1 { "it" } else { "them" },
                            )),
                            row![
                                button("Replace")
                                    .on_press(edit(SliceEdit::Replace))
                                    .style(button::danger),
                                button("Cancel")
                                    .on_press(edit(SliceEdit::CancelReplace))
                                    .style(button::secondary),
                            ]
                            .spacing(8),
                        ]
                        .spacing(10),
                    )
                    .padding(12)
                    .style(container::rounded_box),
                    page,
                ]
                .spacing(12)
                .into()
            }
        }
    }
}

#[cfg(test)]
impl App {
    /// The crop's shape in source pixels (width over height).
    pub(super) fn slicer_crop_px(&self, w: u32, h: u32) -> f32 {
        let c = self.slicer.crop;
        c.w * w as f32 / (c.h * h as f32)
    }
    pub(super) fn slicer_previews(&self) -> usize {
        self.slicer.previews.len()
    }
    pub(super) fn slicer_upload(&self) -> u64 {
        self.slicer.upload
    }
    pub(super) fn slicer_confirm(&self) -> Option<&[u8]> {
        self.slicer.confirm.as_deref()
    }
}
