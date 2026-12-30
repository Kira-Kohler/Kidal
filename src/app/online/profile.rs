use super::*;
use egui::{CornerRadius, Mesh, StrokeKind, Ui, UiBuilder, pos2};

const PROFILE_BG: Color32 = Color32::from_rgb(24, 35, 54);

fn default_cover(ui: &Ui) -> egui::TextureHandle {
    theme::texture(ui, "kidal.profile.cover", || {
        let mut art = image::load_from_memory(include_bytes!("../../../assets/Profile.png"))
            .expect("Invalid embedded profile cover");
        let limit = ui.input(|input| input.max_texture_side) as u32;
        if art.width().max(art.height()) > limit {
            art = art.thumbnail(limit, limit);
        }
        let art = art.into_rgb8();
        egui::ColorImage::from_rgb([art.width() as usize, art.height() as usize], art.as_raw())
    })
}

fn cover(ui: &Ui, rect: Rect, texture: &egui::TextureHandle, personal: bool) {
    let p = ui.painter();
    let width = if personal {
        let aspect = texture.aspect_ratio();
        (rect.height() * aspect).clamp(rect.width() * 0.61, rect.width() - 22.0)
    } else {
        (rect.width() * 0.665).min(rect.height() * 3.48)
    };
    let art = Rect::from_min_max(rect.right_top() - vec2(width, 0.0), rect.max);
    let crop = browser::cover_uv(texture.size_vec2(), art.size());
    let offset = if personal {
        0.0
    } else {
        0.16 * (1.0 - crop.width())
    };
    egui::Image::new(texture)
        .uv(crop.translate(vec2(offset, 0.0)))
        .corner_radius(CornerRadius {
            ne: 22,
            se: 22,
            ..Default::default()
        })
        .paint_at(ui, art);
    let mut fade = Mesh::default();
    let stops = if personal {
        let local = |fraction: f32| 1.0 - (1.0 - fraction) * rect.width() / width;
        [
            (0.0, 1.0),
            (local(0.42), 0.91),
            (local(0.53), 0.73),
            (local(0.7), 0.0),
        ]
    } else {
        [(0.0, 1.0), (0.18, 0.94), (0.32, 0.7), (0.49, 0.0)]
    };
    for (offset, opacity) in stops {
        let x = art.left() + offset * width;
        let color = PROFILE_BG.gamma_multiply(opacity);
        fade.colored_vertex(pos2(x, art.top()), color);
        fade.colored_vertex(pos2(x, art.bottom()), color);
        let n = fade.vertices.len() as u32;
        if n >= 4 {
            fade.add_triangle(n - 4, n - 3, n - 2);
            fade.add_triangle(n - 2, n - 3, n - 1);
        }
    }
    p.add(fade);
}

fn stat(ui: &mut Ui, count: Option<u64>, label: &str, clickable: bool) -> bool {
    let value = match count {
        Some(n) if n >= 10_000 => compact_count(n),
        Some(n) => n.to_string(),
        None => "—".into(),
    };
    let rect = ui
        .vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.label(RichText::new(value).font(theme::bold(20.0)))
                .on_hover_text(count.map_or_else(|| "Count unavailable".into(), |n| n.to_string()));
            ui.label(RichText::new(label).size(13.0).color(MUTED));
        })
        .response
        .rect;
    if !clickable {
        return false;
    }
    let response = ui
        .interact(rect, ui.id().with(label), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!("View {}", label.to_lowercase()));
    if response.hovered() || response.has_focus() {
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() + 2.0,
            Stroke::new(1.5_f32, theme::accent()),
        );
    }
    response.clicked()
}

impl MedalApp {
    pub(in crate::app) fn account_page(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        if self.auth.user.is_none() {
            self.recorder_login(ui);
            return;
        }
        let available = ui.available_rect_before_wrap();
        let area = Rect::from_center_size(
            available.center(),
            vec2(available.width().min(1496.0), available.height()),
        );
        let mut page = ui.new_child(UiBuilder::new().id_salt("medal-profile").max_rect(area));
        if self.online_status(&mut page, ctx) {
            ui.advance_cursor_after_rect(page.min_rect());
            return;
        }
        self.profile_header(&mut page, ctx, None);
        if let Some(problem) = &self.online.problem {
            if self.online.editing {
                page.colored_label(RED, problem);
            } else if retry_error(&mut page, problem) {
                self.online.load_profile(ctx);
            }
        }
        page.add_space(13.0);
        self.profile_clips(&mut page, ctx);
        ui.advance_cursor_after_rect(page.min_rect());
    }

    pub(super) fn profile_header(
        &mut self,
        ui: &mut Ui,
        ctx: &egui::Context,
        visitor: Option<Profile>,
    ) {
        let Some(user) = self.auth.user.as_ref() else {
            return;
        };
        let width = ui.available_width();
        let roomy = width > 1160.0;
        let mine = visitor.is_none();
        let editing = mine && self.online.editing && self.online.profile.is_some();
        let profile = visitor.or_else(|| self.online.profile.clone());
        let badges = profile.as_ref().map_or(&[][..], |p| p.badges.as_ref());
        let badge_height = if badges.is_empty() { 0.0 } else { 35.0 };
        let height = if editing {
            308.0
        } else {
            (width * 0.21).clamp(222.0 + badge_height, 308.0 + badge_height)
        };
        let (head, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let banner = profile.as_ref().and_then(|p| p.banner_url.as_deref());
        let p = ui.painter();
        p.rect_filled(head, 22, PROFILE_BG);
        if let Some(address) = banner {
            if let Some(texture) = self.online.image_texture(ctx, address) {
                cover(ui, head, texture, true);
            }
        } else if profile.is_some() {
            cover(ui, head, &default_cover(ui), false);
        }
        p.rect_stroke(
            head,
            22,
            Stroke::new(1.0_f32, Color32::from_white_alpha(37)),
            StrokeKind::Inside,
        );
        let margin = if roomy { 42.0 } else { 26.0 };
        let avatar_size = if roomy { 106.0 } else { 82.0 };
        let name = profile
            .as_ref()
            .map_or(user.username.as_str(), |p| &p.username);
        let url = profile
            .as_ref()
            .and_then(|p| p.avatar_url.as_deref())
            .or(if mine {
                user.avatar_url.as_deref()
            } else {
                None
            });
        let text_x = head.left() + margin + avatar_size + if roomy { 32.0 } else { 24.0 };
        let text_width = (head.left() + width * 0.55 - text_x).clamp(350.0, 580.0);
        let bio = profile.as_ref().map_or("", |p| p.description.trim());
        let summary = if !editing && !bio.is_empty() {
            let mut job = egui::text::LayoutJob::simple(
                crate::emoji::display_text(bio).into_owned(),
                FontId::proportional(15.0),
                TEXT,
                text_width,
            );
            job.wrap.max_rows = 2;
            Some(ui.painter().layout_job(job))
        } else {
            None
        };
        let gap = if roomy { 20.0 } else { 14.0 };
        let info_height = if editing {
            250.0
        } else {
            40.0 + badge_height
                + summary.as_ref().map_or(0.0, |text| text.size().y + 4.0)
                + gap * 2.0
                + 46.0
                + 36.0
        };
        let y = head.center().y - info_height / 2.0;
        let avatar = Rect::from_min_size(
            pos2(head.left() + margin, y + 6.0),
            Vec2::splat(avatar_size),
        );
        p.circle_stroke(
            avatar.center(),
            avatar_size / 2.0 + 4.0,
            Stroke::new(2.0_f32, theme::accent()),
        );
        if let Some(texture) = url.and_then(|address| self.online.image_texture(ctx, address)) {
            paint_thumbnail(ui, texture, avatar, (avatar_size / 2.0) as u8);
        } else {
            p.circle_filled(
                avatar.center(),
                avatar_size / 2.0,
                PROFILE_BG.lerp_to_gamma(theme::accent(), 0.19),
            );
            let initial = name
                .trim_start_matches('@')
                .chars()
                .next()
                .unwrap_or('?')
                .to_uppercase()
                .to_string();
            p.text(
                avatar.center(),
                Align2::CENTER_CENTER,
                initial,
                theme::bold(avatar_size * 0.44),
                TEXT,
            );
        }
        let handle = format!("@{}", name.trim_start_matches('@'));
        let content = Rect::from_min_size(pos2(text_x, y), vec2(text_width, info_height));
        if !editing
            && let Some(person) = profile.as_ref().filter(|p| p.has_story)
            && ui
                .interact(avatar, ui.id().with("profile-story"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Watch story")
                .clicked()
        {
            self.watch_story(person, ctx);
        }
        let mut info = ui.new_child(
            UiBuilder::new()
                .id_salt("profile-details")
                .max_rect(content),
        );
        let ui = &mut info;
        if editing {
            self.profile_editor(ui, ctx);
            return;
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.spacing_mut().interact_size.y = 18.0;
        let (title, response) = ui.allocate_exact_size(vec2(text_width, 40.0), Sense::hover());
        theme::clipped_text(
            ui.painter(),
            title,
            &handle,
            theme::bold(if roomy { 34.0 } else { 30.0 }),
            TEXT,
        );
        response.on_hover_text(handle);
        if !badges.is_empty() {
            ui.add_space(4.0);
            self.online.profile_badges(ui, badges);
            ui.add_space(3.0);
        }
        if let Some(text) = summary {
            ui.add_space(4.0);
            let (rect, response) = ui.allocate_exact_size(text.size(), Sense::hover());
            if text.elided {
                response.on_hover_text(crate::emoji::display_text(bio));
            }
            ui.painter().galley(rect.min, text, TEXT);
        }
        ui.add_space(gap);
        if let Some(profile) = &profile {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = if roomy { 44.0 } else { 30.0 };
                let count = profile.clips.unwrap_or_else(|| {
                    if mine {
                        self.online.cloud_clip_count() as u64
                    } else {
                        self.online
                            .collections
                            .get(&Source::Author(profile.id.clone()))
                            .map_or(0, |c| c.clips.len()) as u64
                    }
                });
                stat(
                    ui,
                    Some(count),
                    if profile.clips.is_some() {
                        "Clips"
                    } else {
                        "Loaded clips"
                    },
                    false,
                );
                if stat(ui, profile.followers, "Followers", mine) {
                    self.open_people(PeopleList::Followers);
                }
                if stat(ui, profile.following, "Following", mine) {
                    self.open_people(PeopleList::Following);
                }
            });
        } else if self.online.profile_loading {
            loading_row(ui, "Loading profile…");
        } else if self.online.problem.is_none() && theme::secondary(ui, "Load profile").clicked() {
            self.online.load_profile(ctx);
        }
        ui.add_space(gap);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if !mine && let Some(person) = &profile {
                if self.can_message_friend(person)
                    && theme::action(ui, Icon::Chat, "Message", true).clicked()
                {
                    self.message_friend(person, ctx);
                }
                self.follow_button(ui, person);
                if person.has_story && theme::action(ui, Icon::Play, "Watch story", false).clicked()
                {
                    self.watch_story(person, ctx);
                } else if !person.has_story && person.follows_you {
                    ui.label(RichText::new("Follows you").color(MUTED));
                }
                return;
            }
            if let Some(profile) = &profile
                && theme::action(ui, Icon::Edit, "Edit profile", true).clicked()
            {
                self.online.username.clone_from(&profile.username);
                self.online.description.clone_from(&profile.description);
                self.online.editing = true;
            }
            if theme::action(ui, Icon::Albums, "Medal albums", false).clicked() {
                self.online.select_medal_albums(true);
                self.navigate(Page::Albums);
            }
            ui.add_space(6.0);
            if ui
                .add_enabled(
                    !self.share.is_uploading() && !self.online.saving,
                    egui::Link::new(
                        RichText::new("Sign out")
                            .font(theme::bold(14.0))
                            .color(MUTED),
                    ),
                )
                .clicked()
            {
                self.auth.logout();
            }
        });
    }

    fn profile_editor(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.spacing_mut().interact_size.y = 18.0;
        ui.label(RichText::new("Edit profile").font(theme::bold(25.0)));
        ui.add_enabled_ui(!self.online.saving, |ui| {
            ui.label(RichText::new("Username").font(theme::bold(14.0)));
            ui.add(
                egui::TextEdit::singleline(&mut self.online.username)
                    .char_limit(100)
                    .margin(Vec2::splat(9.0))
                    .desired_width(f32::INFINITY),
            );
            ui.horizontal(|ui| {
                ui.label(RichText::new("About you").font(theme::bold(14.0)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("{}/1000", self.online.description.chars().count()))
                            .size(13.0)
                            .color(MUTED),
                    );
                });
            });
            egui::ScrollArea::vertical()
                .id_salt("profile-bio")
                .max_height(76.0)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut self.online.description)
                            .char_limit(1000)
                            .margin(Vec2::splat(9.0))
                            .desired_rows(3)
                            .desired_width(f32::INFINITY),
                    );
                });
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                let ready = (3..=100).contains(&self.online.username.trim().chars().count())
                    && !self.online.username.chars().any(char::is_control);
                if ui
                    .add_enabled_ui(ready, |ui| {
                        theme::primary(
                            ui,
                            if self.online.saving {
                                "Saving…"
                            } else {
                                "Save to Medal"
                            },
                        )
                    })
                    .inner
                    .clicked()
                {
                    self.online.save_profile(ctx);
                }
                if theme::secondary(ui, "Cancel").clicked() {
                    self.online.editing = false;
                    self.online.problem = None;
                }
            });
        });
    }

    fn profile_clips(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let clips = self.online.collections.entry(Source::Profile).or_default();
        let empty = clips.loaded
            && clips.clips.is_empty()
            && !clips.loading
            && clips.problem.is_none()
            && clips.next.is_none();
        let busy = clips.loading || self.online.profile_loading || self.online.saving;
        let mut refresh = false;
        let mut find = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Your clips").font(theme::bold(24.0)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                refresh = refresh_button(ui, "Refresh profile and clips", busy);
                find = theme::action(ui, Icon::Search, "Find friends", false).clicked();
                if !empty {
                    let width = ui.available_width().min(310.0);
                    ui.allocate_ui_with_layout(
                        vec2(width, 34.0),
                        Layout::left_to_right(Align::Center),
                        |ui| theme::search(ui, &mut clips.query, "Search your clips", width),
                    );
                }
            });
        });
        if find {
            self.open_people(PeopleList::Search);
        }
        if refresh {
            self.refresh_online(ctx);
        }
        ui.add_space(4.0);
        if empty {
            ui.add_space(18.0);
            ui.vertical_centered(|ui| {
                browser::empty_gallery_icon(ui, Icon::Library);
                ui.label(RichText::new("Your Medal clips will appear here.").color(MUTED));
                if theme::action(ui, Icon::Share, "Share a clip", true).clicked() {
                    self.navigate(Page::Share);
                }
            });
        } else {
            self.clip_listing(
                ui,
                ctx,
                Source::Profile,
                "No clips on your Medal account yet.",
            );
        }
    }
}
