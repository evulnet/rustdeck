//! streamdeck-ui: state, update and view.
//!
//! Everything round-trips through the daemon's local IPC, so what you see is
//! what the daemon has (PLAN.md §6). The only local image work is the crop
//! dialog's 72×72 preview, which uses `sd-render` (pure functions).

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use base64::Engine;
use iced::widget::{
    button, checkbox, column, container, image as img, mouse_area, pick_list, row, scrollable,
    slider, space, text, text_editor, text_input, toggler,
};
use iced::{Alignment, Element, Length, Subscription, Task, Theme};
use sd_proto::api::TokenInfo;
use sd_proto::ipc::{
    ActionOutcome, DaemonSettings, DaemonStatus, GifLimit, IpcRequest as Q, IpcResponse as R,
};
use sd_proto::{
    AssetId, Color, Content, Crop, Fit, HttpMethod, LabelPosition, Line, PressFeedback, Profile,
    ProfileName, TileId, TileState,
};

use crate::anim::Anim;
use crate::crop::{CropBox, SquareCrop};
use crate::drop;
use crate::form::{ActionChoice, CondChoice, KindChoice, PressChoice, RuleForm, TileForm};
use crate::ipc::call;
use crate::picker::{self, Picker, Target as ColorTarget};

const KEY_PX: f32 = 84.0;
/// The inspector's bigger key preview.
const BIG_PX: f32 = 144.0;
/// Longest side of the trim prompt's loop preview.
const TRIM_PREVIEW_PX: u32 = 144;
const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Keys,
    Live,
    Tokens,
    Settings,
}

impl Tab {
    pub fn parse(s: &str) -> Option<Tab> {
        match s {
            "keys" | "grid" => Some(Tab::Keys),
            "live" => Some(Tab::Live),
            "tokens" => Some(Tab::Tokens),
            "settings" => Some(Tab::Settings),
            _ => None,
        }
    }
}

/// Development hooks (env), used for headless screenshots in CI-like checks.
#[derive(Debug, Clone, Default)]
pub struct DevHooks {
    /// `RUSTDECK_UI_SCREENSHOT=<png>`: save a screenshot after loading, then exit.
    pub screenshot: Option<PathBuf>,
    /// `RUSTDECK_UI_TAB=keys|live|tokens|settings`.
    pub tab: Option<Tab>,
    /// `RUSTDECK_UI_KEY=<n>`: preselect a key.
    pub key: Option<u8>,
    /// `RUSTDECK_UI_IMAGE=<file>`: import this image for the selected key (opens the crop dialog).
    pub image: Option<PathBuf>,
    /// `RUSTDECK_UI_PICKER=bg|label|sim|rule-bg:N|rule-fg:N|rule-tint:N`: open the
    /// colour picker on that field once the profile has loaded.
    pub picker: Option<ColorTarget>,
}

impl DevHooks {
    pub fn from_env() -> DevHooks {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        DevHooks {
            screenshot: var("RUSTDECK_UI_SCREENSHOT").map(PathBuf::from),
            tab: var("RUSTDECK_UI_TAB").and_then(|t| Tab::parse(&t)),
            key: var("RUSTDECK_UI_KEY").and_then(|k| k.parse().ok()),
            image: var("RUSTDECK_UI_IMAGE").map(PathBuf::from),
            picker: var("RUSTDECK_UI_PICKER").and_then(|p| parse_picker_target(&p)),
        }
    }
}

struct CropDialog {
    key: u8,
    asset: AssetId,
    handle: img::Handle,
    w: u32,
    h: u32,
    /// Downscaled first frame for fast previews.
    src: image::RgbaImage,
    crop: Crop,
    whole: bool,
    preview: img::Handle,
    animated: bool,
    /// Animated GIFs: every frame, shrunk for the live crop preview, with
    /// delays. The preview plays these with the current crop applied.
    frames: Vec<(image::RgbaImage, Duration)>,
}

struct TrimPrompt {
    key: u8,
    data_b64: String,
    limit: GifLimit,
    /// The suggested loop, playing (built in the background).
    preview: Option<Anim>,
}

#[derive(Default)]
struct SimForm {
    id: Option<TileId>,
    title: String,
    lines: String,
    progress: f32,
    use_progress: bool,
    bg: String,
    /// What the tile's rules match on (number or text; empty = none).
    value: String,
}

pub struct App {
    hooks: DevHooks,
    tab: Tab,
    status: Option<DaemonStatus>,
    error: Option<String>,
    notice: Option<String>,
    /// When `notice` last changed; finished notices clear after [`NOTICE_TTL`].
    notice_at: Instant,
    profile: Option<Profile>,
    profiles: Vec<ProfileName>,
    previews: Vec<(Option<String>, Option<img::Handle>)>,
    /// Frames per key, from the daemon; >1 means animated.
    frame_counts: Vec<u32>,
    /// Animated key previews, fetched with `KeyFrames`.
    anims: HashMap<u8, Anim>,
    /// Shared start for every animation.
    clock: Instant,
    selected: Option<u8>,
    form: TileForm,
    /// The multi-line action fields, per action slot.
    editors: [ActEditors; Slot::COUNT],
    crop: Option<CropDialog>,
    /// The colour picker, when open.
    picker: Option<Picker>,
    /// Deck names as typed in Settings, by deck id.
    deck_names: HashMap<String, String>,
    /// Every live id the daemon knows (Live tab, and the inspector's status).
    live_list: Vec<sd_proto::ipc::LiveInfo>,
    /// Waiting for a key click to put this live id on.
    placing: Option<TileId>,
    /// Something that would throw away the inspector's unapplied changes
    /// (another key, deck or profile, or closing the window), held while
    /// the user decides.
    leaving: Option<Box<Message>>,
    /// Carry on with this once the pending save succeeds.
    after_save: Option<Box<Message>>,
    /// `lan.allow` as typed: comma-separated.
    lan_allow: String,
    idle_after: String,
    /// Settings → Sources: the "add a source" form.
    src_form: crate::form::SourceForm,
    /// The settings as the daemon last sent them, so source edits don't also
    /// save half-edited LAN settings.
    settings_saved: Option<DaemonSettings>,
    /// The icon library is open, choosing for this.
    icons_for: Option<IconTarget>,
    /// The library's previews, rendered on first open.
    icon_previews: Vec<(&'static str, img::Handle)>,
    /// The profile's cooldown as typed (ms).
    profile_cooldown: String,
    profile_long_press: String,
    /// Decoded images the picker's previews need (tile image, rule icons).
    picker_assets: HashMap<AssetId, sd_render::Decoded>,
    /// Images already asked for, so each is fetched once.
    asset_requests: std::collections::HashSet<AssetId>,
    /// The inspector's draft preview and what it was drawn from.
    draft: std::cell::RefCell<Option<(String, img::Handle)>>,
    trim: Option<TrimPrompt>,
    outcome: Option<ActionOutcome>,
    tokens: Vec<TokenInfo>,
    new_token_label: String,
    new_token_scopes: String,
    created_token: Option<String>,
    sim: SimForm,
    brightness: u8,
    settings: Option<DaemonSettings>,
    new_profile: String,
    ticks: u32,
    shot_taken: bool,
    /// A file is being dragged over the window: `Some(key under the cursor)`.
    drag: Option<Option<u8>>,
    /// A key is being dragged on the grid: (from, key under the cursor).
    key_drag: Option<(u8, u8)>,
    /// The first file of the current drop was taken (multi-file drops use one).
    drop_taken: bool,
    /// Dropped where we couldn't tell the key: waiting for a click on one.
    pending_drop: Option<PathBuf>,
    /// Backups: include token hashes (default on).
    backup_tokens: bool,
    /// The inspector's "test a value" box for live-tile rules.
    rule_test: String,
    /// A backup picked for restore, inspected, waiting for "Restore".
    restore_pending: Option<sd_proto::ipc::BackupInfo>,
}

#[derive(Debug, Clone)]
pub enum Reply {
    Status,
    Profile,
    Previews,
    Tokens,
    Settings,
    Profiles,
    /// A mutation: on success, reload the profile.
    Saved(&'static str),
    Uploaded(u8, String),
    AssetForCrop(u8, AssetId),
    TokenCreated,
    Action,
    KeyFrames,
    BackupWritten,
    ProfileExported,
    ProfileImported,
    BackupInspected,
    Restored,
    RuleIcon(usize),
    LiveIcon,
    ToggleImage,
    Live,
    IconFor(IconTarget),
    AssetForPicker(AssetId),
}

/// An edit to one live-tile rule in the inspector.
#[derive(Debug, Clone)]
pub enum RuleEdit {
    Cond(CondChoice),
    Pattern(String),
    Min(String),
    Max(String),
    Bg(String),
    Fg(String),
    Text(String),
    Tint(String),
    PickIcon,
    ClearIcon,
    Up,
    Down,
    Remove,
}

#[derive(Debug, Clone)]
pub enum Message {
    Tick,
    Reply(Reply, Result<R, String>),
    Tab(Tab),
    SelectKey(u8),
    /// The mouse went down / came up / moved over a key on the grid.
    KeyDown(u8),
    KeyUp(u8),
    KeyHover(u8),
    /// The mouse left the grid (or came up between keys): no drag.
    GridLeft,
    /// Move key `from`'s tile to `to` (swapping with what's there).
    MoveKey(u8, u8),
    Kind(KindChoice),
    Fit(Fit),
    Bg(String),
    LiveId(String),
    LabelText(String),
    LabelSize(f32),
    LabelColor(String),
    LabelPos(LabelPosition),
    /// An edit to one of the key's actions.
    Act(Slot, ActEdit),
    Apply,
    ClearKey,
    TestAction,
    PickImage,
    Picked(Option<PathBuf>),
    FileDropped(PathBuf),
    DragHover,
    DragLeft,
    DragPoll,
    DragTarget(Option<u8>),
    DropOn(PathBuf, Option<u8>),
    CancelDrop,
    Press(PressChoice),
    ProfilePress(PressFeedback),
    Cooldown(String),
    ToggleOn(bool),
    ToggleBg(String),
    ToggleLabel(String),
    PickToggleImage,
    ToggleImagePicked(Option<PathBuf>),
    ClearToggleImage,
    ProfileLongPress(String),
    ProfileLongPressSave,
    ProfileCooldown(String),
    ProfileCooldownSave,
    EditCrop,
    CropChanged(Crop),
    CropWhole(bool),
    CropReset,
    CropDone,
    CropCancel,
    TrimAccept,
    TrimCancel,
    TokenLabel(String),
    TokenScopes(String),
    CreateToken,
    RevokeToken(String),
    CopyToken,
    DismissToken,
    SimId(TileId),
    SimTitle(String),
    SimLines(String),
    SimUseProgress(bool),
    SimProgress(f32),
    SimBg(String),
    SimValue(String),
    SimPush,
    Brightness(u8),
    BrightnessRelease,
    LanEnabled(bool),
    LanListen(String),
    LanAllow(String),
    IdleAfter(String),
    IdleTo(u8),
    SrcField(SrcField, String),
    SrcKind(crate::form::SourceChoice),
    SrcAdd,
    SrcEdit(usize),
    SrcRemove(usize),
    StaleAfter(String),
    SaveSettings,
    SwitchProfile(ProfileName),
    NewProfile(String),
    CreateProfile,
    DeleteProfile(ProfileName),
    DismissError,
    OpenPicker(ColorTarget),
    Picker(picker::Msg),
    /// Edit another deck (by id).
    SelectDeck(DeckChoice),
    DeckName(String, String),
    SaveDeckName(String),
    ForgetDeck(String),
    Shot(iced::window::Screenshot),
    /// Redraw animated previews.
    AnimTick,
    Rule(usize, RuleEdit),
    RuleAdd,
    RuleTest(String),
    RuleIconPicked(usize, Option<PathBuf>),
    PickLiveIcon,
    /// Open the built-in icon library for a key's image or icon.
    OpenIcons(IconTarget),
    IconChosen(&'static str),
    CloseIcons,
    LiveIconPicked(Option<PathBuf>),
    ClearLiveIcon,
    /// From the Incoming list: the next key clicked shows this id.
    PlaceLive(TileId),
    /// The window's close button (or Alt+F4, or the OS logging out).
    CloseRequested(iced::window::Id),
    /// From the unsaved-changes prompt: apply, then carry on with what was
    /// asked; throw the changes away, then carry on; or stay.
    ApplyAndGo,
    /// Throw away the inspector's unapplied changes.
    Discard,
    DiscardAndGo,
    KeepEditing,
    CancelPlace,
    BackupTokens(bool),
    BackupPick,
    ExportProfile(ProfileName),
    ExportProfileTo(ProfileName, Option<PathBuf>),
    ImportProfilePick,
    ImportProfileFrom(Option<PathBuf>),
    BackupTo(Option<PathBuf>),
    RestorePick,
    RestoreFrom(Option<PathBuf>),
    RestoreConfirm,
    RestoreCancel,
    TrimPreview(Result<Vec<(img::Handle, Duration)>, String>),
}

/// A typed value: a number if it reads as one, else text; empty = none.
fn parse_value(s: &str) -> Option<sd_proto::StateValue> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    Some(match t.parse::<f64>() {
        Ok(n) if n.is_finite() => sd_proto::StateValue::Number(n),
        _ => sd_proto::StateValue::Text(t.to_string()),
    })
}

/// Longest side of the frames an animated crop preview plays from.
const CROP_ANIM_PX: u32 = 160;

fn shrink_to(img: &image::RgbaImage, side: u32) -> image::RgbaImage {
    let (w, h) = img.dimensions();
    if w.max(h) <= side {
        return img.clone();
    }
    let s = side as f32 / w.max(h) as f32;
    image::imageops::resize(
        img,
        ((w as f32 * s).round() as u32).max(1),
        ((h as f32 * s).round() as u32).max(1),
        image::imageops::FilterType::Triangle,
    )
}

/// The trim prompt's suggested loop, decoded and shrunk off the UI thread.
async fn loop_preview(
    data_b64: String,
    start: usize,
    end: usize,
) -> Result<Vec<(img::Handle, Duration)>, String> {
    tokio::task::spawn_blocking(move || {
        let bytes = B64.decode(data_b64).map_err(|e| e.to_string())?;
        let frames = sd_render::gif::preview_loop(&bytes, start, end, TRIM_PREVIEW_PX)
            .map_err(|e| e.to_string())?;
        Ok(frames
            .into_iter()
            .map(|(f, d)| {
                let (w, h) = f.dimensions();
                (img::Handle::from_rgba(w, h, f.into_raw()), d)
            })
            .collect())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn parse_picker_target(s: &str) -> Option<ColorTarget> {
    let (name, n) = match s.split_once(':') {
        Some((a, b)) => (a, b.parse::<usize>().ok()?.checked_sub(1)?),
        None => (s, 0),
    };
    Some(match name {
        "bg" => ColorTarget::Bg,
        "label" => ColorTarget::Label,
        "sim" => ColorTarget::SimBg,
        "rule-bg" => ColorTarget::RuleBg(n),
        "rule-fg" => ColorTarget::RuleFg(n),
        "rule-tint" => ColorTarget::RuleTint(n),
        "toggle-bg" => ColorTarget::ToggleBg,
        _ => return None,
    })
}

/// Which of a key's actions an edit is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// The normal press.
    Main,
    /// Holding the key.
    Long,
    /// A toggle key's press while in its second state.
    Second,
}

fn slot_form(f: &mut TileForm, slot: Slot) -> &mut crate::form::ActionForm {
    match slot {
        Slot::Main => &mut f.action,
        Slot::Long => &mut f.long_press,
        Slot::Second => &mut f.toggle_action,
    }
}

impl Slot {
    pub const COUNT: usize = 3;
    pub const ALL: [Slot; Slot::COUNT] = [Slot::Main, Slot::Long, Slot::Second];
    fn i(self) -> usize {
        self as usize
    }
}

#[derive(Debug, Clone)]
pub enum ActEdit {
    Choice(ActionChoice),
    Argv(text_editor::Action),
    Shell(bool),
    Cwd(String),
    Timeout(String),
    Method(HttpMethod),
    Url(String),
    Headers(text_editor::Action),
    Body(text_editor::Action),
    Page(ProfileName),
    Step(String),
    Target(String),
    SeqAdd,
    SeqRemove(usize),
    SeqUp(usize),
    SeqKind(usize, crate::form::StepChoice),
    SeqText(usize, String),
    SeqMethod(usize, HttpMethod),
    SeqPage(usize, ProfileName),
    /// Edit a kept step on its line, dropping the settings the line can't show.
    SeqSimplify(usize),
}

/// An action's multi-line fields (iced keeps their cursor and selection).
#[derive(Default)]
struct ActEditors {
    argv: text_editor::Content,
    headers: text_editor::Content,
    body: text_editor::Content,
}

impl ActEditors {
    fn load(a: &crate::form::ActionForm) -> ActEditors {
        ActEditors {
            argv: text_editor::Content::with_text(&a.argv),
            headers: text_editor::Content::with_text(&a.headers),
            body: text_editor::Content::with_text(&a.body),
        }
    }

    fn store(&self, a: &mut crate::form::ActionForm) {
        a.argv = self.argv.text();
        a.headers = self.headers.text();
        a.body = self.body.text();
    }
}

/// Where an icon from the library goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconTarget {
    /// A visual key's image.
    Image,
    /// A live tile's resting icon.
    Resting,
    /// Rule `n`'s icon.
    Rule(usize),
    /// A toggle key's second-state image.
    Toggle,
}

/// A deck in the top-bar picker.
#[derive(Debug, Clone, PartialEq)]
pub struct DeckChoice {
    pub id: String,
    pub label: String,
}

impl std::fmt::Display for DeckChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

/// The message a colour field sends when its text becomes `hex`.
fn color_message(t: ColorTarget, hex: String) -> Message {
    match t {
        ColorTarget::Bg => Message::Bg(hex),
        ColorTarget::Label => Message::LabelColor(hex),
        ColorTarget::SimBg => Message::SimBg(hex),
        ColorTarget::RuleBg(i) => Message::Rule(i, RuleEdit::Bg(hex)),
        ColorTarget::RuleFg(i) => Message::Rule(i, RuleEdit::Fg(hex)),
        ColorTarget::RuleTint(i) => Message::Rule(i, RuleEdit::Tint(hex)),
        ColorTarget::ToggleBg => Message::ToggleBg(hex),
    }
}

/// How long a finished status message stays at the bottom of the window.
const NOTICE_TTL: Duration = Duration::from_secs(10);

fn ask(req: Q, reply: Reply) -> Task<Message> {
    Task::perform(call(req), move |r| Message::Reply(reply.clone(), r))
}

impl App {
    pub fn new(hooks: DevHooks) -> (App, Task<Message>) {
        // Same as the CLI's --deck: open on a given deck (id or name).
        if let Some(d) = std::env::var("RUSTDECK_DECK")
            .ok()
            .filter(|d| !d.is_empty())
        {
            crate::ipc::set_deck(Some(d));
        }
        // Dev hook: open on the icon library (for headless screenshots).
        let icons_hook = std::env::var_os("RUSTDECK_UI_ICONS").is_some();
        let mut app = App {
            tab: hooks.tab.unwrap_or(Tab::Keys),
            selected: hooks.key,
            hooks,
            status: None,
            error: None,
            notice: None,
            notice_at: Instant::now(),
            profile: None,
            profiles: Vec::new(),
            previews: Vec::new(),
            frame_counts: Vec::new(),
            anims: HashMap::new(),
            clock: Instant::now(),
            form: TileForm::default(),
            editors: Default::default(),
            crop: None,
            picker: None,
            picker_assets: HashMap::new(),
            asset_requests: Default::default(),
            draft: Default::default(),
            deck_names: HashMap::new(),
            live_list: Vec::new(),
            placing: None,
            leaving: None,
            after_save: None,
            lan_allow: String::new(),
            idle_after: String::new(),
            src_form: Default::default(),
            settings_saved: None,
            icons_for: None,
            icon_previews: Vec::new(),
            profile_cooldown: String::new(),
            profile_long_press: String::new(),
            trim: None,
            outcome: None,
            tokens: Vec::new(),
            new_token_label: String::new(),
            new_token_scopes: String::new(),
            created_token: None,
            sim: SimForm {
                bg: "#102040".into(),
                progress: 0.5,
                ..Default::default()
            },
            brightness: 70,
            settings: None,
            new_profile: String::new(),
            ticks: 0,
            shot_taken: false,
            drag: None,
            key_drag: None,
            drop_taken: false,
            pending_drop: None,
            backup_tokens: true,
            rule_test: String::new(),
            restore_pending: None,
        };
        if icons_hook {
            app.icon_previews = icon_previews();
            app.icons_for = Some(IconTarget::Resting);
        }
        let mut tasks = vec![app.reload_all()];
        if let Some(p) = app.hooks.image.clone() {
            tasks.push(Task::done(Message::Picked(Some(p))));
        }
        (app, Task::batch(tasks))
    }

    pub fn title(&self) -> String {
        match &self.status {
            Some(s) => format!("rustdeck — {}", s.active_profile),
            None => "rustdeck".into(),
        }
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let tick = iced::time::every(Duration::from_millis(1500)).map(|_| Message::Tick);
        let drops = iced::event::listen_with(|e, _, _| match e {
            iced::Event::Window(iced::window::Event::FileDropped(p)) => {
                Some(Message::FileDropped(p))
            }
            iced::Event::Window(iced::window::Event::FileHovered(_)) => Some(Message::DragHover),
            iced::Event::Window(iced::window::Event::FilesHoveredLeft) => Some(Message::DragLeft),
            _ => None,
        });
        let closes = iced::window::close_requests().map(Message::CloseRequested);
        let mut subs = vec![tick, drops, closes];
        let trim_playing = self.trim.as_ref().is_some_and(|t| t.preview.is_some());
        let crop_playing = self.crop.as_ref().is_some_and(|d| d.animated);
        if !self.anims.is_empty() || trim_playing || crop_playing {
            subs.push(iced::time::every(Duration::from_millis(30)).map(|_| Message::AnimTick));
        }
        if self.drag.is_some() && drop::cursor_supported() {
            // Track the key under the cursor while a file is dragged over us.
            subs.push(iced::time::every(Duration::from_millis(50)).map(|_| Message::DragPoll));
        }
        Subscription::batch(subs)
    }

    fn reload_all(&self) -> Task<Message> {
        Task::batch([
            ask(Q::Status, Reply::Status),
            ask(Q::GetProfile { name: None }, Reply::Profile),
            ask(Q::Previews, Reply::Previews),
            ask(Q::ListTokens, Reply::Tokens),
            ask(Q::GetSettings, Reply::Settings),
            ask(Q::ListProfiles, Reply::Profiles),
        ])
    }

    /// What key `k` shows right now: the current frame if it's animated.
    fn preview_handle(&self, k: u8) -> Option<img::Handle> {
        match self.anims.get(&k) {
            Some(a) => Some(a.frame(self.clock.elapsed()).clone()),
            None => self.previews.get(usize::from(k)).and_then(|p| p.1.clone()),
        }
    }

    fn key_count(&self) -> u8 {
        self.status.as_ref().map(|s| s.rows * s.cols).unwrap_or(15)
    }

    fn load_form(&mut self) {
        let tile = self.selected.and_then(|k| self.profile.as_ref()?.tile(k));
        self.form = TileForm::from_tile(tile);
        for slot in Slot::ALL {
            self.editors[slot.i()] = ActEditors::load(self.act(slot));
        }
        self.outcome = None;
    }

    fn act(&self, slot: Slot) -> &crate::form::ActionForm {
        match slot {
            Slot::Main => &self.form.action,
            Slot::Long => &self.form.long_press,
            Slot::Second => &self.form.toggle_action,
        }
    }

    fn act_mut(&mut self, slot: Slot) -> &mut crate::form::ActionForm {
        slot_form(&mut self.form, slot)
    }

    /// The form with the multi-line editors' text copied in.
    fn form_with_editors(&self) -> TileForm {
        let mut f = self.form.clone();
        for slot in Slot::ALL {
            self.editors[slot.i()].store(slot_form(&mut f, slot));
        }
        f
    }

    /// The selected key's inspector differs from what's saved: Apply hasn't
    /// been pressed since the last change. Compared as tiles, so a field
    /// that only looks different (whitespace, hex case) doesn't count; a
    /// form that doesn't parse does.
    pub fn unsaved_changes(&self) -> Option<u8> {
        let key = self.selected?;
        let profile = self.profile.as_ref()?;
        let f = self.form_with_editors();
        let saved = profile.tile(key).cloned();
        match f.to_tile(key) {
            Ok(t) if t == saved => None,
            _ => Some(key),
        }
    }

    /// Whether `msg` would replace the inspector's form with something else.
    fn discards_edits(&self, msg: &Message) -> bool {
        match msg {
            Message::SelectKey(k) => self.selected != Some(*k),
            // Even on the same key: the dropped image restarts its form.
            Message::DropOn(_, Some(_)) => true,
            Message::SelectDeck(d) => {
                self.status.as_ref().and_then(|s| s.deck.as_deref()) != Some(d.id.as_str())
            }
            Message::SwitchProfile(_) | Message::CloseRequested(_) => true,
            // The form reloads after a move: apply or discard first.
            Message::MoveKey(..) => true,
            _ => false,
        }
    }

    fn save_tile(&mut self) -> Task<Message> {
        let (Some(key), Some(profile)) = (self.selected, self.profile.as_ref()) else {
            return Task::none();
        };
        self.form = self.form_with_editors();
        let mut p = profile.clone();
        match self.form.to_tile(key) {
            Ok(Some(t)) => p.set_tile(t),
            Ok(None) => p.clear_tile(key),
            Err(e) => {
                self.error = Some(e);
                return Task::none();
            }
        }
        self.profile = Some(p.clone());
        ask(Q::PutProfile { profile: p }, Reply::Saved("saved"))
    }

    fn import(&mut self, path: PathBuf) -> Task<Message> {
        let Some(key) = self.selected else {
            self.error = Some("select a key first, then drop or pick an image".into());
            return Task::none();
        };
        match std::fs::read(&path) {
            Ok(bytes) => {
                let data_b64 = B64.encode(&bytes);
                self.notice = Some(format!("uploading {}…", path.display()));
                ask(
                    Q::PutAsset {
                        data_b64: data_b64.clone(),
                    },
                    Reply::Uploaded(key, data_b64),
                )
            }
            Err(e) => {
                self.error = Some(format!("{}: {e}", path.display()));
                Task::none()
            }
        }
    }

    fn open_crop(&mut self, key: u8, asset: AssetId, bytes: Vec<u8>) {
        let decoded = match sd_render::decode(&bytes) {
            Ok(d) => d,
            Err(e) => {
                self.error = Some(format!("can't read image: {e}"));
                return;
            }
        };
        let animated = decoded.frame_count() > 1;
        let frames = match &decoded {
            sd_render::Decoded::Animated(f) => f
                .iter()
                .map(|f| (shrink_to(&f.image, CROP_ANIM_PX), f.delay))
                .collect(),
            sd_render::Decoded::Still(_) => Vec::new(),
        };
        let first = decoded.first().clone();
        let (w, h) = first.dimensions();
        // Previews work on a ≤512px copy; crops are normalized so this is exact enough.
        let src = if w.max(h) > 512 {
            let s = 512.0 / w.max(h) as f32;
            image::imageops::resize(
                &first,
                ((w as f32 * s) as u32).max(1),
                ((h as f32 * s) as u32).max(1),
                image::imageops::FilterType::Triangle,
            )
        } else {
            first.clone()
        };
        let existing = (self.form.image.as_ref() == Some(&asset))
            .then_some(self.form.crop)
            .flatten();
        let whole = existing.is_none() && self.form.image.as_ref() == Some(&asset);
        let crop = existing.unwrap_or_else(|| SquareCrop::full(w, h).to_crop(w, h));
        let handle = img::Handle::from_rgba(w, h, first.into_raw());
        let mut d = CropDialog {
            key,
            asset,
            handle,
            w,
            h,
            src,
            crop,
            whole,
            preview: img::Handle::from_rgba(1, 1, vec![0; 4]),
            animated,
            frames,
        };
        self.refresh_crop_preview(&mut d);
        self.crop = Some(d);
    }

    /// The text currently in the colour field `t`.
    fn color_field(&self, t: ColorTarget) -> String {
        let rule = |i: usize, f: fn(&RuleForm) -> &String| {
            self.form
                .rules
                .get(i)
                .map(|r| f(r).clone())
                .unwrap_or_default()
        };
        match t {
            ColorTarget::Bg => self.form.bg.clone(),
            ColorTarget::Label => self.form.label_color.clone(),
            ColorTarget::SimBg => self.sim.bg.clone(),
            ColorTarget::RuleBg(i) => rule(i, |r| &r.bg),
            ColorTarget::RuleFg(i) => rule(i, |r| &r.fg),
            ColorTarget::RuleTint(i) => rule(i, |r| &r.tint),
            ColorTarget::ToggleBg => self.form.toggle_bg.clone(),
        }
    }

    /// The state the simulator would push.
    fn sim_state(&self) -> TileState {
        TileState {
            title: (!self.sim.title.is_empty()).then(|| self.sim.title.clone()),
            lines: self
                .sim
                .lines
                .split('|')
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(|t| Line {
                    text: t.into(),
                    color: None,
                })
                .collect(),
            progress: self.sim.use_progress.then_some(self.sim.progress),
            bg: sd_proto::Color::parse(self.sim.bg.trim()),
            fg: None,
            value: parse_value(&self.sim.value),
            image: None,
            fields: Default::default(),
        }
    }

    /// The profile's live tile the simulator is pushing to.
    fn sim_tile(&self) -> Option<&sd_proto::Tile> {
        let id = self.sim.id.as_ref()?;
        self.profile
            .as_ref()?
            .tiles
            .iter()
            .find(|t| matches!(&t.content, Content::Live { id: tid, .. } if tid == id))
    }

    /// Fetch the images the form uses (key image, resting and rule icons,
    /// second state) that we haven't decoded, so the draft preview and the
    /// tint notes can draw them.
    fn fetch_form_assets(&mut self) -> Task<Message> {
        if self.status.is_none() {
            return Task::none();
        }
        let f = &self.form;
        let mut ids: Vec<AssetId> = f
            .rules
            .iter()
            .filter_map(|r| r.icon.clone())
            .chain(f.image.clone())
            .chain(f.toggle_image.clone())
            .filter(|id| !self.picker_assets.contains_key(id) && !self.asset_requests.contains(id))
            .collect();
        ids.sort();
        ids.dedup();
        self.asset_requests.extend(ids.iter().cloned());
        Task::batch(
            ids.into_iter()
                .map(|id| ask(Q::GetAsset { id: id.clone() }, Reply::AssetForPicker(id))),
        )
    }

    /// The icon a live rule shows: its own, else the tile's resting icon.
    /// `None` rule = the resting look.
    fn shown_icon(&self, rule: Option<usize>) -> Option<&AssetId> {
        rule.and_then(|i| self.form.rules.get(i)?.icon.as_ref())
            .or(self.form.image.as_ref())
    }

    /// How a tint would look on that icon, once it's decoded.
    fn icon_effect(&self, rule: Option<usize>) -> Option<sd_render::svg::TintEffect> {
        let id = self.shown_icon(rule)?;
        Some(sd_render::svg::tint_effect(
            self.picker_assets.get(id)?.first(),
        ))
    }

    /// A background colour field, or (when an opaque icon covers the whole
    /// key, so only a tint can show) a note saying so.
    fn bg_control<'a>(
        &self,
        rule: Option<usize>,
        value: &'a str,
        on_input: impl Fn(String) -> Message + 'a,
        open: Message,
        clear: Message,
    ) -> Element<'a, Message> {
        if !self.bg_covered(rule) {
            return picker::field("#rrggbb", value, 80.0, on_input, open);
        }
        let mut r = row![text("covered by the icon").size(12).style(text::secondary)]
            .spacing(4)
            .align_y(Alignment::Center);
        if !value.trim().is_empty() {
            r = r.push(button(text("clear").size(12)).on_press(clear));
        }
        r.into()
    }

    /// Whether the icon shown covers the background, so a background colour
    /// can't show (opaque images only take a tint).
    fn bg_covered(&self, rule: Option<usize>) -> bool {
        self.icon_effect(rule) == Some(sd_render::svg::TintEffect::Wash)
    }

    /// What's off about rule `i`'s tint, if anything. `assume_tint`: judge as
    /// if a tint were set (the picker is choosing one).
    fn tint_note(&self, i: usize, assume_tint: bool) -> Option<String> {
        let r = self.form.rules.get(i)?;
        if !assume_tint && r.tint.trim().is_empty() {
            return None;
        }
        if self.shown_icon(Some(i)).is_none() {
            return Some(
                "Icon tint needs an icon: pick one for this rule, or a resting icon for the \
                 tile above, and the tint recolours it."
                    .into(),
            );
        }
        None
    }

    fn picker_note(&self, t: ColorTarget) -> Option<String> {
        use sd_render::svg::TintEffect;
        match t {
            ColorTarget::RuleTint(i) => self.tint_note(i, true).or_else(|| {
                Some(match self.icon_effect(Some(i))? {
                    TintEffect::Shape => "The icon has a transparent background, so its shape is \
                                          filled with this colour."
                        .into(),
                    TintEffect::Wash => "The icon has no transparency (a photo, or any JPEG), so \
                                         this colour is washed over the whole picture."
                        .into(),
                })
            }),
            ColorTarget::RuleFg(i)
                if self.form.rules.get(i).is_some_and(|r| r.text.trim().is_empty()) =>
            {
                Some("Previewed on a sample title. The colour applies to the pushed title and lines, or this rule's Title.".into())
            }
            _ => None,
        }
    }

    /// Images the picker's previews draw: the key's image and any rule icons.
    fn picker_asset_ids(&self, t: ColorTarget) -> Vec<AssetId> {
        if t == ColorTarget::SimBg {
            return match self.sim_tile().map(|t| &t.content) {
                Some(Content::Live { rules, .. }) => {
                    rules.iter().filter_map(|r| r.icon.clone()).collect()
                }
                _ => Vec::new(),
            };
        }
        self.form
            .image
            .iter()
            .chain(self.form.toggle_image.iter())
            .cloned()
            .chain(self.form.rules.iter().filter_map(|r| r.icon.clone()))
            .collect()
    }

    /// The selected key (or, for the simulator, its live tile) rendered with
    /// `c` in the picker's field, at device size.
    fn picker_preview(&self, t: ColorTarget, c: Option<Color>) -> img::Handle {
        const PX: u32 = 72;
        let hex = c.map(|c| c.to_string()).unwrap_or_default();
        let asset = |id: Option<&AssetId>| id.and_then(|id| self.picker_assets.get(id));
        let rgb = if t == ColorTarget::SimBg {
            let tile = self.sim_tile();
            let rules: &[sd_proto::Rule] = match tile.map(|t| &t.content) {
                Some(Content::Live { rules, .. }) => rules,
                _ => &[],
            };
            let mut state = self.sim_state();
            state.bg = c;
            let rule = sd_proto::rules::first_match(rules, state.rule_value().as_ref());
            let icon = asset(rule.and_then(|r| r.icon.as_ref()));
            let (id, rest_icon, rest_bg) = match tile.map(|t| &t.content) {
                Some(Content::Live { id, icon, bg, .. }) => (id.as_str(), icon.as_ref(), *bg),
                _ => ("", None, None),
            };
            sd_render::render_live_tile(
                PX,
                id,
                sd_render::LiveLook {
                    icon: asset(rest_icon),
                    bg: rest_bg,
                    label: tile.and_then(|t| t.label.as_ref()),
                    stale: false,
                },
                Some(&state),
                None,
                rule,
                icon,
            )
            .first()
            .clone()
        } else {
            let mut f = self.form.clone();
            match t {
                ColorTarget::Bg => f.bg = hex,
                ColorTarget::Label => f.label_color = hex,
                ColorTarget::RuleBg(i) | ColorTarget::RuleFg(i) | ColorTarget::RuleTint(i) => {
                    if let Some(r) = f.rules.get_mut(i) {
                        match t {
                            ColorTarget::RuleBg(_) => r.bg = hex,
                            ColorTarget::RuleFg(_) => r.fg = hex,
                            _ => r.tint = hex,
                        }
                    }
                }
                ColorTarget::SimBg => {}
                ColorTarget::ToggleBg => {
                    // Preview the second state.
                    f.toggle_bg = hex;
                    if !f.toggle_bg.trim().is_empty() {
                        f.bg = f.toggle_bg.clone();
                    }
                    if let Some(i) = f.toggle_image.clone() {
                        f.image = Some(i);
                        f.crop = None;
                    }
                    if !f.toggle_label.trim().is_empty() {
                        f.label_text = f.toggle_label.clone();
                    }
                }
            }
            self.render_form(&f, Some(t))
                .unwrap_or_else(|| image::RgbImage::new(PX, PX))
        };
        let rgba = image::DynamicImage::ImageRgb8(rgb).into_rgba8();
        img::Handle::from_rgba(PX, PX, rgba.into_raw())
    }

    /// The form `f` drawn at device size the way the deck would draw it.
    /// `t`: the colour being picked, which picks what a live tile shows;
    /// `None` = the draft (the value in "Preview a value", else the resting look).
    fn render_form(&self, f: &TileForm, t: Option<ColorTarget>) -> Option<image::RgbImage> {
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
                };
                sd_render::render_visual(PX, &content, label.as_ref(), asset(f.image.as_ref()))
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

    fn refresh_crop_preview(&self, d: &mut CropDialog) {
        let bg = sd_proto::Color::parse(self.form.bg.trim()).unwrap_or(sd_proto::Color::BLACK);
        let crop = (!d.whole).then_some(d.crop);
        // Animated: the frame that is up now, so the preview plays.
        let src = if d.frames.len() > 1 {
            let delays: Vec<Duration> = d.frames.iter().map(|f| f.1).collect();
            let total = delays.iter().sum();
            &d.frames[crate::anim::frame_index(&delays, total, self.clock.elapsed())].0
        } else {
            &d.src
        };
        let mut out = sd_render::fit_image(src, 72, self.form.fit, bg, crop);
        if !self.form.label_text.trim().is_empty() {
            let content = Content::Visual {
                image: None,
                fit: self.form.fit,
                bg,
                crop: None,
            };
            let label = sd_proto::Label {
                text: self.form.label_text.clone(),
                size: self.form.label_size,
                color: sd_proto::Color::parse(&self.form.label_color)
                    .unwrap_or(sd_proto::Color::WHITE),
                position: self.form.label_pos,
            };
            let still =
                sd_render::Decoded::Still(image::DynamicImage::ImageRgb8(out.clone()).into_rgba8());
            out = sd_render::render_visual(72, &content, Some(&label), Some(&still))
                .first()
                .clone();
        }
        let rgba = image::DynamicImage::ImageRgb8(out).into_rgba8();
        d.preview = img::Handle::from_rgba(72, 72, rgba.into_raw());
    }

    pub fn update(&mut self, msg: Message) -> Task<Message> {
        let before = self.notice.clone();
        let task = self.update_inner(msg);
        if self.notice != before {
            self.notice_at = Instant::now();
        }
        Task::batch([task, self.fetch_form_assets()])
    }

    fn update_inner(&mut self, msg: Message) -> Task<Message> {
        if self.discards_edits(&msg) && self.unsaved_changes().is_some() {
            self.leaving = Some(Box::new(msg));
            return Task::none();
        }
        match msg {
            Message::Tick => {
                // "…" marks work in progress; that notice stays until it's done.
                if self.notice.as_ref().is_some_and(|n| !n.ends_with('…'))
                    && self.notice_at.elapsed() >= NOTICE_TTL
                {
                    self.notice = None;
                }
                self.ticks += 1;
                if self.hooks.screenshot.is_some() && !self.shot_taken && self.ticks >= 2 {
                    self.shot_taken = true;
                    return iced::window::latest()
                        .and_then(iced::window::screenshot)
                        .map(Message::Shot);
                }
                let mut polls = vec![
                    ask(Q::Status, Reply::Status),
                    ask(Q::Previews, Reply::Previews),
                ];
                if self.tab == Tab::Live || self.form.kind == KindChoice::Live {
                    polls.push(ask(Q::ListLive, Reply::Live));
                }
                return Task::batch(polls);
            }
            Message::Shot(s) => {
                if let Some(path) = self.hooks.screenshot.clone() {
                    match image::RgbaImage::from_raw(s.size.width, s.size.height, s.rgba.to_vec()) {
                        Some(i) => {
                            if let Err(e) = i.save(&path) {
                                eprintln!("screenshot: {e}");
                            }
                        }
                        None => eprintln!("screenshot: bad buffer"),
                    }
                }
                return iced::exit();
            }
            Message::Reply(kind, result) => return self.on_reply(kind, result),
            Message::Tab(t) => {
                self.tab = t;
                if t == Tab::Live {
                    return ask(Q::ListLive, Reply::Live);
                }
            }
            // Only reached with nothing unapplied (see `discards_edits`).
            Message::CloseRequested(id) => return iced::window::close(id),
            Message::KeepEditing => self.leaving = None,
            Message::Discard => self.load_form(),
            Message::DiscardAndGo => {
                if let Some(next) = self.leaving.take() {
                    self.load_form();
                    return self.update(*next);
                }
            }
            Message::ApplyAndGo => {
                if let Some(next) = self.leaving.take() {
                    self.error = None;
                    let t = self.save_tile();
                    if self.error.is_none() {
                        self.after_save = Some(next);
                    }
                    // Else it didn't parse: stay, so the error can be fixed.
                    return t;
                }
            }
            Message::PlaceLive(id) => {
                self.notice = Some(format!("Click an empty key to show {id} on it."));
                self.placing = Some(id);
                self.tab = Tab::Keys;
            }
            Message::CancelPlace => {
                self.placing = None;
                self.notice = None;
            }
            Message::PickLiveIcon => {
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .add_filter("Icons", &["svg", "png", "jpg", "jpeg", "gif"])
                            .pick_file()
                            .await
                            .map(|f| f.path().to_path_buf())
                    },
                    Message::LiveIconPicked,
                );
            }
            Message::LiveIconPicked(Some(path)) => match std::fs::read(&path) {
                Ok(bytes) => {
                    return ask(
                        Q::PutAsset {
                            data_b64: B64.encode(&bytes),
                        },
                        Reply::LiveIcon,
                    );
                }
                Err(e) => self.error = Some(format!("{}: {e}", path.display())),
            },
            Message::LiveIconPicked(None) => {}
            Message::ClearLiveIcon => self.form.image = None,
            Message::OpenIcons(t) => {
                if self.icon_previews.is_empty() {
                    self.icon_previews = icon_previews();
                }
                self.icons_for = Some(t);
            }
            Message::CloseIcons => self.icons_for = None,
            Message::IconChosen(name) => {
                if let (Some(t), Some(svg)) = (self.icons_for.take(), sd_render::icons::get(name)) {
                    return ask(
                        Q::PutAsset {
                            data_b64: B64.encode(svg.as_bytes()),
                        },
                        Reply::IconFor(t),
                    );
                }
            }
            Message::KeyDown(k) => {
                // A placement or a dropped file waits for a plain click.
                if self.placing.is_none() && self.pending_drop.is_none() {
                    self.key_drag = Some((k, k));
                }
            }
            Message::KeyHover(k) => {
                if let Some((_, over)) = &mut self.key_drag {
                    *over = k;
                }
            }
            Message::GridLeft => self.key_drag = None,
            Message::KeyUp(k) => {
                return match self.key_drag.take() {
                    Some((from, _)) if from != k => self.update(Message::MoveKey(from, k)),
                    _ => self.update(Message::SelectKey(k)),
                };
            }
            Message::MoveKey(from, to) => {
                let Some(p) = &self.profile else {
                    return Task::none();
                };
                if p.tile(from).is_none() {
                    return Task::none(); // dragging an empty key moves nothing
                }
                let what = if p.tile(to).is_some() {
                    format!("swapped keys {from} and {to}")
                } else {
                    format!("moved key {from} to {to}")
                };
                let name = p.name.clone();
                // Locally too, so the form still matches its key until the
                // daemon's copy arrives.
                if let Some(p) = &mut self.profile {
                    p.move_key(from, to);
                }
                self.selected = match self.selected {
                    Some(k) if k == from => Some(to),
                    Some(k) if k == to => Some(from),
                    s => s,
                };
                self.notice = Some(what);
                return ask(
                    Q::MoveKey {
                        profile: name,
                        from,
                        to,
                    },
                    Reply::Saved("key moved"),
                );
            }
            Message::SelectKey(k)
                if self.selected == Some(k)
                    && self.placing.is_none()
                    && self.pending_drop.is_none() =>
            {
                // Already editing it: keep the form as it is.
            }
            Message::SelectKey(k) => {
                if let Some(id) = self.placing.take() {
                    if self.profile.as_ref().and_then(|p| p.tile(k)).is_some() {
                        self.error = Some(format!(
                            "key {k} already shows something; click an empty key, or clear this one first"
                        ));
                        self.placing = Some(id);
                        return Task::none();
                    }
                    self.selected = Some(k);
                    self.load_form();
                    self.form.kind = KindChoice::Live;
                    self.form.live_id = id.to_string();
                    self.form.bg = String::new();
                    self.notice = Some(format!(
                        "{id} is on key {k}. Give it an icon and rules here."
                    ));
                    return self.save_tile();
                }
                self.selected = Some(k);
                self.load_form();
                if let Some(p) = self.pending_drop.take() {
                    return self.import(p);
                }
            }
            Message::DragHover => {
                if self.drag.is_none() {
                    self.drag = Some(None);
                    self.drop_taken = false;
                    return drop::key_under_cursor(self.key_count()).map(Message::DragTarget);
                }
            }
            Message::DragPoll => {
                return drop::key_under_cursor(self.key_count()).map(Message::DragTarget);
            }
            Message::DragTarget(k) => {
                if let Some(d) = &mut self.drag {
                    *d = k;
                }
            }
            Message::DragLeft => self.drag = None,
            Message::FileDropped(p) => {
                self.drag = None;
                if std::mem::replace(&mut self.drop_taken, true) {
                    return Task::none(); // a multi-file drop: the first file wins
                }
                if self.crop.is_some() || self.trim.is_some() {
                    self.error =
                        Some("finish or cancel the open dialog before dropping an image".into());
                    return Task::none();
                }
                return drop::key_under_cursor(self.key_count())
                    .map(move |k| Message::DropOn(p.clone(), k));
            }
            Message::DropOn(p, Some(k)) => {
                self.tab = Tab::Keys;
                self.pending_drop = None;
                self.selected = Some(k);
                self.load_form();
                return self.import(p);
            }
            Message::DropOn(p, None) => {
                self.tab = Tab::Keys;
                self.pending_drop = Some(p);
            }
            Message::CancelDrop => self.pending_drop = None,
            Message::AnimTick => {
                if let Some(mut d) = self.crop.take() {
                    if d.animated {
                        self.refresh_crop_preview(&mut d);
                    }
                    self.crop = Some(d);
                }
            }
            Message::TrimPreview(r) => match (r, &mut self.trim) {
                (Ok(frames), Some(t)) => t.preview = Anim::new(frames),
                (Err(e), Some(_)) => self.notice = Some(format!("no loop preview: {e}")),
                _ => {}
            },
            Message::Press(c) => self.form.press = c,
            Message::Cooldown(s) => self.form.cooldown = s,
            Message::ToggleOn(on) => self.form.toggle_on = on,
            Message::ToggleBg(s) => self.form.toggle_bg = s,
            Message::ToggleLabel(s) => self.form.toggle_label = s,
            Message::ClearToggleImage => self.form.toggle_image = None,
            Message::PickToggleImage => {
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .add_filter("Images", &["svg", "png", "jpg", "jpeg", "gif"])
                            .pick_file()
                            .await
                            .map(|f| f.path().to_path_buf())
                    },
                    Message::ToggleImagePicked,
                );
            }
            Message::ToggleImagePicked(Some(path)) => match std::fs::read(&path) {
                Ok(bytes) => {
                    return ask(
                        Q::PutAsset {
                            data_b64: B64.encode(&bytes),
                        },
                        Reply::ToggleImage,
                    );
                }
                Err(e) => self.error = Some(format!("{}: {e}", path.display())),
            },
            Message::ToggleImagePicked(None) => {}
            Message::ProfileLongPress(s) => self.profile_long_press = s,
            Message::ProfileLongPressSave => {
                let ms = match self.profile_long_press.trim() {
                    "" => sd_proto::profile::DEFAULT_LONG_PRESS_MS,
                    s => match s.parse::<u32>() {
                        Ok(ms) if (200..=5000).contains(&ms) => ms,
                        _ => {
                            self.error = Some("long press: 200 to 5000 ms".into());
                            return Task::none();
                        }
                    },
                };
                if let Some(p) = &self.profile {
                    let mut p = p.clone();
                    p.long_press_ms = ms;
                    self.profile = Some(p.clone());
                    self.profile_long_press = ms.to_string();
                    return ask(
                        Q::PutProfile { profile: p },
                        Reply::Saved("long press saved"),
                    );
                }
            }
            Message::ProfileCooldown(s) => self.profile_cooldown = s,
            Message::ProfileCooldownSave => {
                let ms = match crate::form::parse_cooldown(&self.profile_cooldown) {
                    Ok(ms) => ms.unwrap_or(sd_proto::profile::DEFAULT_COOLDOWN_MS),
                    Err(e) => {
                        self.error = Some(e);
                        return Task::none();
                    }
                };
                if let Some(p) = &self.profile {
                    let mut p = p.clone();
                    p.cooldown_ms = ms;
                    self.profile = Some(p.clone());
                    self.profile_cooldown = ms.to_string();
                    return ask(Q::PutProfile { profile: p }, Reply::Saved("cooldown saved"));
                }
            }
            Message::ProfilePress(f) => {
                if let Some(p) = &self.profile {
                    let mut p = p.clone();
                    p.press_feedback = f;
                    self.profile = Some(p.clone());
                    return ask(Q::PutProfile { profile: p }, Reply::Saved("saved"));
                }
            }
            Message::Kind(k) => self.form.kind = k,
            Message::Fit(f) => {
                self.form.fit = f;
                if let Some(mut d) = self.crop.take() {
                    self.refresh_crop_preview(&mut d);
                    self.crop = Some(d);
                }
            }
            Message::Bg(s) => self.form.bg = s,
            Message::LiveId(s) => self.form.live_id = s,
            Message::LabelText(s) => self.form.label_text = s,
            Message::LabelSize(s) => self.form.label_size = s,
            Message::LabelColor(s) => self.form.label_color = s,
            Message::LabelPos(p) => self.form.label_pos = p,
            Message::Act(slot, e) => {
                let ed = &mut self.editors[slot.i()];
                match e {
                    ActEdit::Argv(a) => ed.argv.perform(a),
                    ActEdit::Headers(a) => ed.headers.perform(a),
                    ActEdit::Body(a) => ed.body.perform(a),
                    e => {
                        let a = self.act_mut(slot);
                        match e {
                            ActEdit::Choice(c) => a.choice = c,
                            ActEdit::Shell(b) => a.shell = b,
                            ActEdit::Cwd(s) => a.cwd = s,
                            ActEdit::Timeout(s) => a.timeout = s,
                            ActEdit::Method(m) => a.method = m,
                            ActEdit::Url(s) => a.url = s,
                            ActEdit::Page(p) => a.page = Some(p),
                            ActEdit::Step(s) => a.step = s,
                            ActEdit::Target(s) => a.target = s,
                            ActEdit::SeqAdd => {
                                if a.steps.len() < sd_proto::profile::MAX_SEQUENCE_STEPS {
                                    a.steps.push(Default::default());
                                }
                            }
                            ActEdit::SeqRemove(i) if i < a.steps.len() => {
                                a.steps.remove(i);
                            }
                            ActEdit::SeqUp(i) if i > 0 && i < a.steps.len() => {
                                a.steps.swap(i, i - 1)
                            }
                            ActEdit::SeqKind(i, k) => {
                                if let Some(s) = a.steps.get_mut(i) {
                                    *s = crate::form::StepForm {
                                        choice: k,
                                        ..Default::default()
                                    };
                                }
                            }
                            ActEdit::SeqText(i, t) => {
                                if let Some(s) = a.steps.get_mut(i) {
                                    s.text = t;
                                }
                            }
                            ActEdit::SeqMethod(i, m) => {
                                if let Some(s) = a.steps.get_mut(i) {
                                    s.method = m;
                                }
                            }
                            ActEdit::SeqPage(i, p) => {
                                if let Some(s) = a.steps.get_mut(i) {
                                    s.page = Some(p);
                                }
                            }
                            ActEdit::SeqSimplify(i) => {
                                if let Some(s) = a.steps.get_mut(i) {
                                    let mut f = crate::form::StepForm {
                                        choice: s.choice,
                                        ..Default::default()
                                    };
                                    match s.kept.take() {
                                        Some(sd_proto::Action::Command { argv, .. }) => {
                                            f.text = crate::form::join_command_line(&argv)
                                        }
                                        Some(sd_proto::Action::Http { method, url, .. }) => {
                                            f.method = method;
                                            f.text = url;
                                        }
                                        _ => {}
                                    }
                                    *s = f;
                                }
                            }
                            ActEdit::SeqRemove(_) | ActEdit::SeqUp(_) => {}
                            ActEdit::Argv(_) | ActEdit::Headers(_) | ActEdit::Body(_) => {}
                        }
                    }
                }
            }
            Message::Apply => return self.save_tile(),
            Message::ClearKey => {
                self.form = TileForm::default();
                return self.save_tile();
            }
            Message::TestAction => {
                if let Some(k) = self.selected {
                    self.outcome = None;
                    return ask(Q::TestAction { key: k }, Reply::Action);
                }
            }
            Message::PickImage => {
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .add_filter("Images", &["png", "jpg", "jpeg", "gif", "svg"])
                            .pick_file()
                            .await
                            .map(|f| f.path().to_path_buf())
                    },
                    Message::Picked,
                );
            }
            Message::RuleAdd => self.form.rules.push(RuleForm::default()),
            Message::RuleTest(s) => self.rule_test = s,
            Message::Rule(i, edit) => {
                let n = self.form.rules.len();
                if i >= n {
                    return Task::none();
                }
                let r = &mut self.form.rules[i];
                match edit {
                    RuleEdit::Cond(c) => r.cond = c,
                    RuleEdit::Pattern(v) => r.pattern = v,
                    RuleEdit::Min(v) => r.min = v,
                    RuleEdit::Max(v) => r.max = v,
                    RuleEdit::Bg(v) => r.bg = v,
                    RuleEdit::Fg(v) => r.fg = v,
                    RuleEdit::Text(v) => r.text = v,
                    RuleEdit::Tint(v) => r.tint = v,
                    RuleEdit::ClearIcon => r.icon = None,
                    RuleEdit::PickIcon => {
                        return Task::perform(
                            async {
                                rfd::AsyncFileDialog::new()
                                    .add_filter("Icons", &["svg", "png", "jpg", "jpeg", "gif"])
                                    .pick_file()
                                    .await
                                    .map(|f| f.path().to_path_buf())
                            },
                            move |p| Message::RuleIconPicked(i, p),
                        );
                    }
                    RuleEdit::Up if i > 0 => self.form.rules.swap(i, i - 1),
                    RuleEdit::Down if i + 1 < n => self.form.rules.swap(i, i + 1),
                    RuleEdit::Up | RuleEdit::Down => {}
                    RuleEdit::Remove => {
                        self.form.rules.remove(i);
                    }
                }
            }
            Message::RuleIconPicked(i, Some(path)) => match std::fs::read(&path) {
                Ok(bytes) => {
                    return ask(
                        Q::PutAsset {
                            data_b64: B64.encode(&bytes),
                        },
                        Reply::RuleIcon(i),
                    );
                }
                Err(e) => self.error = Some(format!("{}: {e}", path.display())),
            },
            Message::RuleIconPicked(_, None) => {}
            Message::BackupTokens(b) => self.backup_tokens = b,
            Message::ExportProfile(name) => {
                let file = format!("rustdeck-profile-{name}.zip");
                return Task::perform(
                    async move {
                        rfd::AsyncFileDialog::new()
                            .add_filter("rustdeck profile", &["zip"])
                            .set_file_name(file)
                            .save_file()
                            .await
                            .map(|f| f.path().to_path_buf())
                    },
                    move |p| Message::ExportProfileTo(name.clone(), p),
                );
            }
            Message::ExportProfileTo(name, Some(path)) => {
                return ask(Q::ExportProfile { name, path }, Reply::ProfileExported);
            }
            Message::ExportProfileTo(_, None) => {}
            Message::ImportProfilePick => {
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .add_filter("rustdeck profile", &["zip"])
                            .pick_file()
                            .await
                            .map(|f| f.path().to_path_buf())
                    },
                    Message::ImportProfileFrom,
                );
            }
            Message::ImportProfileFrom(Some(path)) => {
                return ask(
                    Q::ImportProfile {
                        path,
                        name: None,
                        replace: false,
                    },
                    Reply::ProfileImported,
                );
            }
            Message::ImportProfileFrom(None) => {}
            Message::BackupPick => {
                let name = sd_config::backup::default_file_name(
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0),
                );
                return Task::perform(
                    async move {
                        rfd::AsyncFileDialog::new()
                            .add_filter("rustdeck backup", &["zip"])
                            .set_file_name(name)
                            .save_file()
                            .await
                            .map(|f| f.path().to_path_buf())
                    },
                    Message::BackupTo,
                );
            }
            Message::BackupTo(Some(path)) => {
                self.notice = Some("writing backup…".into());
                return ask(
                    Q::Backup {
                        path,
                        include_tokens: self.backup_tokens,
                    },
                    Reply::BackupWritten,
                );
            }
            Message::RestorePick => {
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .add_filter("rustdeck backup", &["zip"])
                            .pick_file()
                            .await
                            .map(|f| f.path().to_path_buf())
                    },
                    Message::RestoreFrom,
                );
            }
            Message::RestoreFrom(Some(path)) => {
                return ask(Q::InspectBackup { path }, Reply::BackupInspected);
            }
            Message::BackupTo(None) | Message::RestoreFrom(None) => {}
            Message::RestoreConfirm => {
                if let Some(info) = self.restore_pending.take() {
                    self.notice = Some("restoring…".into());
                    return ask(Q::Restore { path: info.path }, Reply::Restored);
                }
            }
            Message::RestoreCancel => self.restore_pending = None,
            Message::Picked(Some(p)) => return self.import(p),
            Message::Picked(None) => {}
            Message::EditCrop => {
                if let (Some(key), Some(id)) = (self.selected, self.form.image.clone()) {
                    return ask(Q::GetAsset { id: id.clone() }, Reply::AssetForCrop(key, id));
                }
            }
            Message::CropChanged(c) => {
                if let Some(mut d) = self.crop.take() {
                    d.crop = c;
                    d.whole = false;
                    self.refresh_crop_preview(&mut d);
                    self.crop = Some(d);
                }
            }
            Message::CropWhole(w) => {
                if let Some(mut d) = self.crop.take() {
                    d.whole = w;
                    self.refresh_crop_preview(&mut d);
                    self.crop = Some(d);
                }
            }
            Message::CropReset => {
                if let Some(mut d) = self.crop.take() {
                    d.crop = SquareCrop::full(d.w, d.h).to_crop(d.w, d.h);
                    d.whole = false;
                    self.refresh_crop_preview(&mut d);
                    self.crop = Some(d);
                }
            }
            Message::CropDone => {
                if let Some(d) = self.crop.take() {
                    self.selected = Some(d.key);
                    self.form.kind = KindChoice::Visual;
                    self.form.image = Some(d.asset);
                    self.form.crop = (!d.whole).then_some(d.crop);
                    return self.save_tile();
                }
            }
            Message::CropCancel => self.crop = None,
            Message::TrimAccept => {
                if let Some(t) = self.trim.take() {
                    self.notice = Some("trimming GIF…".into());
                    let req = Q::PutAssetTrimmed {
                        data_b64: t.data_b64.clone(),
                        start: t.limit.suggested_start,
                        end: t.limit.suggested_end,
                    };
                    return ask(req, Reply::Uploaded(t.key, String::new()));
                }
            }
            Message::TrimCancel => {
                self.trim = None;
                self.notice = None;
            }
            Message::TokenLabel(s) => self.new_token_label = s,
            Message::TokenScopes(s) => self.new_token_scopes = s,
            Message::CreateToken => {
                let scopes = self
                    .new_token_scopes
                    .split([',', ' '])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect();
                return ask(
                    Q::CreateToken {
                        label: self.new_token_label.trim().to_string(),
                        scopes,
                    },
                    Reply::TokenCreated,
                );
            }
            Message::RevokeToken(l) => {
                return ask(Q::RevokeToken { label: l }, Reply::Saved("token revoked"))
            }
            Message::CopyToken => {
                if let Some(t) = &self.created_token {
                    return iced::clipboard::write(t.clone());
                }
            }
            Message::DismissToken => self.created_token = None,
            Message::SimId(id) => self.sim.id = Some(id),
            Message::SimTitle(s) => self.sim.title = s,
            Message::SimLines(s) => self.sim.lines = s,
            Message::SimUseProgress(b) => self.sim.use_progress = b,
            Message::SimProgress(p) => self.sim.progress = p,
            Message::SimBg(s) => self.sim.bg = s,
            Message::SimValue(s) => self.sim.value = s,
            Message::SimPush => {
                let Some(id) = self.sim.id.clone() else {
                    self.error = Some("pick a live tile id".into());
                    return Task::none();
                };
                let state = self.sim_state();
                return ask(Q::SimulatePush { id, state }, Reply::Saved("pushed"));
            }
            Message::Brightness(b) => self.brightness = b,
            Message::BrightnessRelease => {
                return ask(
                    Q::SetBrightness {
                        percent: self.brightness,
                    },
                    Reply::Saved("brightness saved"),
                )
            }
            Message::LanEnabled(b) => {
                if let Some(s) = &mut self.settings {
                    s.lan.enabled = b;
                }
            }
            Message::LanListen(l) => {
                if let Some(s) = &mut self.settings {
                    s.lan.listen = l;
                }
            }
            Message::LanAllow(a) => self.lan_allow = a,
            Message::IdleAfter(a) => self.idle_after = a,
            Message::IdleTo(p) => {
                if let Some(s) = &mut self.settings {
                    s.idle.dim_to = p;
                }
            }
            Message::SrcField(field, v) => {
                let f = &mut self.src_form;
                *match field {
                    SrcField::Tile => &mut f.tile,
                    SrcField::Url => &mut f.url,
                    SrcField::Value => &mut f.value,
                    SrcField::Header => &mut f.header,
                    SrcField::Line => &mut f.line,
                    SrcField::Max => &mut f.max,
                    SrcField::Time => &mut f.time,
                    SrcField::Date => &mut f.date,
                    SrcField::Path => &mut f.path,
                    SrcField::Title => &mut f.title,
                    SrcField::Every => &mut f.every,
                } = v;
            }
            Message::SrcKind(k) => self.src_form.choice = k,
            Message::SrcEdit(i) => {
                if let Some(src) = self.settings_saved.as_ref().and_then(|s| s.sources.get(i)) {
                    self.src_form = crate::form::SourceForm::from_source(src);
                }
            }
            Message::SrcAdd => {
                let Some(mut s) = self.settings_saved.clone() else {
                    return Task::none();
                };
                let src = match self.src_form.to_source() {
                    Ok(src) => src,
                    Err(e) => {
                        self.error = Some(e);
                        return Task::none();
                    }
                };
                match s.sources.iter_mut().find(|x| x.tile == src.tile) {
                    Some(old) => *old = src,
                    None => s.sources.push(src),
                }
                self.src_form = Default::default();
                return ask(Q::PutSettings { settings: s }, Reply::Saved("source saved"));
            }
            Message::SrcRemove(i) => {
                let Some(mut s) = self.settings_saved.clone() else {
                    return Task::none();
                };
                if i < s.sources.len() {
                    s.sources.remove(i);
                    return ask(
                        Q::PutSettings { settings: s },
                        Reply::Saved("source removed"),
                    );
                }
            }
            Message::StaleAfter(s) => self.form.stale_after = s,
            Message::SaveSettings => {
                if let Some(mut s) = self.settings.clone() {
                    s.lan.allow = self
                        .lan_allow
                        .split([',', ' '])
                        .map(str::trim)
                        .filter(|a| !a.is_empty())
                        .map(String::from)
                        .collect();
                    if let Err(e) = s.lan.allow_nets() {
                        self.error = Some(e);
                        return Task::none();
                    }
                    s.idle.dim_after_secs = match crate::form::parse_duration(&self.idle_after)
                        .and_then(|d| s.idle.with_after(d).map(|_| d))
                    {
                        Ok(d) => d,
                        Err(e) => {
                            self.error = Some(e);
                            return Task::none();
                        }
                    };
                    if let Some(saved) = &self.settings_saved {
                        s.sources = saved.sources.clone();
                    }
                    self.settings = Some(s.clone());
                    return ask(
                        Q::PutSettings { settings: s },
                        Reply::Saved("settings saved"),
                    );
                }
            }
            Message::SwitchProfile(n) => {
                return ask(
                    Q::SwitchProfile { name: n },
                    Reply::Saved("profile switched"),
                )
            }
            Message::NewProfile(s) => self.new_profile = s,
            Message::CreateProfile => match ProfileName::new(self.new_profile.trim()) {
                Ok(n) => {
                    self.new_profile.clear();
                    return ask(
                        Q::PutProfile {
                            profile: Profile::new(n),
                        },
                        Reply::Saved("profile created"),
                    );
                }
                Err(e) => self.error = Some(e.to_string()),
            },
            Message::DeleteProfile(n) => {
                return ask(
                    Q::DeleteProfile { name: n },
                    Reply::Saved("profile deleted"),
                )
            }
            Message::DismissError => self.error = None,
            Message::SelectDeck(d) => {
                if self.status.as_ref().and_then(|s| s.deck.as_deref()) == Some(d.id.as_str()) {
                    return Task::none();
                }
                crate::ipc::set_deck(Some(d.id));
                // Everything shown belongs to the old deck.
                self.selected = None;
                self.form = TileForm::default();
                self.previews.clear();
                self.frame_counts.clear();
                self.anims.clear();
                self.picker = None;
                self.crop = None;
                self.trim = None;
                self.notice = None;
                return self.reload_all();
            }
            Message::DeckName(id, name) => {
                self.deck_names.insert(id, name);
            }
            Message::SaveDeckName(id) => {
                let name = self
                    .deck_names
                    .get(&id)
                    .map(|n| n.trim().to_string())
                    .filter(|n| !n.is_empty());
                return ask(
                    Q::RenameDeck { deck: id, name },
                    Reply::Saved("deck name saved"),
                );
            }
            Message::ForgetDeck(id) => {
                if crate::ipc::deck().as_deref() == Some(id.as_str()) {
                    crate::ipc::set_deck(None);
                }
                self.deck_names.remove(&id);
                return ask(Q::ForgetDeck { deck: id }, Reply::Saved("deck forgotten"));
            }
            Message::OpenPicker(t) => {
                let current = self.color_field(t);
                let mut p = Picker::new(t, &current);
                p.before = self.picker_preview(t, p.color);
                p.after = p.before.clone();
                p.note = self.picker_note(t);
                self.picker = Some(p);
                let fetch: Vec<_> = self
                    .picker_asset_ids(t)
                    .into_iter()
                    .filter(|id| !self.picker_assets.contains_key(id))
                    .map(|id| ask(Q::GetAsset { id: id.clone() }, Reply::AssetForPicker(id)))
                    .collect();
                return Task::batch(fetch);
            }
            Message::Picker(m) => {
                let Some(mut p) = self.picker.take() else {
                    return Task::none();
                };
                match p.update(m) {
                    picker::Outcome::Changed => {
                        p.after = self.picker_preview(p.target, p.color);
                        self.picker = Some(p);
                    }
                    picker::Outcome::Same => self.picker = Some(p),
                    picker::Outcome::Cancel => {}
                    picker::Outcome::Apply(c) => {
                        let hex = c.map(|c| c.to_string()).unwrap_or_default();
                        return self.update(color_message(p.target, hex));
                    }
                }
            }
        }
        Task::none()
    }

    fn on_reply(&mut self, kind: Reply, result: Result<R, String>) -> Task<Message> {
        let r = match result {
            Ok(r) => r,
            Err(e) => {
                // Polling errors just mean "daemon down"; show them in the status bar.
                if matches!(kind, Reply::Status) {
                    self.status = None;
                }
                if !matches!(kind, Reply::Status | Reply::Previews) || self.error.is_none() {
                    self.error = Some(e);
                }
                self.notice = None;
                return Task::none();
            }
        };
        match (kind, r) {
            (Reply::Status, R::Status { status }) => {
                let reconnected = self.status.is_none();
                self.status = Some(status);
                if reconnected {
                    self.error = None;
                    return self.reload_all();
                }
            }
            (Reply::Profile, R::Profile { profile }) => {
                self.brightness = profile.brightness;
                self.profile_cooldown = profile.cooldown_ms.to_string();
                self.profile_long_press = profile.long_press_ms.to_string();
                self.profile = Some(profile);
                if self.crop.is_none() {
                    self.load_form();
                }
                if let Some(t) = self.hooks.picker.take() {
                    return self.update(Message::OpenPicker(t));
                }
            }
            (Reply::Previews, R::Previews { keys, frame_counts }) => {
                self.previews.resize(keys.len(), (None, None));
                let mut fetch = Vec::new();
                for (i, (slot, k)) in self.previews.iter_mut().zip(keys).enumerate() {
                    let key = i as u8;
                    let count = frame_counts.get(i).copied().unwrap_or(0);
                    let was = self.frame_counts.get(i).copied().unwrap_or(0);
                    let changed = slot.0 != k || count != was;
                    if slot.0 != k {
                        slot.1 = k
                            .as_ref()
                            .and_then(|b| B64.decode(b).ok())
                            .map(img::Handle::from_bytes);
                        slot.0 = k;
                    }
                    if count > 1 {
                        if changed || !self.anims.contains_key(&key) {
                            fetch.push(key);
                        }
                    } else {
                        self.anims.remove(&key);
                    }
                }
                self.frame_counts = frame_counts;
                return Task::batch(
                    fetch
                        .into_iter()
                        .map(|key| ask(Q::KeyFrames { key }, Reply::KeyFrames)),
                );
            }
            (Reply::KeyFrames, R::KeyFrames { key, frames }) => {
                let frames = frames
                    .into_iter()
                    .filter_map(|f| {
                        // Raw RGBA, not PNG bytes: iced decodes encoded images
                        // lazily and drops ones not drawn in the last frame, so
                        // a PNG per animation frame would never get shown.
                        let png = B64.decode(f.png_b64).ok()?;
                        let rgba = image::load_from_memory(&png).ok()?.into_rgba8();
                        let (w, h) = rgba.dimensions();
                        Some((
                            img::Handle::from_rgba(w, h, rgba.into_raw()),
                            Duration::from_millis(u64::from(f.delay_ms)),
                        ))
                    })
                    .collect();
                match Anim::new(frames) {
                    Some(a) => {
                        self.anims.insert(key, a);
                    }
                    None => {
                        self.anims.remove(&key);
                    }
                }
            }
            (Reply::Tokens, R::Tokens { tokens }) => self.tokens = tokens,
            (Reply::Settings, R::Settings { settings }) => {
                self.lan_allow = settings.lan.allow.join(", ");
                self.idle_after = settings
                    .idle
                    .dim_after_secs
                    .map(crate::form::format_duration)
                    .unwrap_or_default();
                // Keep unsaved LAN / idle edits only if nothing else changed them.
                self.settings_saved = Some(settings.clone());
                self.settings = Some(settings);
            }
            (Reply::Profiles, R::Profiles { names, .. }) => self.profiles = names,
            (Reply::Saved(what), R::Ok) => {
                self.notice = Some(what.to_string());
                self.error = None;
                let reload = self.reload_all();
                if let Some(next) = self.after_save.take() {
                    let go = self.update(*next);
                    return Task::batch([reload, go]);
                }
                return reload;
            }
            (Reply::Uploaded(key, _), R::Asset { id }) => {
                self.notice = None;
                return ask(Q::GetAsset { id: id.clone() }, Reply::AssetForCrop(key, id));
            }
            (Reply::Uploaded(key, data_b64), R::GifOverLimit { limit }) => {
                self.notice = None;
                let (b64, start, end) =
                    (data_b64.clone(), limit.suggested_start, limit.suggested_end);
                self.trim = Some(TrimPrompt {
                    key,
                    data_b64,
                    limit,
                    preview: None,
                });
                return Task::perform(loop_preview(b64, start, end), Message::TrimPreview);
            }
            (Reply::AssetForCrop(key, id), R::AssetData { data_b64 }) => match B64.decode(data_b64)
            {
                Ok(b) => self.open_crop(key, id, b),
                Err(e) => self.error = Some(e.to_string()),
            },
            (Reply::TokenCreated, R::TokenCreated { token, .. }) => {
                self.created_token = Some(token);
                self.new_token_label.clear();
                self.new_token_scopes.clear();
                return ask(Q::ListTokens, Reply::Tokens);
            }
            (Reply::Action, R::ActionResult { outcome }) => self.outcome = Some(outcome),
            (Reply::AssetForPicker(id), R::AssetData { data_b64 }) => {
                if let Some(d) = B64
                    .decode(data_b64)
                    .ok()
                    .and_then(|b| sd_render::decode(&b).ok())
                {
                    self.picker_assets.insert(id, d);
                    if let Some(mut p) = self.picker.take() {
                        p.before = self.picker_preview(
                            p.target,
                            Color::parse(self.color_field(p.target).trim()),
                        );
                        p.after = self.picker_preview(p.target, p.color);
                        p.note = self.picker_note(p.target);
                        self.picker = Some(p);
                    }
                }
            }
            (Reply::RuleIcon(i), R::Asset { id }) => {
                if let Some(r) = self.form.rules.get_mut(i) {
                    r.icon = Some(id);
                }
            }
            (Reply::ToggleImage, R::Asset { id }) => self.form.toggle_image = Some(id),
            (Reply::ToggleImage, R::GifOverLimit { .. }) => {
                self.error = Some("that GIF is too big (300 frames / 4 MB)".into());
            }
            (Reply::LiveIcon, R::Asset { id }) => {
                self.form.image = Some(id);
            }
            (Reply::LiveIcon, R::GifOverLimit { .. }) => {
                self.error = Some("that GIF is too big for an icon (300 frames / 4 MB)".into());
            }
            (Reply::Live, R::Live { tiles }) => self.live_list = tiles,
            (Reply::IconFor(t), R::Asset { id }) => match t {
                IconTarget::Image => {
                    self.form.image = Some(id);
                    self.form.fit = Fit::Contain;
                    self.form.crop = None;
                }
                IconTarget::Resting => self.form.image = Some(id),
                IconTarget::Toggle => self.form.toggle_image = Some(id),
                IconTarget::Rule(i) => {
                    if let Some(r) = self.form.rules.get_mut(i) {
                        r.icon = Some(id);
                    }
                }
            },
            (Reply::RuleIcon(_), R::GifOverLimit { .. }) => {
                self.error = Some("that GIF is too big for an icon (300 frames / 4 MB)".into());
            }
            (Reply::ProfileExported, R::BackupInfo { info }) => {
                self.notice = Some(format!(
                    "Exported to {} ({} image(s)). Import it with Settings → Profiles → Import… on any rustdeck.",
                    info.path.display(),
                    info.assets
                ));
            }
            (Reply::ProfileImported, R::Imported { name }) => {
                self.notice = Some(format!("Imported as profile {name}."));
                return ask(Q::ListProfiles, Reply::Profiles);
            }
            (Reply::BackupWritten, R::BackupInfo { info }) => {
                self.notice = Some(format!(
                    "Backed up to {} ({} profile(s), {} image(s)).",
                    info.path.display(),
                    info.profiles.len(),
                    info.assets
                ));
            }
            (Reply::BackupInspected, R::BackupInfo { info }) => self.restore_pending = Some(info),
            (Reply::Restored, R::Restored { safety_backup, .. }) => {
                self.notice = Some(format!(
                    "Restored. What was here before is saved in {}.",
                    safety_backup.display()
                ));
                self.error = None;
                self.anims.clear();
                return self.reload_all();
            }
            (k, r) => self.error = Some(format!("unexpected reply to {k:?}: {r:?}")),
        }
        Task::none()
    }

    // ---------- view ----------

    pub fn view(&self) -> Element<'_, Message> {
        let mut tabs = row![
            tab_button("Keys", Tab::Keys, self.tab),
            tab_button("Live tiles", Tab::Live, self.tab),
            tab_button("Tokens", Tab::Tokens, self.tab),
            tab_button("Settings", Tab::Settings, self.tab),
            space::horizontal(),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        if let Some(s) = self.status.as_ref().filter(|s| s.decks.len() > 1) {
            let choices: Vec<DeckChoice> = s
                .decks
                .iter()
                .map(|d| DeckChoice {
                    id: d.id.clone(),
                    label: if d.connected {
                        d.label()
                    } else {
                        format!("{} (unplugged)", d.label())
                    },
                })
                .collect();
            let current = choices
                .iter()
                .find(|c| Some(c.id.as_str()) == s.deck.as_deref())
                .cloned();
            tabs = tabs.push(text("Deck").size(13)).push(
                pick_list(choices, current, Message::SelectDeck)
                    .text_size(13)
                    .width(Length::Fixed(300.0)),
            );
        }
        let tabs = tabs.push(text(self.status_line()).size(13));
        let body: Element<_> = if self.icons_for.is_some() {
            self.view_icons()
        } else if let Some(next) = &self.leaving {
            let key = self.selected.map(|k| k.to_string()).unwrap_or_default();
            let (doing, go) = match next.as_ref() {
                Message::CloseRequested(_) => ("quit".to_string(), "quit"),
                Message::SelectKey(k) | Message::DropOn(_, Some(k)) => {
                    (format!("go to key {k}"), "switch")
                }
                Message::SelectDeck(d) => (format!("switch to {}", d.label), "switch"),
                Message::SwitchProfile(n) => (format!("switch to profile {n}"), "switch"),
                _ => ("carry on".to_string(), "continue"),
            };
            container(
                column![
                    text("Unsaved changes").size(18),
                    text(format!(
                        "Key {key} has changes you haven't applied. If you {doing} now, they're lost."
                    )),
                    row![
                        button(text(format!("Apply and {go}"))).on_press(Message::ApplyAndGo),
                        button("Discard changes")
                            .on_press(Message::DiscardAndGo)
                            .style(button::danger),
                        button("Keep editing")
                            .on_press(Message::KeepEditing)
                            .style(button::secondary),
                    ]
                    .spacing(8),
                ]
                .spacing(14),
            )
            .padding(20)
            .style(container::rounded_box)
            .into()
        } else if let Some(p) = &self.picker {
            p.view(Message::Picker)
        } else if let Some(d) = &self.crop {
            self.view_crop(d)
        } else if let Some(t) = &self.trim {
            self.view_trim(t)
        } else {
            match self.tab {
                Tab::Keys => match &self.placing {
                    None => self.view_keys(),
                    Some(id) => column![
                        container(
                            row![
                                text(format!("Click an empty key to show {id} on it.")).size(14),
                                space::horizontal(),
                                button("Cancel")
                                    .on_press(Message::CancelPlace)
                                    .style(button::secondary),
                            ]
                            .align_y(Alignment::Center),
                        )
                        .padding(8)
                        .style(container::rounded_box)
                        .width(Length::Fill),
                        self.view_keys(),
                    ]
                    .spacing(8)
                    .into(),
                },
                Tab::Live => self.view_live(),
                // Long pages: scroll rather than cut off what's below the window.
                Tab::Tokens => scrollable(self.view_tokens()).height(Length::Fill).into(),
                Tab::Settings => scrollable(self.view_settings()).height(Length::Fill).into(),
            }
        };
        // Messages sit in a bar at the bottom so they never push the page down.
        let bar: Element<_> = if let Some(e) = &self.error {
            container(
                row![
                    text(e.clone()).size(14),
                    space::horizontal(),
                    button("×").on_press(Message::DismissError)
                ]
                .align_y(Alignment::Center),
            )
            .padding(8)
            .style(container::danger)
            .width(Length::Fill)
            .into()
        } else if let Some(n) = &self.notice {
            container(text(n.clone()).size(13))
                .padding([4, 8])
                .style(container::rounded_box)
                .width(Length::Fill)
                .into()
        } else {
            space::vertical().height(0).into()
        };
        column![tabs, container(body).height(Length::Fill), bar]
            .spacing(10)
            .padding(12)
            .into()
    }

    fn status_line(&self) -> String {
        match &self.status {
            None => "daemon not reachable — start streamdeckd".into(),
            Some(s) => {
                let dev = match &s.device {
                    Some(d) => format!("{} connected", d.model),
                    None => "no deck connected".into(),
                };
                let lan = s.lan_listen.clone().unwrap_or_else(|| "LAN off".into());
                format!("profile {} · {dev} · {lan}", s.active_profile)
            }
        }
    }

    fn view_keys(&self) -> Element<'_, Message> {
        let (rows, cols) = self
            .status
            .as_ref()
            .map(|s| (s.rows, s.cols))
            .unwrap_or((3, 5));
        let mut grid = column![].spacing(8);
        for r in 0..rows {
            let mut line = row![].spacing(8);
            for c in 0..cols {
                let k = r * cols + c;
                let face: Element<_> = match self.preview_handle(k) {
                    Some(h) => img(h)
                        .width(KEY_PX)
                        .height(KEY_PX)
                        .filter_method(img::FilterMethod::Nearest)
                        .into(),
                    None => container(text(k.to_string()))
                        .width(KEY_PX)
                        .height(KEY_PX)
                        .center(KEY_PX)
                        .into(),
                };
                let selected = self.selected == Some(k);
                let moving = self.key_drag;
                // A file dragged over it, or a key dragged onto it.
                let target = self.drag == Some(Some(k))
                    || moving.is_some_and(|(from, over)| over == k && from != k);
                let dragged = moving.is_some_and(|(from, over)| from == k && over != k);
                let b = mouse_area(container(face).padding(3).style(move |t: &Theme| {
                    let p = t.extended_palette();
                    let bg = if target {
                        p.success.base.color
                    } else if dragged {
                        p.primary.weak.color
                    } else if selected {
                        p.primary.base.color
                    } else {
                        p.secondary.base.color
                    };
                    container::Style::default()
                        .background(bg)
                        .border(iced::border::rounded(2))
                }))
                .on_press(Message::KeyDown(k))
                .on_release(Message::KeyUp(k))
                .on_enter(Message::KeyHover(k))
                .interaction(if self.key_drag.is_some_and(|(f, o)| f != o) {
                    iced::mouse::Interaction::Grabbing
                } else {
                    iced::mouse::Interaction::Pointer
                });
                line = line.push(container(b).id(drop::key_id(k)));
            }
            grid = grid.push(line);
        }
        let hint: Element<_> = if let Some(p) = &self.pending_drop {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            container(
                row![
                    text(format!("Click the key to put {name} on")).size(14),
                    space::horizontal(),
                    button("Cancel").on_press(Message::CancelDrop),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding(8)
            .style(container::bordered_box)
            .width(Length::Fixed(f32::from(cols) * (KEY_PX + 14.0)))
            .into()
        } else {
            let t = match self.drag {
                Some(Some(k)) => format!("Release to put the image on key {k}."),
                Some(None) if drop::cursor_supported() => "Drag onto the key it goes on.".into(),
                Some(None) => "Drop it, then click the key it goes on.".into(),
                None => match self.key_drag {
                    Some((from, over)) if from != over => {
                        if self.profile.as_ref().is_some_and(|p| p.tile(over).is_some()) {
                            format!("Release to swap keys {from} and {over}.")
                        } else {
                            format!("Release to move key {from} to {over}.")
                        }
                    }
                    _ => "Click a key to edit it; drag it onto another key to move it (onto a used key: swap). Drop an image file onto a key to put it there.".into(),
                },
            };
            text(t)
                .size(12)
                .width(Length::Fixed(f32::from(cols) * (KEY_PX + 14.0)))
                .into()
        };
        let profile_press = self.profile.as_ref().map(|p| p.press_feedback);
        let grid = mouse_area(grid)
            .on_exit(Message::GridLeft)
            .on_release(Message::GridLeft);
        let left = column![
            text("Device").size(18),
            grid,
            hint,
            labeled(
                "While pressed",
                pick_list(PressFeedback::ALL, profile_press, Message::ProfilePress).into(),
            ),
            text("How every key looks while held, unless a key overrides it.").size(12),
            labeled(
                "Cooldown",
                row![
                    text_input("250", &self.profile_cooldown)
                        .on_input(Message::ProfileCooldown)
                        .on_submit(Message::ProfileCooldownSave)
                        .width(80),
                    text("ms"),
                    button("Save").on_press(Message::ProfileCooldownSave),
                ]
                .spacing(6)
                .align_y(Alignment::Center)
                .into(),
            ),
            text("After a key's action runs, pressing it again within this time does nothing, so a script can't be fired in a burst. Keys can override it.").size(12).width(480),
            labeled(
                "Long press",
                row![
                    text_input("500", &self.profile_long_press)
                        .on_input(Message::ProfileLongPress)
                        .on_submit(Message::ProfileLongPressSave)
                        .width(80),
                    text("ms"),
                    button("Save").on_press(Message::ProfileLongPressSave),
                ]
                .spacing(6)
                .align_y(Alignment::Center)
                .into(),
            ),
            text("How long a key with a long-press action must be held. Such keys run their normal action on release instead of on press.").size(12).width(480),
        ]
        .spacing(10)
        .width(Length::Shrink);
        row![left, scrollable(self.view_inspector()).width(Length::Fill)]
            .spacing(20)
            .into()
    }

    fn view_inspector(&self) -> Element<'_, Message> {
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
                    ],
                ));
            }
            KindChoice::Live => {
                let seen = self
                    .live_list
                    .iter()
                    .find(|t| t.id.as_str() == f.live_id.trim());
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
                if !incoming.is_empty() {
                    id_row = id_row.push(
                        pick_list(incoming, None::<String>, Message::LiveId)
                            .placeholder("incoming…")
                            .width(150),
                    );
                }
                c = c.push(section(
                    "Data",
                    Some(
                        "Machines push state to this id with a token (see Live tiles → Incoming).",
                    ),
                    column![
                        labeled("Tile id", id_row.into()),
                        text(match seen.and_then(|t| t.last.as_ref()) {
                            Some(p) => format!("Last push: {}", describe_push(p)),
                            None => "Nothing pushed to this id yet.".into(),
                        })
                        .size(13),
                        text(
                            self.settings
                                .iter()
                                .flat_map(|s| &s.sources)
                                .find(|s| s.tile.as_str() == f.live_id.trim())
                                .map(|s| format!(
                                    "Fed by a built-in source ({}); change it under Settings → Sources.",
                                    s.summary()
                                ))
                                .unwrap_or_default()
                        )
                        .size(13),
                        labeled(
                            "Grey out after",
                            row![
                                text_input("never", &f.stale_after)
                                    .on_input(Message::StaleAfter)
                                    .width(90),
                                text("without a push, e.g. 10m or 2h").size(12),
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center)
                            .into(),
                        ),
                    ],
                ));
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
    fn view_preview(&self, key: u8, unsaved: bool) -> Element<'_, Message> {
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
    fn rule_verdict(&self) -> String {
        if self.rule_test.trim().is_empty() {
            return "Empty: the resting look, as before the first push.".into();
        }
        match self.form.live_rules() {
            Err(e) => e,
            Ok(built) => {
                let v = parse_value(&self.rule_test);
                match sd_proto::rules::first_match(&built, v.as_ref()) {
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
    fn draft_handle(&self) -> Option<img::Handle> {
        let stamp = format!(
            "{:?}|{}|{}",
            self.form,
            self.rule_test,
            self.picker_assets.len()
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
    fn view_toggle(&self) -> Element<'_, Message> {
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
    fn view_action(&self, slot: Slot, title: &'static str) -> Element<'_, Message> {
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
            ActionChoice::Open => {
                c = c
                    .push(labeled(
                        "Open",
                        text_input("https://… or a file path", &a.target)
                            .on_input(m(ActEdit::Target))
                            .into(),
                    ))
                    .push(
                        text(
                            "Opened with this computer's default app for it, as the daemon's user.",
                        )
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

    fn view_crop<'a>(&'a self, d: &'a CropDialog) -> Element<'a, Message> {
        let cropper =
            CropBox::new(d.handle.clone(), d.w, d.h, d.crop, Message::CropChanged).size(420.0);
        let preview = column![
            text("Key preview").size(14),
            img(d.preview.clone())
                .width(144)
                .height(144)
                .filter_method(img::FilterMethod::Nearest),
            labeled(
                "Fit",
                pick_list(Fit::ALL, Some(self.form.fit), Message::Fit).into()
            ),
            checkbox(d.whole)
                .label("Use the whole image (no crop)")
                .on_toggle(Message::CropWhole),
            button("Reset crop").on_press(Message::CropReset),
            text(if d.animated {
                "Animated GIF: the preview plays it with this crop, which applies to every frame. The box shows the first frame."
            } else {
                ""
            })
            .width(Length::Fixed(200.0))
            .size(12),
        ]
        .spacing(10);
        column![
            text(format!("Crop image for key {}", d.key)).size(18),
            text("Drag to pan, scroll to zoom.").size(12),
            row![cropper, preview].spacing(20),
            row![
                button("Use")
                    .on_press(Message::CropDone)
                    .style(button::primary),
                button("Cancel").on_press(Message::CropCancel)
            ]
            .spacing(8),
        ]
        .spacing(10)
        .into()
    }

    fn view_rules(&self) -> Element<'_, Message> {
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
                text("When value"),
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
            Some("Tried in order against the pushed value (or the title if there's none); the first match changes the look. Empty fields keep the resting look and what was pushed. Try one with \"Preview a value\" above."),
            c,
        )
    }

    fn view_trim<'a>(&'a self, t: &'a TrimPrompt) -> Element<'a, Message> {
        let l = &t.limit;
        let n = l.suggested_end - l.suggested_start;
        column![
            text("This GIF is too big for a key").size(18),
            text(format!(
                "It has {} frames and is {:.1} MB. Keys take at most {} frames and {} MB, the same limits as Elgato's software.",
                l.frames,
                l.bytes as f64 / 1048576.0,
                l.max_frames,
                l.max_bytes / 1048576
            )),
            text(format!(
                "Suggested loop: frames {}–{} ({} frames). The jump from the last frame back to the first is {:.0}% seamless. It will also be shrunk to fit 144 px.",
                l.suggested_start,
                l.suggested_end - 1,
                n,
                l.similarity * 100.0
            )),
            self.view_trim_preview(t),
            row![button("Trim to this loop").on_press(Message::TrimAccept).style(button::primary), button("Cancel").on_press(Message::TrimCancel)].spacing(8),
        ]
        .spacing(12)
        .max_width(640)
        .into()
    }

    fn view_trim_preview<'a>(&'a self, t: &'a TrimPrompt) -> Element<'a, Message> {
        let Some(a) = &t.preview else {
            return text("Preparing a preview of the loop…").size(12).into();
        };
        let px = TRIM_PREVIEW_PX as f32;
        let still = |h: &img::Handle| img(h.clone()).width(px * 0.66).height(px * 0.66);
        row![
            column![
                img(a.frame(self.clock.elapsed()).clone())
                    .width(px)
                    .height(px),
                text(format!(
                    "The loop, playing ({:.1} s)",
                    a.total().as_secs_f32()
                ))
                .size(12),
            ]
            .spacing(4),
            column![
                row![still(a.last()), text("→").size(20), still(a.first())]
                    .spacing(6)
                    .align_y(Alignment::Center),
                text("The seam: last frame, then back to the first.").size(12),
            ]
            .spacing(4),
        ]
        .spacing(24)
        .align_y(Alignment::Center)
        .into()
    }

    fn view_icons(&self) -> Element<'_, Message> {
        let grid = iced::widget::Row::with_children(self.icon_previews.iter().map(|(name, h)| {
            button(
                column![img(h.clone()).width(40).height(40), text(*name).size(11),]
                    .spacing(4)
                    .align_x(Alignment::Center),
            )
            .width(86)
            .on_press(Message::IconChosen(name))
            .style(button::text)
            .into()
        }))
        .spacing(8)
        .wrap()
        .vertical_spacing(8);
        column![
            text("Icon library").size(18),
            text("Simple shapes on a transparent background: a tint fills them with its colour, and a background shows around them. Picking one adds it like any other image.").size(12),
            scrollable(container(grid).max_width(900)).height(Length::Fill),
            button("Cancel").on_press(Message::CloseIcons).style(button::secondary),
        ]
        .spacing(10)
        .into()
    }

    fn view_live(&self) -> Element<'_, Message> {
        let ids: Vec<TileId> = self
            .profile
            .as_ref()
            .map(|p| p.live_ids().map(|(id, _)| id.clone()).collect())
            .unwrap_or_default();
        let list = if self.live_list.is_empty() {
            column![text("Nothing has been pushed since the daemon started, and no key shows a live tile. Create a token on the Tokens tab and push from another machine (see below); the ids it sends show up here, ready to put on a key.").size(13).width(700)]
        } else {
            self.live_list.iter().fold(column![].spacing(6), |c, t| {
                let last = match &t.last {
                    Some(p) => describe_push(p),
                    None => "waiting for its first push".into(),
                };
                let place: Element<_> = if t.keys.is_empty() {
                    button(text("Put on key…").size(13))
                        .on_press(Message::PlaceLive(t.id.clone()))
                        .into()
                } else {
                    text(
                        t.keys
                            .iter()
                            .map(|k| {
                                if self.status.as_ref().is_some_and(|s| s.decks.len() > 1) {
                                    format!("{} key {}", k.deck, k.key)
                                } else {
                                    format!("key {}", k.key)
                                }
                            })
                            .collect::<Vec<_>>()
                            .join(", "),
                    )
                    .size(13)
                    .into()
                };
                c.push(
                    row![
                        text(t.id.to_string())
                            .font(iced::Font::MONOSPACE)
                            .width(220),
                        text(last).size(13).width(Length::Fill),
                        place,
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
            })
        };
        let list = column![
            text("Incoming").size(16),
            text("Every live tile id the daemon has been sent or shows: when it last arrived and which token sent it. Ids not on a key yet can be put on one.").size(12),
            list,
        ]
        .spacing(8);
        let s = &self.sim;
        column![
            text("Live tiles").size(18),
            list,
            text("Simulate a push (as if another machine sent it)").size(16),
            labeled("Tile", pick_list(ids, s.id.clone(), Message::SimId).placeholder("choose…").into()),
            labeled("Title", text_input("NAS", &s.title).on_input(Message::SimTitle).into()),
            labeled("Lines", text_input("1.2 TB free | RAID ok", &s.lines).on_input(Message::SimLines).into()),
            labeled(
                "Progress",
                row![
                    checkbox(s.use_progress).on_toggle(Message::SimUseProgress),
                    slider(0.0..=1.0, s.progress, Message::SimProgress).step(0.01_f32).width(200),
                    text(format!("{:.0}%", s.progress * 100.0))
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .into()
            ),
            labeled("Background", picker::field("#102040", &s.bg, 100.0, Message::SimBg, Message::OpenPicker(ColorTarget::SimBg))),
            labeled("Value", text_input("(none) e.g. 87 or degraded", &s.value).on_input(Message::SimValue).width(220).into()),
            button("Push").on_press(Message::SimPush).style(button::primary),
            text("From another machine: streamdeck-cli push-tile <id> --url http://<this-host>:20520 --token sd1_… --title …").size(12).font(iced::Font::MONOSPACE),
        ]
        .spacing(10)
        .max_width(760)
        .into()
    }

    fn view_tokens(&self) -> Element<'_, Message> {
        let mut c = column![text("LAN API tokens").size(18), text("Tokens can only push tile state, never run actions or change config. Only a hash is stored.").size(12)].spacing(10);
        if let Some(t) = &self.created_token {
            c = c.push(
                container(
                    column![
                        text("New token. Copy it now; it won't be shown again.").size(14),
                        text(t.clone()).font(iced::Font::MONOSPACE),
                        text(match self.status.as_ref().and_then(|s| s.lan_listen.as_deref()) {
                            Some(l) => match sd_client::reach_url(l) {
                                Some(url) => format!("Other machines push to {url} with it (for herdr: its \"rustdeck: connect\" action asks for both)."),
                                None => "The LAN API only listens on this machine: widen \"Listen on\" under Settings for other machines.".into(),
                            },
                            None => "The LAN API is off: turn it on under Settings.".into(),
                        })
                        .size(12),
                        row![
                            button("Copy").on_press(Message::CopyToken),
                            button("Done").on_press(Message::DismissToken)
                        ]
                        .spacing(8)
                    ]
                    .spacing(6),
                )
                .padding(10)
                .style(container::bordered_box),
            );
        }
        for t in &self.tokens {
            let used = t
                .last_used
                .map(|u| format!("last used {}", ago(u)))
                .unwrap_or_else(|| "never used".into());
            c = c.push(
                row![
                    text(t.label.clone()).width(180),
                    text(t.scopes.join(", "))
                        .width(220)
                        .font(iced::Font::MONOSPACE),
                    text(used).size(12).width(160),
                    button("Revoke")
                        .on_press(Message::RevokeToken(t.label.clone()))
                        .style(button::danger)
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            );
        }
        if self.tokens.is_empty() {
            c = c.push(text("No tokens yet.").size(13));
        }
        c.push(text("Create").size(16))
            .push(labeled(
                "Label",
                text_input("nas-backup", &self.new_token_label)
                    .on_input(Message::TokenLabel)
                    .width(220)
                    .into(),
            ))
            .push(labeled(
                "Scopes",
                text_input("nas.*, backup.status", &self.new_token_scopes)
                    .on_input(Message::TokenScopes)
                    .width(320)
                    .into(),
            ))
            .push(
                button("Create token")
                    .on_press(Message::CreateToken)
                    .style(button::primary),
            )
            .max_width(820)
            .into()
    }

    fn view_settings(&self) -> Element<'_, Message> {
        let mut c = column![
            text("Brightness").size(18),
            row![
                slider(0..=100, self.brightness, Message::Brightness)
                    .on_release(Message::BrightnessRelease)
                    .width(300),
                text(format!("{}%", self.brightness))
            ]
            .spacing(10),
            text("Saved in the active profile and restored when the deck reconnects.").size(12),
        ]
        .spacing(10);
        if let Some(st) = self.status.as_ref().filter(|s| !s.decks.is_empty()) {
            c = c.push(text("Decks").size(18)).push(
                text("Each deck shows its own profile, remembered by its hardware id. With more than one, pick the deck to edit at the top.").size(12),
            );
            for d in &st.decks {
                let name = self
                    .deck_names
                    .get(&d.id)
                    .cloned()
                    .unwrap_or_else(|| d.name.clone().unwrap_or_default());
                let id = d.id.clone();
                let mut r = row![
                    text(format!(
                        "{} · {}",
                        d.model,
                        if d.connected { "attached" } else { "unplugged" }
                    ))
                    .width(230),
                    text_input("name, e.g. Left", &name)
                        .on_input({
                            let id = id.clone();
                            move |v| Message::DeckName(id.clone(), v)
                        })
                        .on_submit(Message::SaveDeckName(id.clone()))
                        .width(160),
                    button("Save name").on_press(Message::SaveDeckName(id.clone())),
                    text(format!("profile {}", d.profile)).size(13).width(150),
                ]
                .spacing(8)
                .align_y(Alignment::Center);
                if !d.connected {
                    r = r.push(
                        button("Forget")
                            .on_press(Message::ForgetDeck(id.clone()))
                            .style(button::danger),
                    );
                }
                c = c.push(r).push(text(format!("id {}", d.id)).size(11));
            }
        }
        c = c.push(text("LAN API").size(18));
        if let Some(s) = &self.settings {
            let wide = s
                .lan
                .listen
                .parse::<std::net::SocketAddr>()
                .map(|a| !a.ip().is_loopback())
                .unwrap_or(false);
            c = c
                .push(
                    toggler(s.lan.enabled)
                        .label("Enabled")
                        .on_toggle(Message::LanEnabled),
                )
                .push(labeled(
                    "Listen on",
                    text_input("127.0.0.1:20520", &s.lan.listen)
                        .on_input(Message::LanListen)
                        .width(220)
                        .into(),
                ))
                .push(labeled(
                    "Allow from",
                    text_input("anyone (e.g. 192.0.2.45, 192.0.2.0/24)", &self.lan_allow)
                        .on_input(Message::LanAllow)
                        .width(340)
                        .into(),
                ))
                .push(text("Addresses or ranges that may call the API, checked before the token. Empty: anyone who can reach it. This machine always may.").size(12));
            if wide {
                c = c.push(
                    text("⚠ Not loopback: other machines can reach the API. It's plain HTTP; tokens limit it to pushing tile state.").size(13),
                );
            }
            c = c.push(button("Save LAN settings").on_press(Message::SaveSettings));
        }
        if let Some(s) = &self.settings {
            c = c
                .push(text("Idle").size(18))
                .push(labeled(
                    "Dim after",
                    row![
                        text_input("never", &self.idle_after)
                            .on_input(Message::IdleAfter)
                            .on_submit(Message::SaveSettings)
                            .width(90),
                        text("to").size(13),
                        slider(0..=100, s.idle.dim_to, Message::IdleTo).width(140),
                        text(format!("{}%", s.idle.dim_to)).size(13),
                        button("Save").on_press(Message::SaveSettings),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into(),
                ))
                .push(text("e.g. 5m or 1h; empty = never. After this long without a key press every deck dims; the next press only wakes it. Live pushes don't wake it.").size(12));
        }
        if let Some(s) = &self.settings_saved {
            c = c.push(self.view_sources(s));
        }
        c = c.push(text("Backup").size(18)).push(
            text("One zip with the settings, every profile, the images they use and (optionally) the token hashes.").size(12),
        );
        match &self.restore_pending {
            None => {
                c = c.push(
                    row![
                        button("Back up…").on_press(Message::BackupPick),
                        checkbox(self.backup_tokens)
                            .label("Include LAN tokens")
                            .on_toggle(Message::BackupTokens),
                        button("Restore…").on_press(Message::RestorePick),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                );
            }
            Some(info) => {
                let names: Vec<&str> = info.profiles.iter().map(|p| p.as_str()).collect();
                let mut lines = vec![
                    format!("{}", info.path.display()),
                    format!("rustdeck {}, made {}", info.version, ago(info.created_unix)),
                    format!(
                        "{} profile(s): {}. {} image(s). Tokens: {}.",
                        names.len(),
                        names.join(", "),
                        info.assets,
                        if info.tokens {
                            "yes"
                        } else {
                            "no (current ones are kept)"
                        }
                    ),
                ];
                if let (Some(l), Some(on)) = (&info.lan_listen, info.lan_enabled) {
                    lines.push(format!(
                        "LAN API: {} on {l}",
                        if on { "enabled" } else { "disabled" }
                    ));
                }
                let mut panel = column![text("Restore this backup?").size(16)].spacing(4);
                for l in lines {
                    panel = panel.push(text(l).size(13));
                }
                panel = panel
                    .push(text("It replaces the current settings and profiles (profiles not in the backup are removed). What's here now is saved to a safety backup first.").size(12))
                    .push(
                        row![
                            button("Restore")
                                .on_press(Message::RestoreConfirm)
                                .style(button::danger),
                            button("Cancel").on_press(Message::RestoreCancel),
                        ]
                        .spacing(8),
                    );
                c = c.push(
                    container(panel)
                        .padding(10)
                        .style(container::bordered_box)
                        .width(Length::Fill),
                );
            }
        }
        let active = self.status.as_ref().map(|s| s.active_profile.clone());
        c = c.push(text("Profiles").size(18));
        for p in &self.profiles {
            let is_active = Some(p) == active.as_ref();
            let mut r =
                row![text(format!("{} {}", if is_active { "●" } else { "○" }, p)).width(200)]
                    .spacing(8)
                    .align_y(Alignment::Center);
            r = r.push(button("Export…").on_press(Message::ExportProfile(p.clone())));
            if !is_active {
                r = r
                    .push(button("Switch").on_press(Message::SwitchProfile(p.clone())))
                    .push(
                        button("Delete")
                            .on_press(Message::DeleteProfile(p.clone()))
                            .style(button::danger),
                    );
            }
            c = c.push(r);
        }
        c.push(
            row![
                text_input("new-profile", &self.new_profile)
                    .on_input(Message::NewProfile)
                    .width(200),
                button("Create").on_press(Message::CreateProfile),
                button("Import…").on_press(Message::ImportProfilePick),
            ]
            .spacing(8),
        )
        .push(text("Export writes one profile and its images to a zip, to share it or move it to another machine; Import adds it beside the others (a taken name gets -2).").size(12))
        .max_width(760)
        .into()
    }
}

fn tab_button(label: &str, tab: Tab, current: Tab) -> Element<'_, Message> {
    let b = button(text(label)).on_press(Message::Tab(tab));
    if tab == current {
        b.style(button::primary).into()
    } else {
        b.style(button::text).into()
    }
}

/// A titled, boxed group of inspector fields.
fn section<'a>(
    title: &'a str,
    hint: Option<&'a str>,
    body: iced::widget::Column<'a, Message>,
) -> Element<'a, Message> {
    let mut c = column![text(title).size(16)].spacing(8);
    if let Some(h) = hint {
        c = c.push(text(h).size(12).style(text::secondary));
    }
    container(c.push(body.spacing(8)))
        .padding(10)
        .style(container::bordered_box)
        .width(Length::Fill)
        .into()
}

/// A field of Settings → Sources' form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SrcField {
    Tile,
    Url,
    Value,
    Header,
    Line,
    Max,
    Time,
    Date,
    Path,
    Title,
    Every,
}

impl App {
    /// Settings → Sources: the list, and a form to add or change one.
    fn view_sources<'a>(&'a self, s: &'a DaemonSettings) -> Element<'a, Message> {
        use crate::form::SourceChoice as C;
        let f = &self.src_form;
        let input = |ph: &'a str, v: &'a str, field: SrcField, w: f32| {
            text_input(ph, v)
                .on_input(move |x| Message::SrcField(field, x))
                .width(w)
        };
        let mut c = column![
            text("Sources").size(18),
            text("The daemon fetches these itself and pushes them to live tiles: a URL it polls, the clock, or this machine's CPU, memory or disk. Put the tile id on a key under Live tiles → Incoming. LAN clients can't push to a tile a source feeds.").size(12),
        ]
        .spacing(8);
        if s.sources.is_empty() {
            c = c.push(text("No sources yet.").size(13));
        }
        for (i, src) in s.sources.iter().enumerate() {
            c = c.push(
                row![
                    text(src.tile.to_string()).width(160),
                    text(src.summary()).size(13).width(Length::Fill),
                    button("Edit").on_press(Message::SrcEdit(i)),
                    button("Remove").on_press(Message::SrcRemove(i)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
        let mut form = column![labeled(
            "Tile id",
            row![
                input("sys.cpu", &f.tile, SrcField::Tile, 200.0),
                pick_list(C::ALL, Some(f.choice), Message::SrcKind),
            ]
            .spacing(8)
            .into(),
        ),]
        .spacing(6);
        match f.choice {
            C::Http => {
                form = form
                    .push(labeled(
                        "URL",
                        input(
                            "https://example.com/stats.json",
                            &f.url,
                            SrcField::Url,
                            420.0,
                        )
                        .into(),
                    ))
                    .push(labeled(
                        "Value at",
                        row![
                            input("/data/count", &f.value, SrcField::Value, 200.0),
                            text("a JSON pointer; empty = the whole reply").size(12),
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
                            420.0,
                        )
                        .into(),
                    ))
                    .push(labeled(
                        "Line",
                        row![
                            input("{value} online", &f.line, SrcField::Line, 200.0),
                            text("Bar of value /").size(12),
                            input("max", &f.max, SrcField::Max, 80.0),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center)
                        .into(),
                    ));
            }
            C::Clock => {
                form = form.push(labeled(
                    "Format",
                    row![
                        input("%H:%M", &f.time, SrcField::Time, 120.0),
                        input("%a %-d %b", &f.date, SrcField::Date, 140.0),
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
                        300.0,
                    )
                    .into(),
                ));
            }
            C::Cpu | C::Memory => {}
        }
        let every_hint = match f.choice {
            C::Http => "default 60 s, at least 5",
            C::Clock => "a clock ticks every second",
            C::Cpu => "default 2 s",
            C::Memory => "default 5 s",
            C::Disk => "default 60 s",
        };
        form = form
            .push(labeled(
                "Title",
                input(
                    match f.choice {
                        C::Cpu => "CPU",
                        C::Memory => "RAM",
                        C::Disk => "Disk",
                        C::Clock => "the time",
                        C::Http => "none: the value is the title",
                    },
                    &f.title,
                    SrcField::Title,
                    200.0,
                )
                .into(),
            ))
            .push(labeled(
                "Every",
                row![
                    input("default", &f.every, SrcField::Every, 90.0),
                    text(every_hint).size(12),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .into(),
            ))
            .push(
                text(match f.choice {
                    C::Http => "The value goes to the tile's rules, like a pushed one. A failed fetch shows value \"error\" and why.",
                    C::Disk => "The value is the % free (so a rule like max = 10 catches a full disk); the bar shows how full it is.",
                    C::Clock => "The value is the formatted time.",
                    _ => "The value is the percentage in use.",
                })
                .size(12),
            )
            .push(
                button(if s.sources.iter().any(|x| x.tile.as_str() == f.tile.trim()) {
                    "Save source"
                } else {
                    "Add source"
                })
                .on_press(Message::SrcAdd),
            );
        c.push(section("Add or change a source", None, form)).into()
    }
}

fn labeled<'a>(label: &'a str, w: Element<'a, Message>) -> Element<'a, Message> {
    row![text(label).width(110), w]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
}

/// The icon library's previews: light grey on transparent, for the dark theme.
fn icon_previews() -> Vec<(&'static str, img::Handle)> {
    sd_render::icons::ICONS
        .iter()
        .filter_map(|(name, svg)| {
            let i = sd_render::svg::rasterize(svg.as_bytes(), 40).ok()?;
            let i = sd_render::svg::tint(&i, Color([225, 225, 230]));
            Some((
                *name,
                img::Handle::from_rgba(i.width(), i.height(), i.into_raw()),
            ))
        })
        .collect()
}

/// "12s ago from nas, value ok".
fn describe_push(p: &sd_proto::ipc::LivePush) -> String {
    let what = match (&p.value, &p.title) {
        (Some(v), _) => format!("value {}", v.as_text()),
        (None, Some(t)) => format!("title {t:?}"),
        (None, None) => "no value".into(),
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let stale = if p.stale { " (stale)" } else { "" };
    format!(
        "{} from {}, {what}{stale}",
        ago(now.saturating_sub(p.secs_ago)),
        p.source
    )
}

fn ago(unix: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let s = now.saturating_sub(unix);
    match s {
        0..=59 => format!("{s}s ago"),
        60..=3599 => format!("{}m ago", s / 60),
        3600..=86399 => format!("{}h ago", s / 3600),
        _ => format!("{}d ago", s / 86400),
    }
}

#[cfg(test)]
mod tests {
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
}
