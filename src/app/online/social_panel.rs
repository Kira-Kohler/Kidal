use super::*;
use egui::{Ui, UiBuilder, pos2};

fn centered(ui: &mut Ui, show: impl FnOnce(&mut Ui)) {
    let area = ui.available_rect_before_wrap();
    let bounds =
        Rect::from_center_size(area.center(), vec2(area.width().min(1496.0), area.height()));
    let mut child = ui.new_child(UiBuilder::new().max_rect(bounds));
    show(&mut child);
    ui.advance_cursor_after_rect(child.min_rect());
}

pub(super) fn avatar(ui: &Ui, online: &mut Online, profile: &Profile, rect: Rect) {
    if let Some(texture) = profile
        .avatar_url
        .as_deref()
        .and_then(|url| online.image_texture(ui.ctx(), url))
    {
        paint_thumbnail(ui, texture, rect, (rect.width() * 0.5) as u8);
    } else {
        let initial = profile
            .username
            .trim_start_matches('@')
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .to_string();
        ui.painter().circle_filled(
            rect.center(),
            rect.width() / 2.0,
            PANEL.lerp_to_gamma(theme::accent(), 0.24),
        );
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            initial,
            theme::bold(rect.width() * 0.39),
            TEXT,
        );
    }
}

impl MedalApp {
    pub(super) fn visitor_page(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let Some(visit) = self.online.social.visit.as_ref() else {
            return;
        };
        let (from, id, person, problem, loading) = (
            visit.from,
            visit.id.clone(),
            visit.profile.clone(),
            visit.error.clone(),
            visit.loading,
        );
        centered(ui, |ui| {
            let mut back = false;
            ui.horizontal(|ui| {
                back = theme::action(ui, Icon::Back, "Back", false).clicked();
                if loading {
                    ui.spinner();
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if refresh_button(ui, "Refresh player", loading) {
                        self.online.load_visitor(ctx);
                        self.online.load(Source::Author(id.clone()), false, ctx);
                    }
                });
            });
            if back
                || (!ctx.wants_keyboard_input()
                    && self.online.social.confirming.is_none()
                    && !egui::Popup::is_any_open(ctx)
                    && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)))
            {
                self.navigate(from);
                return;
            }
            ui.add_space(6.0);
            if let Some(problem) = problem
                && retry_error(ui, &problem)
            {
                self.online.load_visitor(ctx);
            }
            if let Some(person) = person {
                self.profile_header(ui, ctx, Some(person));
                ui.add_space(13.0);
                ui.label(RichText::new("Clips").font(theme::bold(24.0)));
                ui.add_space(4.0);
                self.clip_listing(
                    ui,
                    ctx,
                    Source::Author(id),
                    "This player has no clips to show.",
                );
            } else if loading {
                loading_row(ui, "Loading profile…");
            }
        });
    }

    pub(super) fn can_message_friend(&self, person: &Profile) -> bool {
        person.is_following == Some(true)
            && person.follows_you
            && self.auth.user.as_ref().is_some_and(|me| me.id != person.id)
            && !self.online.social.pending.contains(&person.id)
    }

    pub(super) fn follow_button(&mut self, ui: &mut Ui, person: &Profile) {
        if self.auth.user.as_ref().is_none_or(|me| me.id == person.id) {
            ui.label(RichText::new("You").color(MUTED));
            return;
        }
        let Some(following) = person.is_following else {
            ui.label(RichText::new("Unavailable").color(MUTED));
            return;
        };
        if self.online.social.pending.contains(&person.id) {
            ui.spinner();
            return;
        }
        if following {
            if theme::secondary(ui, "Unfollow").clicked() {
                self.online.social.confirming = Some(person.clone());
            }
        } else if theme::primary(
            ui,
            if person.follows_you {
                "Follow back"
            } else {
                "Follow"
            },
        )
        .clicked()
        {
            self.request_follow(person, true, ui.ctx());
        }
    }

    pub(super) fn unfollow_dialog(&mut self, ctx: &egui::Context) {
        let Some(person) = self.online.social.confirming.clone() else {
            return;
        };
        let mut confirm = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("medal-unfollow"))
            .frame(theme::surface().fill(PANEL))
            .show(ctx, |ui| {
                ui.set_width(380.0);
                ui.label(RichText::new("Unfollow on Medal?").font(theme::bold(21.0)));
                ui.add_space(4.0);
                ui.label(format!(
                    "@{} will be removed from your Following list on Medal.",
                    person.username.trim_start_matches('@')
                ));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    cancel = theme::secondary(ui, "Cancel").clicked();
                    confirm = ui
                        .add(
                            egui::Button::new(
                                RichText::new("Unfollow").font(theme::bold(14.0)).color(BG),
                            )
                            .min_size(vec2(102.0, 34.0))
                            .fill(RED)
                            .corner_radius(10),
                        )
                        .clicked();
                });
            });
        if cancel || confirm || modal.should_close() {
            self.online.social.confirming = None;
            if confirm {
                self.request_follow(&person, false, ctx);
            }
        }
    }

    pub(super) fn friends_page(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        self.online.ensure_stories(ctx);
        centered(ui, |ui| {
            self.story_tray(ui, ctx);
            ui.add_space(12.0);
            let mut next = None;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for (list, label) in [
                    (Some(PeopleList::Friends), "My friends"),
                    (Some(PeopleList::Followers), "Followers"),
                    (Some(PeopleList::Following), "Following"),
                    (None, "Recent clips"),
                ] {
                    if theme::tab(ui, label, self.online.social.active() == list).clicked() {
                        next = Some(list);
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let width = ui.available_width().min(356.0);
                    ui.allocate_ui_with_layout(
                        vec2(width, 34.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            let social = &mut self.online.social;
                            let focus = std::mem::take(&mut social.focus);
                            if theme::search_field(
                                ui,
                                &mut social.query,
                                "Search anyone on Medal",
                                width,
                                focus,
                            ) {
                                social.search_changed();
                            }
                        },
                    );
                });
            });
            if let Some(list) = next {
                self.online.social.select(list);
            }
            ui.add_space(8.0);
            if let Some(list) = self.online.social.active() {
                self.people_listing(ui, ctx, list);
            } else {
                self.clip_listing(
                    ui,
                    ctx,
                    Source::Friends,
                    "No recent clips from people you follow.",
                );
            }
        });
    }

    fn people_listing(&mut self, ui: &mut Ui, ctx: &egui::Context, list: PeopleList) {
        let now = Instant::now();
        if let Some(due) = self.online.social.due {
            if due > now && !ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                ctx.request_repaint_after(due - now);
                return;
            }
            self.online.social.due = None;
        }
        let data = &self.online.social.people;
        if !data.loaded && !data.loading && data.problem.is_none() {
            self.online.request_people(ctx, 0);
        }
        let data = &self.online.social.people;
        let (count, more, loading, problem, offset) = (
            data.items.len(),
            data.next,
            data.loading,
            data.problem.clone(),
            data.failed_offset,
        );
        if list == PeopleList::Search {
            ui.label(RichText::new("Search results").font(theme::bold(19.0)));
            ui.add_space(4.0);
        }
        if let Some(message) = &problem
            && retry_error(ui, message)
        {
            self.online.request_people(ctx, offset);
        }
        if count == 0 {
            if loading {
                loading_row(ui, "Finding people…");
            } else if problem.is_none() {
                let text = match list {
                    PeopleList::Search => "No players found. Check the Medal username.",
                    PeopleList::Followers => "No followers yet.",
                    PeopleList::Following => "Search for a player above to follow them.",
                    PeopleList::Friends => {
                        "When you follow each other on Medal, you’ll appear here."
                    }
                };
                empty_row(ui, Icon::Community, text);
            }
            return;
        }
        let cols = if ui.available_width() >= 882.0 { 2 } else { 1 };
        let rows = count.div_ceil(cols);
        let width = ui.available_width();
        let stride = width / cols as f32;
        let (area, _) =
            ui.allocate_exact_size(vec2(width, rows as f32 * 79.0 + 12.0), Sense::hover());
        let p = ui.painter();
        p.rect_filled(area, 18, PANEL.gamma_multiply(0.82));
        p.rect_stroke(
            area,
            18,
            Stroke::new(1.0_f32, Color32::from_white_alpha(26)),
            egui::StrokeKind::Inside,
        );
        if cols == 2 {
            p.vline(
                area.center().x,
                area.top() + 18.0..=area.bottom() - 18.0,
                Stroke::new(1.0_f32, LINE.gamma_multiply(0.7)),
            );
        }
        for index in 0..count {
            let at = area.min
                + vec2(
                    (index % cols) as f32 * stride,
                    6.0 + (index / cols) as f32 * 79.0,
                );
            let rect = Rect::from_min_size(at, vec2(stride, 79.0)).shrink2(vec2(9.0, 3.0));
            if ui.is_rect_visible(rect) {
                let person = self.online.social.people.items[index].clone();
                self.person_row(ui, ctx, rect, &person);
            }
        }
        if loading {
            loading_row(ui, "Loading players…");
        } else if let Some(offset) = more
            && problem.is_none()
        {
            ui.vertical_centered(|ui| {
                if theme::secondary(ui, "Show more people").clicked() {
                    self.online.request_people(ctx, offset);
                }
            });
        }
    }

    fn person_row(&mut self, ui: &mut Ui, ctx: &egui::Context, row: Rect, person: &Profile) {
        let p = ui.painter();
        let id = ui.id().with(("person", &person.id));
        let can_message = self.can_message_friend(person);
        let actions_width = if can_message { 166.0 } else { 125.0 };
        let profile_rect = Rect::from_min_max(row.min, row.max - vec2(actions_width, 0.0));
        let avatar_rect =
            Rect::from_center_size(row.left_center() + vec2(38.0, 0.0), Vec2::splat(46.0));
        let profile_hit = if person.has_story {
            Rect::from_min_max(profile_rect.min + vec2(68.0, 0.0), profile_rect.max)
        } else {
            profile_rect
        };
        let response = ui
            .interact(profile_hit, id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(format!("View @{}", person.username));
        if response.hovered() || response.has_focus() {
            p.rect_filled(row, 12, HOVER);
        }
        avatar(ui, &mut self.online, person, avatar_rect);
        if person.has_story {
            p.circle_stroke(
                avatar_rect.center(),
                26.0,
                Stroke::new(2.0_f32, theme::accent()),
            );
            if ui
                .interact(avatar_rect.expand(4.0), id.with("story"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Watch story")
                .clicked()
            {
                self.watch_story(person, ctx);
            }
        }
        let text = profile_rect.min + vec2(78.0, 14.0);
        let size = vec2((profile_rect.width() - 80.0).max(10.0), 22.0);
        self.online.badged_name(
            ui,
            Rect::from_min_size(text, size),
            &format!("@{}", person.username.trim_start_matches('@')),
            theme::bold(16.0),
            TEXT,
            &person.badges,
        );
        let relationship = match (person.is_following, person.follows_you) {
            (Some(true), true) => "Friends",
            (_, true) => "Follows you",
            (Some(true), false) => "Following",
            _ => "",
        };
        let followers = person.followers.map(|count| {
            format!(
                "{} {}",
                compact_count(count),
                if count == 1 { "follower" } else { "followers" }
            )
        });
        let details = match (relationship, followers) {
            ("", _) if !person.description.trim().is_empty() => person
                .description
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
            ("", Some(count)) => count,
            (_, Some(count)) => format!("{relationship}  ·  {count}"),
            (_, None) => relationship.to_owned(),
        };
        theme::clipped_text(
            p,
            Rect::from_min_size(text + vec2(0.0, 23.0), size),
            &details,
            FontId::proportional(13.0),
            MUTED,
        );
        let action = Rect::from_min_max(
            pos2(profile_rect.right(), row.top()),
            row.max - vec2(14.0, 0.0),
        );
        let mut button = ui.new_child(
            UiBuilder::new()
                .id_salt(id.with("action"))
                .max_rect(action)
                .layout(Layout::right_to_left(Align::Center)),
        );
        self.follow_button(&mut button, person);
        if can_message
            && theme::icon_button(&mut button, Icon::Chat, "Message", 34.0, theme::accent())
                .clicked()
        {
            self.message_friend(person, ctx);
        }
        if response.clicked() {
            self.visit_person(person.id.clone(), ctx);
        }
    }

    pub(super) fn add_story_clip(&mut self, clip: &RemoteClip, ctx: &egui::Context) {
        if self.owns_clip(clip)
            && !self.online.story_pending
            && !self.online.deleting.contains(&clip.id)
        {
            let id = clip.id.clone();
            self.online.story_pending = self
                .online
                .job(ctx, move |api| Event::Story(api.add_to_story(&[id])));
        }
    }

    pub(super) fn story_picker_dialog(&mut self, ctx: &egui::Context) {
        if !self.online.social.story_picker {
            return;
        }
        if self
            .online
            .collections
            .get(&Source::Profile)
            .is_none_or(|c| !c.loading && !c.loaded && c.problem.is_none())
        {
            self.online.load(Source::Profile, false, ctx);
        }
        let data = self.online.collections.entry(Source::Profile).or_default();
        let (loading, problem, more, failed_more) = (
            data.loading,
            data.problem.clone(),
            data.next.is_some(),
            data.failed_more,
        );
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("pick-story-clip"))
            .frame(theme::surface().fill(PANEL))
            .show(ctx, |ui| {
                ui.set_width(510.0_f32.min(ctx.content_rect().width() - 90.0));
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Add to your story").font(theme::bold(21.0)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        close = theme::icon_button(ui, Icon::Close, "Close", 30.0, MUTED).clicked();
                    });
                });
                ui.label(
                    RichText::new("Choose a public clip to share on your Medal story.")
                        .color(MUTED),
                );
                ui.add_space(8.0);
                egui::ScrollArea::vertical()
                    .id_salt("story-picker-clips")
                    .max_height(ctx.content_rect().height() * 0.55)
                    .show(ui, |ui| {
                        let mut count = 0;
                        for index in 0..self.online.collections[&Source::Profile].clips.len() {
                            let clip = &self.online.collections[&Source::Profile].clips[index];
                            if !self.owns_clip(clip)
                                || clip.privacy != 0
                                || self.online.deleting.contains(&clip.id)
                            {
                                continue;
                            }
                            count += 1;
                            let (row, _) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 60.0),
                                Sense::hover(),
                            );
                            if !ui.is_rect_visible(row) {
                                continue;
                            }
                            let clip = clip.clone();
                            let preview = Rect::from_center_size(
                                row.left_center() + vec2(48.0, 0.0),
                                vec2(96.0, 54.0),
                            );
                            self.online.image(
                                ui,
                                clip.thumbnail_url.as_deref(),
                                preview,
                                Icon::Play,
                            );
                            theme::clipped_text(
                                ui.painter(),
                                Rect::from_min_max(
                                    row.left_top() + vec2(108.0, 0.0),
                                    row.right_bottom() - vec2(124.0, 0.0),
                                ),
                                &clip.title,
                                theme::bold(15.0),
                                TEXT,
                            );
                            let mut button = ui.new_child(
                                UiBuilder::new()
                                    .id_salt(("story-add", &clip.id))
                                    .max_rect(Rect::from_min_max(
                                        row.right_top() - vec2(118.0, 0.0),
                                        row.max,
                                    ))
                                    .layout(Layout::right_to_left(Align::Center)),
                            );
                            if theme::secondary(&mut button, "Add to story").clicked() {
                                self.add_story_clip(&clip, ctx);
                                close = true;
                            }
                        }
                        if loading {
                            loading_row(ui, "Loading clips…");
                        } else if let Some(message) = &problem {
                            if retry_error(ui, message) {
                                self.online.load(Source::Profile, failed_more, ctx);
                            }
                        } else if more {
                            if theme::secondary(ui, "Load more clips").clicked() {
                                self.online.load(Source::Profile, true, ctx);
                            }
                        } else if count == 0 {
                            ui.label("You don’t have any public clips here yet.");
                        }
                    });
            });
        if close || modal.should_close() {
            self.online.social.story_picker = false;
        }
    }

    fn story_tray(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let tray = &self.online.social.tray;
        let (loading, problem, offset, next) = (
            tray.loading,
            tray.problem.clone(),
            tray.failed_offset,
            tray.next,
        );
        let mine = self.online.profile.clone();
        let owner = mine.as_ref().map(|p| p.id.as_str());
        let mut stories: Vec<_> = tray
            .items
            .iter()
            .filter(|s| Some(s.user.id.as_str()) != owner)
            .cloned()
            .collect();
        if let Some(mut person) = mine {
            if let Some(own) = tray.items.iter().find(|s| s.user.id == person.id) {
                person.has_story = true;
                stories.insert(
                    0,
                    Story {
                        user: person,
                        recommended: false,
                        ..own.clone()
                    },
                );
            } else {
                let count = usize::from(person.has_story);
                stories.insert(
                    0,
                    Story {
                        user: person,
                        count,
                        ..Default::default()
                    },
                );
            }
        }
        let me = self.auth.user.as_ref().map(|p| p.id.clone());
        let active = stories.iter().any(|s| s.count > 0);
        egui::Frame::new()
            .fill(PANEL.gamma_multiply(0.7))
            .stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(26)))
            .corner_radius(18)
            .inner_margin(egui::Margin::symmetric(20, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if !active && !loading && problem.is_none() && next.is_none() {
                    ui.horizontal(|ui| {
                        if let Some(own) = stories.first() {
                            self.story_avatar(ui, ctx, own, true);
                        }
                        ui.add_space(6.0);
                        ui.vertical(|ui| {
                            ui.label(RichText::new("Stories").font(theme::bold(20.0)));
                            ui.label(
                                RichText::new("No active stories from your friends right now.")
                                    .color(MUTED),
                            );
                        });
                    });
                    return;
                }
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Stories").font(theme::bold(20.0)));
                    if loading {
                        ui.spinner();
                    }
                    if let Some(error) = &problem
                        && retry_error(ui, error)
                    {
                        self.online.request_stories(ctx, offset);
                    }
                    if stories
                        .first()
                        .is_some_and(|s| Some(&s.user.id) == me.as_ref() && s.count > 0)
                    {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if !self.online.story_pending
                                && theme::secondary(ui, "Add to story").clicked()
                            {
                                self.online.social.story_picker = true;
                            }
                        });
                    }
                });
                ui.add_space(3.0);
                egui::ScrollArea::horizontal()
                    .id_salt("medal-stories")
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for story in &stories {
                                let own = Some(&story.user.id) == me.as_ref();
                                self.story_avatar(ui, ctx, story, own);
                            }
                            if let Some(offset) = next
                                && !loading
                                && problem.is_none()
                                && theme::secondary(ui, "More stories").clicked()
                            {
                                self.online.request_stories(ctx, offset);
                            }
                        });
                    });
            });
    }

    fn story_avatar(&mut self, ui: &mut Ui, ctx: &egui::Context, story: &Story, own: bool) {
        let (rect, response) = ui.allocate_exact_size(vec2(88.0, 92.0), Sense::click());
        if !ui.is_rect_visible(rect) {
            return;
        }
        let empty = own && story.count == 0;
        let label = if own {
            "Your story"
        } else {
            &story.user.username
        };
        let tooltip = if empty {
            "Add a clip to your story".to_owned()
        } else {
            format!(
                "{}{} · {} {}",
                if story.recommended {
                    "Suggested · "
                } else {
                    ""
                },
                label,
                story.count,
                if story.count == 1 { "clip" } else { "clips" }
            )
        };
        let response = response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tooltip);
        let photo = Rect::from_center_size(rect.center_top() + vec2(0.0, 34.0), Vec2::splat(56.0));
        let p = ui.painter();
        let hot = response.hovered() || response.has_focus();
        let color = if hot {
            TEXT
        } else if empty || story.viewed {
            LINE
        } else {
            theme::accent()
        };
        p.circle_stroke(photo.center(), 31.0, Stroke::new(2.5_f32, color));
        let mut person = story.user.clone();
        if person.avatar_url.is_none() {
            person.avatar_url = story
                .first
                .as_ref()
                .and_then(|clip| clip.thumbnail_url.clone());
        }
        avatar(ui, &mut self.online, &person, photo);
        if empty {
            let at = photo.right_bottom() - vec2(6.0, 6.0);
            p.circle_filled(at, 12.0, BG);
            p.circle_filled(at, 10.0, theme::accent());
            p.text(
                at,
                Align2::CENTER_CENTER,
                "+",
                theme::bold(17.0),
                theme::contrast(theme::accent()),
            );
        }
        let name = p.layout_no_wrap(
            label.to_string(),
            theme::bold(13.0),
            if hot { TEXT } else { MUTED },
        );
        let origin = rect.center_top() + vec2(-name.size().x.min(rect.width()) / 2.0, 71.0);
        if name.size().x > rect.width() {
            theme::clipped_text(
                p,
                Rect::from_min_size(origin, vec2(rect.width(), name.size().y)),
                label,
                theme::bold(13.0),
                MUTED,
            );
        } else {
            p.galley(origin, name, TEXT);
        }
        if response.clicked() {
            if empty {
                self.online.social.story_picker = !self.online.story_pending;
            } else {
                self.watch_story(&story.user, ctx);
            }
        }
    }
}
