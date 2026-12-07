//! What the GUI does with each daemon reply.

use super::*;

impl App {
    pub(super) fn on_reply(&mut self, kind: Reply, result: Result<R, String>) -> Task<Message> {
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
                let clean = self.unsaved_changes().is_none();
                self.settings_saved = Some(settings.clone());
                self.settings = Some(settings);
                // The form's source may have loaded before the settings did.
                if clean {
                    self.load_form_source();
                }
            }
            (Reply::Profiles, R::Profiles { names, .. }) => self.profiles = names,
            (
                Reply::Looks,
                R::Looks {
                    looks,
                    builtin,
                    problems,
                },
            ) => {
                if looks != self.looks {
                    self.looks = looks;
                    self.looks_gen += 1;
                }
                self.builtin_looks = builtin;
                self.look_problems = problems;
                // Open the first look on the Looks tab (dev hook: that one).
                if self.lib == Default::default() {
                    let hook = std::env::var("RUSTDECK_UI_LOOK")
                        .ok()
                        .filter(|n| self.looks.contains_key(n));
                    if let Some(n) = hook.or_else(|| self.looks.keys().next().cloned()) {
                        self.lib = crate::looks::LookEditor::open(&n, &self.looks[&n]);
                    }
                }
            }
            (
                Reply::Focus,
                R::Focus {
                    supported,
                    current,
                    recent,
                },
            ) => {
                self.focus_info = Some(FocusInfo {
                    supported,
                    current,
                    recent,
                })
            }
            (Reply::LiveState(id), R::LiveState { state, history }) => {
                self.live_state = state.map(|s| (id, s));
                self.live_history = history;
            }
            (Reply::LookSaved(what, open), R::Ok) => {
                self.notice = Some(what.to_string());
                self.error = None;
                let open = open.clone();
                return ask(Q::ListLooks, Reply::Looks).chain(Task::done(match open {
                    Some(n) => Message::Lib(LibEdit::Open(n)),
                    None => Message::Lib(LibEdit::New),
                }));
            }
            (Reply::TileLookSaved(name, key), R::Ok) => {
                // Saved: the key now uses it as it is. The Looks tab's
                // editor is left alone (it may have edits of its own).
                if key.is_some() && key == self.selected {
                    self.form.look = crate::looks::TileLookForm {
                        pick: crate::looks::LookPick::Named(name),
                        ..Default::default()
                    };
                    self.look_save_name.clear();
                }
                self.notice = Some("look saved; apply the key to use it".into());
                self.error = None;
                return ask(Q::ListLooks, Reply::Looks);
            }
            (Reply::SourcesSaved(b), R::Ok) => {
                let (s, p, done) = *b;
                if let Some(cur) = self.settings.as_mut() {
                    cur.sources = s.sources.clone();
                }
                self.settings_saved = Some(s);
                self.profile = Some(p.clone());
                return ask(Q::PutProfile { profile: p }, Reply::Saved(done));
            }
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
            (Reply::SliceAsset(n), R::Asset { id }) => self.slice_uploaded(n, id),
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
                    self.default_icon_colour();
                }
                IconTarget::Resting => {
                    self.form.image = Some(id);
                    self.default_icon_colour();
                }
                IconTarget::Toggle => {
                    self.form.toggle_image = Some(id);
                    if self.form.toggle_tint.trim().is_empty() && self.form.tint.trim().is_empty() {
                        let bg = Color::parse(self.form.toggle_bg.trim())
                            .or_else(|| Color::parse(self.form.bg.trim()))
                            .unwrap_or(Color::BLACK);
                        self.form.toggle_tint = sd_render::svg::contrast(bg).to_string();
                    }
                }
                IconTarget::Rule(i) => {
                    if let Some(r) = self.form.rules.get_mut(i) {
                        r.icon = Some(id);
                    }
                    self.default_icon_colour();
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
}
