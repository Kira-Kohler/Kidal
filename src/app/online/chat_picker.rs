use super::*;

impl MedalApp {
    pub(super) fn chat_clip_picker(&mut self, ctx: &egui::Context) {
        if !self.online.chat.picking_clip {
            return;
        }
        let Some(me) = self
            .auth
            .user
            .as_ref()
            .map(|user| user.id.clone())
            .filter(|id| !id.is_empty())
        else {
            self.online.chat.picking_clip = false;
            return;
        };
        let profile = self.online.collections.entry(Source::Profile).or_default();
        if !profile.loaded && !profile.loading && profile.problem.is_none() {
            self.online.load(Source::Profile, false, ctx);
        }
        let mut query = self.online.chat.clip_query.clone();
        let mut cancel = false;
        let mut selected = None;
        let modal = egui::Modal::new(egui::Id::new(("chat-clip-picker", &me)))
            .frame(theme::surface().fill(PANEL))
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 90.0).clamp(280.0, 570.0));
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Attach a clip").font(theme::bold(21.0)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        cancel =
                            theme::icon_button(ui, Icon::Close, "Close", 30.0, MUTED).clicked();
                    });
                });
                ui.label(
                    RichText::new("Choose a published Medal clip to add to your draft.")
                        .color(MUTED),
                );
                ui.add_space(6.0);
                let changed =
                    theme::search(ui, &mut query, "Search your clips", ui.available_width());
                let search = query.trim().to_lowercase();
                let data = &self.online.collections[&Source::Profile];
                let loading = data.loading || !data.loaded && self.online.connecting;
                let problem = data.problem.clone();
                let more = data.next.is_some();
                let failed_more = data.failed_more;
                let indices: Vec<_> = data
                    .clips
                    .iter()
                    .enumerate()
                    .filter_map(|(index, clip)| {
                        (clip.author_id == me
                            && !self.online.deleted.contains(&clip.id)
                            && !self.online.deleting.contains(&clip.id)
                            && !self.share.is_updating_clip(&clip.id)
                            && (search.is_empty()
                                || clip.title.to_lowercase().contains(&search)
                                || clip.description.to_lowercase().contains(&search))
                            && crate::medal_api::chat::can_attach(clip, &me))
                        .then_some(index)
                    })
                    .collect();
                let unlisted = indices.iter().any(|&index| data.clips[index].privacy == 1);
                ui.add_space(6.0);
                if indices.is_empty() {
                    if loading {
                        loading_row(ui, "Loading your clips…");
                    } else if problem.is_none() {
                        let message = if !data.loaded && self.online.api.is_none() {
                            "Connect to Medal to load your clips."
                        } else if more {
                            "No matches in the clips loaded so far."
                        } else if !search.is_empty() {
                            "No published clips match your search."
                        } else {
                            "No clips to attach yet. Publish a clip from Sharing first."
                        };
                        ui.label(RichText::new(message).color(MUTED));
                    }
                } else {
                    let mut scroll = egui::ScrollArea::vertical()
                        .id_salt(("chat-clip-results", &me))
                        .max_height((ctx.content_rect().height() - 265.0).clamp(90.0, 440.0))
                        .auto_shrink([false, true]);
                    if changed {
                        scroll = scroll.vertical_scroll_offset(0.0);
                    }
                    scroll.show_rows(ui, 66.0, indices.len(), |ui, range| {
                        for &index in &indices[range] {
                            let clip =
                                self.online.collections[&Source::Profile].clips[index].clone();
                            if self.chat_clip_row(ui, &clip) {
                                selected = Some(clip);
                            }
                        }
                    });
                }
                if unlisted {
                    ui.label(
                        RichText::new("Anyone with an unlisted link can watch the clip.")
                            .size(13.0)
                            .color(theme::accent()),
                    );
                }
                if let Some(message) = &problem {
                    ui.add(egui::Label::new(RichText::new(message).color(RED)).truncate())
                        .on_hover_text(message);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if theme::secondary(ui, "From this PC")
                        .on_hover_text("Choose a local clip in Sharing, then create a Medal link")
                        .clicked()
                    {
                        cancel = true;
                        self.choose_local_chat_clip();
                    }
                    if loading {
                        if !indices.is_empty() {
                            loading_row(ui, "Loading clips…");
                        }
                    } else if problem.is_some() {
                        if theme::secondary(ui, "Try again").clicked() {
                            self.online.load(Source::Profile, failed_more, ctx);
                        }
                    } else if more && theme::secondary(ui, "Load more clips").clicked() {
                        self.online.load(Source::Profile, true, ctx);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        cancel |= theme::secondary(ui, "Cancel").clicked();
                    });
                });
            });
        if cancel || modal.should_close() {
            self.online.chat.picking_clip = false;
        } else if let Some(clip) = selected {
            self.attach_chat_clip(clip);
        } else {
            self.online.chat.clip_query = query;
        }
    }

    fn chat_clip_row(&mut self, ui: &mut egui::Ui, clip: &RemoteClip) -> bool {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 66.0), Sense::hover());
        let response = ui
            .interact(
                row,
                ui.id().with(("chat-attachment", &clip.id)),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(crate::emoji::display_text(&clip.title).as_ref());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                true,
                format!("Attach {}", clip.title),
            )
        });
        let hot = response.hovered() || response.has_focus();
        if hot {
            ui.painter().rect_filled(row, 10, HOVER);
        }
        let preview = Rect::from_center_size(row.left_center() + vec2(54.0, 0.0), vec2(96.0, 54.0));
        self.online
            .image(ui, clip.thumbnail_url.as_deref(), preview, Icon::Play);
        let button = Rect::from_center_size(row.right_center() - vec2(46.0, 0.0), vec2(76.0, 32.0));
        let text = Rect::from_min_max(
            preview.left_top() + vec2(108.0, 4.0),
            button.left_bottom() - vec2(10.0, 0.0),
        );
        theme::clipped_text(
            ui.painter(),
            Rect::from_min_size(text.min, vec2(text.width(), 23.0)),
            &clip.title,
            theme::bold(15.0),
            TEXT,
        );
        let (label, color) = if clip.privacy == 1 {
            ("Unlisted", theme::accent())
        } else {
            ("Public", MUTED)
        };
        theme::clipped_text(
            ui.painter(),
            Rect::from_min_size(text.min + vec2(0.0, 24.0), vec2(text.width(), 20.0)),
            label,
            FontId::proportional(13.0),
            color,
        );
        theme::glass(ui, button, 10, false, hot);
        ui.painter().text(
            button.center(),
            Align2::CENTER_CENTER,
            "Attach",
            theme::bold(14.0),
            TEXT,
        );
        response.clicked()
    }
}
