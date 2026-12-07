//! The Live tiles, Tokens and Settings tabs.

use super::*;
// Explicit: macros don't resolve through the glob.
use iced::widget::{column, row};

impl App {
    pub(super) fn view_live(&self) -> Element<'_, Message> {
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

    pub(super) fn view_tokens(&self) -> Element<'_, Message> {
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

    pub(super) fn view_settings(&self) -> Element<'_, Message> {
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
                .push(text("Addresses or ranges that may call the API, checked before the token. Empty: anyone who can reach it. This machine always may.").size(12))
                .push(
                    toggler(s.lan.tls)
                        .label("HTTPS")
                        .on_toggle(Message::LanTls),
                )
                .push(text(match (&s.lan.tls_cert, s.lan.tls) {
                    (_, false) => "Plain HTTP. With HTTPS on, other machines must use it (this one may still use plain HTTP, for the CLI).".to_string(),
                    (Some(c), true) => format!("Your certificate: {}.", c.display()),
                    (None, true) => "A self-signed certificate, made the first time. Pushers check it by its pin (curl -k --pinnedpubkey …).".to_string(),
                }).size(12));
            let running_pin = self
                .status
                .as_ref()
                .filter(|st| st.lan_tls)
                .and_then(|st| st.lan_tls_pin.clone());
            if let (true, Some(pin)) = (s.lan.tls, running_pin) {
                c = c.push(
                    row![
                        text("Pin").size(13).width(70),
                        text_input("", &pin).width(470).font(iced::Font::MONOSPACE),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                );
            }
            if wide && !s.lan.tls {
                c = c.push(
                    text("⚠ Not loopback: other machines can reach the API. It's plain HTTP; tokens limit it to pushing tile state.").size(13),
                );
            } else if wide {
                c = c.push(
                    text("Not loopback: other machines can reach the API, over HTTPS; tokens limit it to pushing tile state.").size(13),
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
                .push(text("e.g. 5m or 1h; empty = never. After this long without a key press every deck dims; the next press only wakes it. Live pushes don't wake it.").size(12))
                .push(labeled(
                    "Sleep after",
                    row![
                        pick_list(
                            sleep_choices(
                                crate::form::parse_duration(&self.idle_after)
                                    .unwrap_or(s.idle.dim_after_secs),
                                s.idle.sleep_after_secs,
                            ),
                            Some(SleepChoice(s.idle.sleep_after_secs)),
                            Message::SleepAfter,
                        ),
                        button("Save").on_press(Message::SaveSettings),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into(),
                ))
                .push(text("Asleep, a deck's screen is off and its animations pause; the next press only wakes it. Never sooner than it dims.").size(12));
        }
        if let Some(s) = &self.settings {
            c = c.push(self.view_focus(s));
        }
        if let Some(s) = &self.settings_saved {
            c = c.push(self.view_sources(s));
        }
        c = c.push(text("Backup").size(18)).push(
            text("One zip with the settings, every profile, your looks, the images they use and (optionally) the token hashes.").size(12),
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
                if !info.commands.is_empty() {
                    panel = panel.push(
                        text("It runs these commands on this machine every few seconds (command sources). Restore only a backup you trust:")
                            .size(13)
                            .style(text::danger),
                    );
                    for cmd in &info.commands {
                        panel = panel.push(
                            text(format!("    {cmd}"))
                                .size(13)
                                .font(iced::Font::MONOSPACE),
                        );
                    }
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

    /// Settings → Sources: the list, and a form to add or change one.
    pub(super) fn view_sources<'a>(&'a self, s: &'a DaemonSettings) -> Element<'a, Message> {
        let mut c = column![
            text("Sources").size(18),
            text("The daemon reads these itself and feeds live tiles with them: a URL it polls, the clock, or this machine's CPU, memory or disk. Add or change one on a key: Shows → Live data, then Comes from. LAN clients can't push to a tile a source feeds.").size(12),
        ]
        .spacing(8);
        if s.sources.is_empty() {
            c = c.push(text("No sources yet.").size(13));
        }
        for (i, src) in s.sources.iter().enumerate() {
            let on_key = self.profile.as_ref().and_then(|p| {
                p.tiles
                    .iter()
                    .find(|t| matches!(&t.content, Content::Live { id, .. } if *id == src.tile))
            });
            let mut r = row![
                text(src.tile.to_string()).width(160),
                text(src.summary()).size(13).width(Length::Fill),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            r = match on_key {
                Some(t) => {
                    r.push(button(text(format!("Key {}", t.key))).on_press(Message::ShowKey(t.key)))
                }
                None => {
                    r.push(button("Put on a key…").on_press(Message::PlaceLive(src.tile.clone())))
                }
            };
            c = c.push(r.push(button("Remove").on_press(Message::SrcRemove(i))));
        }
        c.into()
    }
}

impl App {
    /// Settings → Switch profiles by app.
    fn view_focus<'a>(&'a self, s: &'a DaemonSettings) -> Element<'a, Message> {
        let info = self.focus_info.clone().unwrap_or_default();
        let mut c = column![
            text("Switch profiles by app").size(18),
            text("While an app has the focus, decks show the profile its rule names (the first that matches). Apps are named by their program, without .exe. Focusing rustdeck itself never switches.").size(12),
        ]
        .spacing(6);
        if self.focus_info.is_some() && !info.supported {
            c = c.push(
                text("The daemon can't see which app has the focus here (it can on Windows and on Linux with X11, not with simulated decks), so the rules do nothing for now.")
                    .size(12)
                    .style(text::warning),
            );
        }
        let mut decks = vec![DeckPick(None)];
        if let Some(st) = &self.status {
            decks.extend(
                st.decks
                    .iter()
                    .map(|d| DeckPick(Some(d.name.clone().unwrap_or_else(|| d.id.clone())))),
            );
        }
        for (i, r) in s.focus.rules.iter().enumerate() {
            let mut deck_choices = decks.clone();
            let mine = DeckPick(r.deck.clone());
            if !deck_choices.contains(&mine) {
                deck_choices.push(mine.clone());
            }
            c = c.push(
                row![
                    text_input("app", &r.app)
                        .on_input(move |a| Message::FocusApp(i, a))
                        .width(150),
                    pick_list(info.recent.clone(), None::<String>, move |a| {
                        Message::FocusApp(i, a)
                    })
                    .placeholder("recent…")
                    .width(120),
                    text("→").size(14),
                    pick_list(self.profiles.clone(), Some(r.profile.clone()), move |p| {
                        Message::FocusProfile(i, p)
                    })
                    .width(140),
                    text("on").size(13),
                    pick_list(deck_choices, Some(mine), move |d| Message::FocusDeck(i, d))
                        .width(140),
                    button(text("×").size(12)).on_press(Message::FocusRemove(i)),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        let mut fallbacks = vec![FallbackPick(None)];
        fallbacks.extend(self.profiles.iter().cloned().map(|p| FallbackPick(Some(p))));
        c = c.push(
            row![
                button("+ App").on_press(Message::FocusAdd),
                text("Any other app:").size(13),
                pick_list(
                    fallbacks,
                    Some(FallbackPick(s.focus.fallback.clone())),
                    Message::FocusFallback
                )
                .width(160),
                button("Save").on_press(Message::SaveSettings),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
        let now = match (&info.current, info.recent.is_empty()) {
            (Some(a), _) => format!("Focused now: {a}."),
            (None, true) => "No app focused yet.".into(),
            (None, false) => String::new(),
        };
        let lately = if info.recent.is_empty() {
            String::new()
        } else {
            format!(" Lately: {}.", info.recent.join(", "))
        };
        c.push(
            row![
                text(format!("{now}{lately}")).size(12),
                button(text("↻").size(12)).on_press(Message::FocusRefresh),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .into()
    }
}

/// A "Sleep after" choice: seconds, 0 = never.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepChoice(pub u32);

impl std::fmt::Display for SleepChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            0 => f.write_str("Never"),
            s => f.write_str(&crate::form::format_duration(s)),
        }
    }
}

/// What "Sleep after" offers: times no sooner than `dim` (the deck dims
/// first), the current one if it's in range, and Never.
pub fn sleep_choices(dim: Option<u32>, current: u32) -> Vec<SleepChoice> {
    let floor = dim.unwrap_or(0);
    let mut v: Vec<u32> = [
        900, 1800, 3600, 7200, 14_400, 28_800, 43_200, 86_400, 172_800, 604_800,
    ]
    .into_iter()
    .chain((current > 0).then_some(current))
    .chain(dim)
    .filter(|&s| s >= floor && s <= sd_proto::ipc::MAX_SLEEP_AFTER_SECS)
    .collect();
    v.sort_unstable();
    v.dedup();
    v.into_iter().chain([0]).map(SleepChoice).collect()
}

#[cfg(test)]
mod sleep_tests {
    use super::{sleep_choices, SleepChoice};

    #[test]
    fn sleep_choices_start_at_the_dim_time_and_end_with_never() {
        let secs = |v: Vec<SleepChoice>| v.into_iter().map(|c| c.0).collect::<Vec<_>>();
        let c = secs(sleep_choices(Some(3600), 7200));
        assert_eq!(c.first(), Some(&3600), "no sooner than dimming");
        assert!(c.contains(&7200));
        assert!(!c.contains(&1800));
        assert_eq!(c.last(), Some(&0), "Never");
        // An odd current value stays selectable; no dimming offers everything.
        let c = secs(sleep_choices(None, 5400));
        assert!(c.contains(&5400) && c.contains(&900));
        assert_eq!(SleepChoice(0).to_string(), "Never");
        assert_eq!(SleepChoice(7200).to_string(), "2h");
    }
}
