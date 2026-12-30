use super::chat::Chat;
use super::*;
use crate::medal_api::chat::{Room, TEXT_LIMIT, composition};
use chrono::{DateTime, Local, Utc};
use egui::{Ui, UiBuilder, pos2};

fn section(ui: &mut Ui, area: Rect, id: impl std::hash::Hash) -> Ui {
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt(id)
            .max_rect(area)
            .layout(Layout::top_down(Align::Min)),
    );
    child.set_clip_rect(area.intersect(ui.clip_rect()));
    child
}

fn clock(time: DateTime<Utc>) -> String {
    let date = time.with_timezone(&Local);
    date.format(if date.date_naive() == Local::now().date_naive() {
        "%H:%M"
    } else {
        "%b %d"
    })
    .to_string()
}

fn label(ui: &Ui, area: Rect, text: &str, size: f32, bold: bool, color: Color32) {
    let font = if bold {
        theme::bold(size)
    } else {
        FontId::proportional(size)
    };
    theme::clipped_text(
        ui.painter(),
        area,
        &crate::emoji::display_text(text),
        font,
        color,
    );
}

fn row(
    ui: &mut Ui,
    online: &mut Online,
    recipient: (&str, &Profile),
    detail: &str,
    time: &str,
    active: bool,
    unseen: bool,
) -> bool {
    let (key, person) = recipient;
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 66.0), Sense::hover());
    let response = ui.interact(area, ui.id().with(("recipient", key)), Sense::click());
    if !ui.is_rect_visible(area) {
        return false;
    }
    let hot = response.hovered() || response.has_focus();
    if active || hot {
        ui.painter().rect_filled(
            area,
            12,
            if active {
                PANEL.lerp_to_gamma(theme::accent(), 0.20)
            } else {
                PANEL
            },
        );
    }
    let avatar = Rect::from_center_size(area.left_center() + vec2(32., 0.), Vec2::splat(42.));
    social_panel::avatar(ui, online, person, avatar);
    let anchor = area.min + vec2(65., 10.);
    let width = area.width() - 77.;
    online.badged_name(
        ui,
        Rect::from_min_size(anchor, vec2(width - 50., 22.)),
        &person.username,
        theme::bold(15.),
        TEXT,
        &person.badges,
    );
    let preview = detail.replace(['\n', '\r'], " ");
    label(
        ui,
        Rect::from_min_size(
            anchor + vec2(0., 24.),
            vec2(width - if unseen { 14. } else { 0. }, 20.),
        ),
        &preview,
        13.,
        unseen,
        if unseen { TEXT } else { MUTED },
    );
    ui.painter().text(
        area.right_top() + vec2(-12., 14.),
        Align2::RIGHT_TOP,
        time,
        FontId::proportional(11.5),
        if unseen { theme::accent() } else { MUTED },
    );
    if unseen {
        ui.painter()
            .circle_filled(area.right_bottom() - vec2(16., 21.), 4., theme::accent());
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

fn sidebar(ui: &mut Ui, online: &mut Online, chat: &mut Chat, me: &str) -> Option<usize> {
    let mut load = None;
    let mut header = section(ui, ui.max_rect().shrink2(vec2(8., 4.)), "title");
    header.horizontal(|ui| {
        ui.label(
            RichText::new(if chat.show_friends {
                "New message"
            } else {
                "Messages"
            })
            .font(theme::bold(24.)),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let (icon, hint) = if chat.show_friends {
                (Icon::Back, "Back to inbox")
            } else {
                (Icon::Edit, "New message")
            };
            if theme::icon_button(ui, icon, hint, 36., theme::accent()).clicked() {
                chat.show_friends = !chat.show_friends;
                chat.query.clear();
                if chat.show_friends && !chat.friends.loading {
                    load = Some(0)
                }
            }
        });
    });
    let top = ui.max_rect().top() + 52.;
    let search = Rect::from_min_size(
        pos2(ui.max_rect().left() + 8., top),
        vec2(ui.max_rect().width() - 16., 36.),
    );
    let mut search_ui = section(ui, search, "filter");
    let changed = theme::search(
        &mut search_ui,
        &mut chat.query,
        if chat.show_friends {
            "Search friends"
        } else {
            "Search chats"
        },
        search.width(),
    );
    let filter = chat.query.trim().trim_start_matches('@').to_lowercase();
    let area = Rect::from_min_max(pos2(ui.max_rect().left(), top + 50.), ui.max_rect().max);
    let mut list = section(ui, area, "list");
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt(("inbox", chat.show_friends))
        .auto_shrink([false, false]);
    if changed {
        scroll = scroll.vertical_scroll_offset(0.)
    }
    scroll.show(&mut list, |ui| {
        ui.spacing_mut().item_spacing.y = 4.;
        if chat.show_friends {
            let mut selected = None;
            let mut any = false;
            for person in &chat.friends.items {
                if person.id == me || !person.username.to_lowercase().contains(&filter) {
                    continue;
                }
                any = true;
                if row(
                    ui,
                    online,
                    (&person.id, person),
                    "Medal friend",
                    "",
                    false,
                    false,
                ) {
                    selected = Some(person.clone())
                }
            }
            if chat.friends.loading {
                loading_row(ui, "Loading friends…")
            } else if let Some(e) = &chat.friends.problem {
                if retry_error(ui, e) {
                    load = Some(chat.friends.failed_offset)
                }
            } else {
                if !any {
                    ui.label(
                        RichText::new(if filter.is_empty() {
                            "No friends to show yet."
                        } else {
                            "No matches in loaded friends."
                        })
                        .color(MUTED),
                    );
                }
                if let Some(next) = chat.friends.next
                    && theme::secondary(ui, "Load more friends").clicked()
                {
                    load = Some(next)
                }
            }
            if let Some(person) = selected {
                chat.select_friend(person)
            }
        } else {
            let mut any = false;
            for id in chat.ordered() {
                let room = &chat.inbox.rooms[&id];
                let person = room.recipient();
                if !person.username.to_lowercase().contains(&filter) {
                    continue;
                }
                any = true;
                let last = room.messages.last();
                let preview = match last {
                    Some(m) => {
                        let prefix = if m.user == me { "You · " } else { "" };
                        let text = if m.clip.is_some() {
                            "Shared a clip"
                        } else {
                            &m.text
                        };
                        format!("{prefix}{text}")
                    }
                    None if room.kind == "request" => "Message request".into(),
                    _ => "Open conversation".into(),
                };
                let time = clock(last.map(|m| m.time).unwrap_or(room.updated));
                if row(
                    ui,
                    online,
                    (&id, &person),
                    &preview,
                    &time,
                    chat.selected.as_ref() == Some(&id),
                    room.unseen,
                ) {
                    chat.select_room(id);
                }
            }
            if !any {
                ui.add_space(8.);
                ui.label(
                    RichText::new(if filter.is_empty() {
                        "No conversations yet."
                    } else {
                        "No matching conversations."
                    })
                    .color(MUTED),
                );
            }
        }
    });
    load
}

fn history(ui: &mut Ui, online: &mut Online, room: &Room, me: &str) -> (bool, Option<String>) {
    let mut older = false;
    let mut open = None;
    egui::ScrollArea::vertical()
        .id_salt(("history", me, &room.address.room))
        .stick_to_bottom(true)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            if room.loading {
                loading_row(ui, "Loading messages…")
            } else if let Some(e) = &room.error {
                older = retry_error(ui, e)
            } else if room.earlier.is_some() {
                ui.vertical_centered(|ui| {
                    older = theme::secondary(ui, "Load earlier messages").clicked()
                });
            }
            if room.loaded && room.messages.is_empty() {
                ui.add_space(32.);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("No messages yet.").color(MUTED));
                });
            }
            let mut day = None;
            for message in &room.messages {
                let local = message.time.with_timezone(&Local);
                let date = local.date_naive();
                if day != Some(date) {
                    let (r, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::hover());
                    let when = if date == Local::now().date_naive() {
                        "Today".into()
                    } else {
                        date.format("%b %d, %Y").to_string()
                    };
                    ui.painter().text(
                        r.center(),
                        Align2::CENTER_CENTER,
                        when,
                        theme::bold(12.),
                        MUTED,
                    );
                    day = Some(date);
                }
                let own = message.user == me;
                let max = (ui.available_width() * 0.76).clamp(240., 690.);
                let galley = ui.painter().layout(
                    crate::emoji::display_text(&message.text).into_owned(),
                    FontId::proportional(15.),
                    TEXT,
                    max - 30.,
                );
                let body_height = if message.text.is_empty() {
                    0.
                } else {
                    galley.size().y + 8.
                };
                let clip_width = max.min(310.);
                let clip_height = if message.clip.is_some() {
                    clip_width * 0.49 + 34.
                } else {
                    0.
                };
                let width = if message.clip.is_some() {
                    (galley.size().x + 28.).max(clip_width)
                } else {
                    galley.size().x + 28.
                }
                .max(72.)
                .min(max);
                let height = body_height
                    + clip_height
                    + if message.clip.is_none() {
                        12.
                    } else if body_height > 0. {
                        10.
                    } else {
                        0.
                    };
                let (line, _) = ui
                    .allocate_exact_size(vec2(ui.available_width(), height + 32.), Sense::hover());
                if !ui.is_rect_visible(line) {
                    continue;
                }
                let x = if own {
                    line.right() - width - 6.
                } else {
                    line.left() + 5.
                };
                let bubble = Rect::from_min_size(pos2(x, line.top() + 4.), vec2(width, height));
                let color = if own {
                    SIDEBAR.lerp_to_gamma(theme::accent(), 0.37)
                } else {
                    PANEL
                };
                ui.painter().rect_filled(bubble, 14, color);
                if !message.text.is_empty() {
                    ui.painter()
                        .galley(bubble.min + vec2(14., 10.), galley, TEXT);
                    let text_rect = Rect::from_min_size(bubble.min, vec2(width, body_height + 10.));
                    ui.interact(
                        text_rect,
                        ui.id().with(("message", &message.id)),
                        Sense::click(),
                    )
                    .context_menu(|ui| {
                        if ui.button("Copy message").clicked() {
                            ui.ctx().copy_text(message.text.clone());
                            ui.close()
                        }
                    });
                }
                if let Some(clip) = &message.clip {
                    let base = bubble.bottom() - clip_height;
                    let tile = Rect::from_min_size(pos2(x, base), vec2(clip_width, clip_height));
                    let cover = Rect::from_min_max(tile.min, tile.max - vec2(0., 34.)).shrink(4.);
                    let response =
                        ui.interact(tile, ui.id().with(("watch", &message.id)), Sense::click());
                    if let Some(tex) = clip
                        .image
                        .as_deref()
                        .and_then(|url| online.image_texture(ui.ctx(), url))
                    {
                        paint_thumbnail(ui, tex, cover, 10);
                    } else {
                        ui.painter().rect_filled(cover, 10, SIDEBAR);
                    }
                    ui.painter().circle_filled(
                        cover.center(),
                        21.,
                        if response.hovered() {
                            theme::accent()
                        } else {
                            BG.gamma_multiply(0.85)
                        },
                    );
                    theme::icon(
                        ui.painter(),
                        Icon::Play,
                        Rect::from_center_size(cover.center(), Vec2::splat(18.)),
                        if response.hovered() { BG } else { TEXT },
                    );
                    label(
                        ui,
                        Rect::from_min_max(
                            tile.left_bottom() + vec2(13., -36.),
                            tile.max - vec2(12., 3.),
                        ),
                        &clip.title,
                        14.,
                        true,
                        TEXT,
                    );
                    if response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text("Play in Kidal")
                        .clicked()
                    {
                        open = Some(clip.id.clone())
                    }
                }
                let mut stamp = local.format("%H:%M").to_string();
                if !own && room.kind == "group" {
                    let name = room
                        .members
                        .get(&message.user)
                        .map(|p| &p.username)
                        .unwrap_or(&message.author);
                    stamp = format!("{name}  ·  {stamp}");
                }
                let (anchor, align) = if own {
                    (bubble.right_bottom() - vec2(3., -4.), Align2::RIGHT_TOP)
                } else {
                    (bubble.left_bottom() + vec2(4., 4.), Align2::LEFT_TOP)
                };
                ui.painter()
                    .text(anchor, align, stamp, FontId::proportional(11.5), MUTED);
            }
        });
    (older, open)
}

fn attachment(ui: &Ui, online: &mut Online, r: Rect, clip: &RemoteClip) {
    ui.painter().rect_filled(r, 10, PANEL);
    let image = Rect::from_min_size(r.min + vec2(6., 6.), vec2(78., 44.));
    online.image(ui, clip.thumbnail_url.as_deref(), image, Icon::Play);
    let origin = r.min + vec2(96., 6.);
    label(
        ui,
        Rect::from_min_size(origin, vec2(r.width() - 144., 22.)),
        &clip.title,
        14.,
        true,
        TEXT,
    );
    let hint = if clip.privacy == 1 {
        "Unlisted · Anyone with the link can watch"
    } else {
        "Medal clip"
    };
    label(
        ui,
        Rect::from_min_size(origin + vec2(0., 22.), vec2(r.width() - 110., 20.)),
        hint,
        12.5,
        false,
        MUTED,
    );
}

fn send_shortcut(events: &mut Vec<egui::Event>) -> bool {
    let mut send = false;
    events.retain(|event| {
        if let egui::Event::Key {
            key: egui::Key::Enter,
            pressed: true,
            repeat,
            modifiers,
            ..
        } = event
            && modifiers.is_none()
        {
            send |= !repeat;
            return false;
        }
        true
    });
    send
}

fn compose(ui: &mut Ui, online: &mut Online, chat: &mut Chat, key: &str, me: &str, invalid: bool) {
    let sending = chat.sending.as_deref() == Some(key);
    let draft = chat.drafts.entry(key.to_owned()).or_default();
    if let Some(clip) = &draft.clip {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 56.), Sense::hover());
        attachment(ui, online, r, clip);
        let mut close = section(
            ui,
            Rect::from_center_size(r.right_center() - vec2(22., 0.), Vec2::splat(30.)),
            "remove",
        );
        if !sending
            && theme::icon_button(&mut close, Icon::Close, "Remove attachment", 30., MUTED)
                .clicked()
        {
            draft.clip = None;
            draft.error = None;
        }
        ui.add_space(5.);
    }
    let valid = composition(me, &draft.text, draft.clip.as_ref()).is_some() && !invalid;
    let problem = if invalid {
        Some("This clip is no longer available. Remove it to send.")
    } else if !valid && !draft.text.trim().is_empty() {
        Some("Message too long. Shorten it to send.")
    } else {
        draft.error.as_deref()
    };
    if let Some(e) = problem {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 23.), Sense::hover());
        label(ui, r, e, 13., false, RED);
    }
    let area = ui.available_rect_before_wrap();
    let mut button = section(
        ui,
        Rect::from_center_size(area.left_center() + vec2(21., 0.), Vec2::splat(40.)),
        "clip",
    );
    if !sending
        && theme::icon_button(
            &mut button,
            Icon::Library,
            "Attach a Medal clip",
            40.,
            theme::accent(),
        )
        .clicked()
    {
        chat.picking_clip = true;
        chat.clip_query.clear();
    }
    let send = Rect::from_center_size(area.right_center() - vec2(24., 0.), Vec2::splat(42.));
    let enabled = valid && chat.sending.is_none() && !chat.picking_clip;
    let response = ui.interact(
        send,
        ui.id().with(("send", me, key)),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let color = if enabled {
        if response.hovered() {
            theme::accent().lerp_to_gamma(TEXT, 0.2)
        } else {
            theme::accent()
        }
    } else {
        PANEL
    };
    ui.painter().rect_filled(send, 13, color);
    if sending {
        let mut spinner = section(ui, send.shrink(10.), "busy");
        spinner.spinner();
    } else {
        theme::icon(
            ui.painter(),
            Icon::Send,
            send.shrink(11.),
            if enabled { BG } else { MUTED },
        );
    }
    let clicked = response
        .on_hover_cursor(if enabled {
            egui::CursorIcon::PointingHand
        } else {
            egui::CursorIcon::Default
        })
        .on_hover_text("Send message (Enter)")
        .clicked();
    let field = Rect::from_min_max(area.min + vec2(49., 1.), area.max - vec2(56., 1.));
    let edit_id = ui.id().with(("draft", me, key));
    let focused = ui.memory(|m| m.has_focus(edit_id));
    let enter = focused && !chat.picking_clip && ui.input_mut(|i| send_shortcut(&mut i.events));
    ui.painter().rect_filled(field, 12, BG);
    ui.painter().rect_stroke(
        field,
        12,
        Stroke::new(1.0_f32, if focused { theme::accent() } else { LINE }),
        egui::StrokeKind::Inside,
    );
    let mut input = section(ui, field.shrink2(vec2(12., 8.)), ("compose", key));
    egui::ScrollArea::vertical()
        .id_salt(("draft-scroll", me, key))
        .auto_shrink([false, false])
        .show(&mut input, |ui| {
            let response = ui.add_enabled(
                !sending,
                egui::TextEdit::multiline(&mut draft.text)
                    .id(edit_id)
                    .char_limit(TEXT_LIMIT)
                    .return_key(egui::KeyboardShortcut::new(
                        egui::Modifiers::SHIFT,
                        egui::Key::Enter,
                    ))
                    .hint_text("Message…")
                    .desired_width(ui.available_width())
                    .desired_rows(1)
                    .font(FontId::proportional(15.))
                    .frame(false),
            );
            if response.changed() {
                draft.error = None;
            }
            if chat.focus && !chat.picking_clip {
                response.request_focus();
                chat.focus = false
            }
            if response.has_focus() && response.changed() {
                ui.scroll_to_cursor(Some(Align::BOTTOM));
            }
            response.on_hover_text("Enter to send · Shift + Enter for a new line");
        });
    if enabled && (clicked || enter) {
        chat.send(me)
    }
}

fn thread(
    ui: &mut Ui,
    online: &mut Online,
    chat: &mut Chat,
    me: &str,
    invalid: bool,
) -> Option<String> {
    let area = ui.max_rect();
    let Some(key) = chat.draft_key().filter(|_| chat.choosing_for.is_none()) else {
        let mut center = section(
            ui,
            Rect::from_center_size(area.center(), vec2(area.width().min(470.), 262.)),
            "empty",
        );
        center.vertical_centered(|ui| {
            let (icon, _) = ui.allocate_exact_size(Vec2::splat(48.), Sense::hover());
            theme::icon(ui.painter(), Icon::Chat, icon, theme::accent());
            ui.add_space(10.);
            if let Some(clip) = &chat.choosing_for {
                let selected = chat.draft_key();
                let pending = selected.is_some() && selected == chat.sending;
                let read_only = chat.room().is_some_and(|room| !room.can_send());
                let title = if read_only {
                    "This chat is read-only"
                } else if pending {
                    "Waiting for delivery"
                } else if selected.is_some() {
                    "Replace the draft attachment?"
                } else {
                    "Choose a recipient"
                };
                ui.label(RichText::new(title).font(theme::bold(23.)));
                ui.label(
                    RichText::new(if read_only {
                        "Choose a different conversation."
                    } else if pending {
                        "Select this conversation again after delivery."
                    } else {
                        "You can review the message before sending."
                    })
                    .color(MUTED),
                );
                ui.add_space(8.);
                let (r, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 56.), Sense::hover());
                attachment(ui, online, r, clip);
                ui.add_space(6.);
                if !pending
                    && !read_only
                    && let Some(key) = selected
                    && theme::primary(ui, "Use this clip").clicked()
                {
                    let draft = chat.drafts.entry(key).or_default();
                    draft.clip = chat.choosing_for.take();
                    draft.error = None;
                    chat.focus = true;
                }
                if theme::secondary(ui, "Cancel").clicked() {
                    chat.choosing_for = None
                }
            } else {
                ui.label(
                    RichText::new(if chat.show_friends {
                        "Choose a friend"
                    } else {
                        "Your messages"
                    })
                    .font(theme::bold(23.)),
                );
                ui.add_space(6.);
                ui.label(
                    RichText::new("Select a conversation or start one with a Medal friend.")
                        .color(MUTED),
                );
                if !chat.show_friends {
                    ui.add_space(12.);
                    if theme::action(ui, Icon::Edit, "New message", true).clicked() {
                        chat.show_friends = true;
                        chat.query.clear();
                    }
                }
            }
        });
        return None;
    };
    let room = chat.room();
    let recipient = room
        .map(Room::recipient)
        .or_else(|| chat.new_friend.clone())
        .unwrap_or_default();
    let writable = room.is_none_or(|r| r.can_send());
    let subtitle = match room.map(|r| r.kind.as_str()) {
        Some("group") => "Group conversation",
        Some("request") => "Message request",
        None => "New conversation",
        _ => "Direct message",
    };
    let header = Rect::from_min_size(area.min, vec2(area.width(), 72.));
    let face = Rect::from_center_size(header.left_center() + vec2(44., 0.), Vec2::splat(42.));
    social_panel::avatar(ui, online, &recipient, face);
    online.badged_name(
        ui,
        Rect::from_min_size(
            header.min + vec2(79., 12.),
            vec2(header.width() - 160., 25.),
        ),
        &recipient.username,
        theme::bold(18.),
        TEXT,
        &recipient.badges,
    );
    label(
        ui,
        Rect::from_min_size(
            header.min + vec2(79., 38.),
            vec2(header.width() - 160., 20.),
        ),
        subtitle,
        13.,
        false,
        MUTED,
    );
    ui.painter().hline(
        header.x_range(),
        header.bottom(),
        Stroke::new(1.0_f32, LINE.gamma_multiply(0.7)),
    );
    let draft = chat.drafts.get(&key);
    let attached = draft.is_some_and(|d| d.clip.is_some());
    let lines = draft
        .map_or(1, |d| {
            d.text.lines().count() + usize::from(d.text.ends_with('\n'))
        })
        .clamp(1, 3);
    let warning = invalid
        || draft.is_some_and(|d| {
            d.error.is_some()
                || (!d.text.trim().is_empty()
                    && composition(me, &d.text, d.clip.as_ref()).is_none())
        });
    let height = if writable {
        50. + (lines - 1) as f32 * 19.
            + if attached { 61. } else { 0. }
            + if warning { 23. } else { 0. }
    } else {
        44.
    };
    let compose_rect = Rect::from_min_max(
        area.left_bottom() + vec2(16., -height - 15.),
        area.max - vec2(16., 15.),
    );
    let mut history_ui = section(
        ui,
        Rect::from_min_max(
            header.left_bottom() + vec2(18., 5.),
            pos2(area.right() - 18., compose_rect.top() - 10.),
        ),
        "body",
    );
    let mut play = None;
    if let Some(room) = room {
        let (older, clip) = history(&mut history_ui, online, room, me);
        play = clip;
        if older {
            chat.history(true)
        }
    } else {
        history_ui.add_space(32.);
        history_ui.vertical_centered(|ui| {
            ui.label(RichText::new("Your first message will start the conversation.").color(MUTED));
        });
    }
    let mut footer = section(ui, compose_rect, "footer");
    footer.spacing_mut().item_spacing.y = 0.;
    if writable {
        compose(&mut footer, online, chat, &key, me, invalid);
    } else {
        footer.centered_and_justified(|ui| {
            ui.label(
                RichText::new("Open Medal to manage this request or conversation.").color(MUTED),
            );
        });
    }
    play
}

impl MedalApp {
    pub(in crate::app) fn chat_page(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let Some(me) = self.auth.user.as_ref().map(|u| u.id.clone()) else {
            return;
        };
        let full = ui.available_rect_before_wrap().shrink2(vec2(26., 20.));
        let area =
            Rect::from_center_size(full.center(), vec2(full.width().min(1520.), full.height()));
        let mut body = section(ui, area, "chat");
        if self.online_status(&mut body, ctx) {
            return;
        }
        if let Some(problem) = self.online.chat.disconnected.clone() {
            if retry_error(&mut body, &problem) {
                self.start_chat(ctx)
            }
            return;
        }
        self.start_chat(ctx);
        if !self.online.chat.ready || self.online.chat.loading_clip {
            body.centered_and_justified(|ui| {
                ui.label(
                    RichText::new(if self.online.chat.loading_clip {
                        "Checking your Medal clip…"
                    } else {
                        "Connecting to Medal chat…"
                    })
                    .color(MUTED),
                );
            });
            return;
        }
        let mut chat = std::mem::take(&mut self.online.chat);
        let width = (area.width() * 0.288).clamp(288., 382.);
        let left = Rect::from_min_size(area.min, vec2(width, area.height()));
        let right = Rect::from_min_max(left.right_top() + vec2(14., 0.), area.max);
        for (r, fill) in [(left, SIDEBAR), (right, BG.lerp_to_gamma(SIDEBAR, 0.45))] {
            ui.painter().rect_filled(r, 18, fill);
            ui.painter().rect_stroke(
                r,
                18,
                Stroke::new(1.0_f32, LINE.gamma_multiply(0.75)),
                egui::StrokeKind::Inside,
            );
        }
        let mut list = section(ui, left.shrink(12.), "inbox");
        let load = sidebar(&mut list, &mut self.online, &mut chat, &me);
        if let Some(room) = chat
            .selected
            .as_ref()
            .and_then(|id| chat.inbox.rooms.get_mut(id))
        {
            room.unseen = false;
            if !room.loaded && !room.loading && room.error.is_none() {
                chat.history(false)
            }
        }
        let invalid = chat
            .draft_key()
            .and_then(|k| chat.drafts.get(&k))
            .and_then(|d| d.clip.as_ref())
            .is_some_and(|clip| !self.chat_shareable(clip));
        let mut conversation = section(ui, right.shrink(1.), ("conversation", &me));
        let play = thread(&mut conversation, &mut self.online, &mut chat, &me, invalid);
        let initial = chat.show_friends
            && !chat.friends.loaded
            && !chat.friends.loading
            && chat.friends.problem.is_none();
        self.online.chat = chat;
        if let Some(offset) = load.or(initial.then_some(0)) {
            self.online.load_chat_friends(ctx, offset)
        }
        if let Some(id) = play {
            self.open_chat_clip(id, ctx)
        }
        self.chat_clip_picker(ctx);
    }
}
