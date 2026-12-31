use super::*;
use egui::{Align2, ViewportCommand, vec2};

impl MedalApp {
    pub(super) fn leave_sign_in(&mut self) {
        use zeroize::Zeroize;
        if self.oauth.active() || self.auth.is_external_login() {
            self.oauth.close();
            self.auth.cancel_external_login();
        }
        self.password.zeroize();
        self.password_visible = false;
        self.mfa_code.zeroize();
        self.mfa_recovery = false;
    }

    pub(super) fn navigate(&mut self, page: Page) {
        self.selection = None;
        if self.page == Page::Chat && page != Page::Chat {
            self.online.leave_chat();
        }
        self.online.leave_visitor();
        if self.page != page || self.online.has_playback() {
            self.online.stop_playback();
            self.leave_sign_in();
        }
        if self.page == Page::Capture
            && page != Page::Capture
            && self.capture_section == CaptureSection::Quality
        {
            self.capture_section = CaptureSection::Recording;
        }
        self.page = page;
        self.filter_dirty = true;
        self.viewer = None;
    }

    fn nav_item(&mut self, ui: &mut egui::Ui, page: Page, icon: Icon, label: &str, width: f32) {
        let active = self.page == page && self.viewer.is_none();
        let (rect, response) = ui.allocate_exact_size(vec2(width, 38.0), Sense::click());
        let hot = response.hovered() || response.has_focus();
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, active, label)
        });
        if active || hot {
            theme::glass(ui, rect, 13, false, hot);
        }
        let color = if active || hot { TEXT } else { MUTED };
        let icon_color = match page {
            Page::Favorites => theme::accent(),
            Page::Chat if self.online.chat_unseen() || active => theme::accent(),
            Page::Capture if self.capture_in_progress() => RED,
            Page::Account if self.auth.user.is_some() => GREEN,
            _ => color,
        };
        let icon_only = width < 60.0;
        let font = theme::bold(14.0);
        let text_width = ui
            .painter()
            .layout_no_wrap(label.to_owned(), font.clone(), color)
            .size()
            .x;
        let start = if icon_only {
            rect.center().x
        } else {
            rect.left() + ((width - text_width - 25.0) * 0.5).max(8.0) + 8.0
        };
        theme::icon(
            ui.painter(),
            icon,
            Rect::from_center_size(egui::pos2(start, rect.center().y), Vec2::splat(16.0)),
            icon_color,
        );
        if !icon_only {
            theme::clipped_text(
                ui.painter(),
                Rect::from_min_max(
                    egui::pos2(start + 17.0, rect.top()),
                    rect.right_bottom() - vec2(7.0, 0.0),
                ),
                label,
                font,
                color,
            );
        }
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        let response = if icon_only || page == Page::Account {
            response.on_hover_text(label)
        } else {
            response
        };
        if response.clicked() {
            self.navigate(page);
        }
    }

    fn navigation(&mut self, ui: &mut egui::Ui, width: f32) {
        let pages = [
            (Page::Library, Icon::Library, "Library"),
            (Page::Favorites, Icon::Star, "Favorites"),
            (Page::Albums, Icon::Albums, "Albums"),
            (Page::Feed, Icon::Community, "Community"),
            (Page::Capture, Icon::Capture, "Capture"),
            (Page::Share, Icon::Share, "Sharing"),
        ];
        let label_widths = pages.map(|(_, _, label)| {
            ui.painter()
                .layout_no_wrap(label.into(), theme::bold(14.0), TEXT)
                .size()
                .x
        });
        let gap = 4.0;
        let count = pages.len() as f32;
        let labels = label_widths.iter().sum::<f32>();
        let extra = ((width - labels - gap * (count - 1.0)) / count).min(55.0);
        let compact = extra < 40.0;
        let used = if compact {
            count * 40.0
        } else {
            labels + count * extra
        } + gap * (count - 1.0);
        ui.spacing_mut().item_spacing.x = gap;
        ui.add_space(((width - used) * 0.5).max(0.0));
        for ((page, icon, label), label_width) in pages.into_iter().zip(label_widths) {
            self.nav_item(
                ui,
                page,
                icon,
                label,
                if compact { 40.0 } else { label_width + extra },
            );
        }
    }

    pub(super) fn video_operation_busy(&self) -> bool {
        self.exporting
            || self.registrations > 0
            || self.share.is_uploading()
            || self.deletion.is_busy()
            || self.copying_video
            || self.recorder.is_saving()
    }

    fn titlebar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("titlebar")
            .exact_height(64.0)
            .show_separator_line(false)
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                theme::chrome(ui, true);
                let drag =
                    ui.interact(ui.max_rect(), ui.id().with("drag"), Sense::click_and_drag());
                let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                if drag.drag_started() {
                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }
                if drag.double_clicked() {
                    ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
                }
                let width = ui.available_width();
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(if width >= 1120.0 { 32.0 } else { 20.0 });
                    let (r, brand) = ui.allocate_exact_size(vec2(122.0, 42.0), Sense::click());
                    theme::wordmark(ui.painter(), r);
                    if !self.setup.is_active() {
                        if brand
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text("Open library")
                            .clicked()
                        {
                            self.navigate(Page::Library);
                        }
                        let account_width = if width >= 1220.0 { 115.0 } else { 38.0 };
                        ui.add_space(12.0);
                        let nav_width = (ui.available_width() - account_width - 244.0).max(0.0);
                        self.navigation(ui, nav_width);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            self.window_buttons(ui, ctx, maximized);
                            ui.add_space(12.0);
                            let (line, _) = ui.allocate_exact_size(vec2(1.0, 23.0), Sense::hover());
                            ui.painter().vline(
                                line.center().x,
                                line.y_range(),
                                Stroke::new(1.0_f32, LINE),
                            );
                            ui.add_space(12.0);
                            let label = self
                                .auth
                                .user
                                .as_ref()
                                .map(|user| user.username.clone())
                                .unwrap_or_else(|| "Profile".into());
                            self.nav_item(ui, Page::Account, Icon::User, &label, account_width);
                            ui.add_space(4.0);
                            self.nav_item(ui, Page::Settings, Icon::Settings, "Settings", 38.0);
                            ui.add_space(4.0);
                            self.nav_item(ui, Page::Chat, Icon::Chat, "Messages", 38.0);
                        });
                    } else {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            self.window_buttons(ui, ctx, maximized)
                        });
                    }
                });
            });
    }

    fn window_buttons(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, maximized: bool) {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(12.0);
        let close_hint = if self.tray.as_ref().is_some_and(|tray| tray.available()) {
            "Close to system tray"
        } else {
            "Exit Kidal"
        };
        if theme::icon_button(ui, Icon::Close, close_hint, 35.0, MUTED).clicked() {
            if self.tray.as_ref().is_some_and(|tray| tray.available()) {
                self.hide_in_tray(ctx);
            } else {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
        if theme::icon_button(
            ui,
            if maximized {
                Icon::Restore
            } else {
                Icon::Maximize
            },
            if maximized { "Restore" } else { "Maximize" },
            35.0,
            MUTED,
        )
        .clicked()
        {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        }
        if theme::icon_button(ui, Icon::Minimize, "Minimize", 35.0, MUTED).clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
    }

    fn capture_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("capture_bar")
            .exact_height(50.0)
            .show_separator_line(false)
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                theme::chrome(ui, false);
                let replay = self.replay_buffer();
                let capturing = self.capture_in_progress();
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.add_space(24.0);
                    let status = replay
                        .map_or_else(|| self.capture_status().to_owned(), ReplayBuffer::title);
                    let hint = replay.map_or_else(
                        || "Capture settings".to_owned(),
                        |buffer| format!("{}\nOpen capture settings.", buffer.hint()),
                    );
                    let (dot, _) = ui.allocate_exact_size(Vec2::splat(9.0), Sense::hover());
                    let color = if capturing {
                        RED
                    } else if self.capture_starting {
                        theme::accent()
                    } else if self.recording_active() {
                        GREEN
                    } else {
                        MUTED
                    };
                    ui.painter().circle_filled(dot.center(), 4.0, color);
                    if ui
                        .add(
                            egui::Label::new(
                                RichText::new(status).font(theme::bold(14.0)).color(TEXT),
                            )
                            .sense(Sense::click()),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(hint)
                        .clicked()
                    {
                        self.capture_section = CaptureSection::Recording;
                        self.navigate(Page::Capture);
                    }
                    if ui.available_width() > 610.0 {
                        ui.add_space(8.0);
                        let capture = &self.config.capture;
                        let source = if self.config.use_medal_engine {
                            "Game"
                        } else {
                            "Desktop"
                        };
                        let mut details = format!(
                            "{source}   ·   {}   ·   {} fps",
                            resolution_label(capture.height),
                            capture.fps
                        );
                        if replay.is_none() {
                            details.push_str(&format!("   ·   {} s", capture.duration_seconds));
                        }
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                        theme::icon(
                            ui.painter(),
                            if capture.has_audio() {
                                Icon::Speaker
                            } else {
                                Icon::Mute
                            },
                            r,
                            MUTED,
                        );
                        ui.label(RichText::new(details).size(13.0).color(MUTED));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(24.0);
                        let key = if self.hotkey_available {
                            self.config.hotkey.label().replace(" + ", "+")
                        } else {
                            "Shortcut unavailable".into()
                        };
                        let shortcut = egui::Button::new(
                            RichText::new(key)
                                .font(theme::bold(12.5))
                                .color(if self.hotkey_available { TEXT } else { RED }),
                        )
                        .fill(PANEL)
                        .corner_radius(8);
                        if ui
                            .add(shortcut)
                            .on_hover_text("Change the clip shortcut")
                            .clicked()
                        {
                            self.capture_section = CaptureSection::Shortcuts;
                            self.navigate(Page::Capture);
                        }
                    });
                });
            });
    }

    pub(super) fn accepts_file_drops(&self) -> bool {
        !self.fullscreen && !self.deletion.dialog_open() && !self.online.delete_dialog_open()
    }

    fn handle_drop(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if dropped.is_empty() {
            return;
        }
        let mut added = false;
        let mut video = None;
        for path in dropped.into_iter().filter_map(|f| f.path) {
            if path.is_dir() {
                if !self.config.import_directories.contains(&path)
                    && path != self.config.capture.output_directory
                {
                    self.config.import_directories.push(path);
                    added = true;
                }
            } else if video.is_none() && library::is_video(&path) {
                video = self
                    .clips
                    .iter()
                    .find(|c| c.path == path)
                    .cloned()
                    .or_else(|| {
                        library::clip_from_path(
                            &path,
                            &self.config.import_directories,
                            self.config.favorites.contains(&path),
                        )
                    });
            }
        }
        if added {
            if self.page == Page::Library && self.online.cloud_library {
                self.leave_sign_in();
            }
            self.online.select_cloud_library(false);
            self.navigate(Page::Library);
            self.game_filter.clear();
            self.search.clear();
            self.persist();
            self.refresh(ctx);
        }
        if let Some(clip) = video {
            self.open_clip(ctx, clip, false);
        } else if !added {
            self.notify("Drop a supported video or a new folder.", true);
        }
    }

    fn notice_panel(&mut self, ctx: &egui::Context) {
        let Some((message, error, _)) = &self.notice else {
            return;
        };
        let foreground = if *error { RED } else { GREEN };
        let can_open = self.saved_clip.is_some()
            && !self.setup.is_active()
            && !self.video_operation_busy()
            && !self.viewer.as_ref().is_some_and(viewer::Viewer::editing);
        let response = egui::Area::new(egui::Id::new("notice"))
            .order(egui::Order::Foreground)
            .movable(false)
            .anchor(
                Align2::RIGHT_BOTTOM,
                vec2(-20.0, if self.fullscreen { -20.0 } else { -66.0 }),
            )
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(PANEL)
                    .stroke(Stroke::new(1.0_f32, LINE))
                    .corner_radius(9)
                    .inner_margin(10)
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 4],
                        blur: 20,
                        spread: 0,
                        color: Color32::from_black_alpha(120),
                    })
                    .show(ui, |ui| {
                        ui.set_max_width(460.0);
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                            theme::icon(
                                ui.painter(),
                                if *error { Icon::Info } else { Icon::Check },
                                r,
                                foreground,
                            );
                            ui.allocate_ui(
                                vec2(if can_open { 332.0 } else { 388.0 }, 22.0),
                                |ui| {
                                    ui.add(egui::Label::new(message).wrap());
                                },
                            );
                            let open = can_open
                                && ui
                                    .link(RichText::new("Open").color(theme::accent()))
                                    .clicked();
                            let close = theme::icon_button(ui, Icon::Close, "Dismiss", 24.0, MUTED)
                                .clicked();
                            (open, close)
                        })
                        .inner
                    })
                    .inner
            });
        let (open, close) = response.inner;
        if open || close {
            self.notice = None;
            if let Some(path) = self.saved_clip.take()
                && open
            {
                let clip = self
                    .clips
                    .iter()
                    .find(|clip| clip.path == path)
                    .cloned()
                    .or_else(|| {
                        library::clip_from_path(
                            &path,
                            std::slice::from_ref(&self.config.capture.output_directory),
                            false,
                        )
                    });
                if let Some(clip) = clip {
                    self.open_clip(ctx, clip, false);
                } else {
                    self.notify("The saved clip is no longer available.", true);
                }
            }
        }
    }

    fn hide_in_tray(&mut self, ctx: &egui::Context) {
        if self.editing_capture_settings() {
            self.capture_section = CaptureSection::Recording;
        }
        if self.fullscreen {
            self.fullscreen = false;
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
        }
        if let Some(viewer) = &mut self.viewer {
            viewer.pause();
        }
        self.online.pause_playback();
        self.sync_capture_settings(ctx);
        if let Some(tray) = &self.tray {
            tray.hide();
        }
    }

    pub(super) fn render(&mut self, ctx: &egui::Context) {
        self.poll(ctx);
        if self.page != Page::Settings || self.settings_section != SettingsSection::General || !ctx.input(|i| i.focused) {
            self.startup_checked = false;
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            let exit = self.tray.as_ref().is_none_or(|tray| tray.take_exit() || !tray.available());
            if !exit {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.hide_in_tray(ctx);
            } else if self.video_operation_busy() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                if let Some(tray) = &self.tray {
                    tray.show();
                }
                self.notify("Wait for the current video operation to finish before exiting Kidal.", true);
            } else {
                return;
            }
        }
        let status = if self.capture_in_progress() {
            "Kidal · Recording"
        } else if self.capture_starting {
            "Kidal · Starting capture"
        } else {
            "Kidal · Capture off"
        };
        if let Some(tray) = &self.tray {
            tray.update_status(status);
            if tray.hidden() {
                self.startup_checked = false;
                self.online.pause_playback();
                self.sync_capture_settings(ctx);
                return;
            }
        }
        if self.setup.is_active() {
            self.titlebar(ctx);
            if self.setup.reviewing() {
                egui::TopBottomPanel::bottom("setup_actions")
                    .show_separator_line(true)
                    .frame(
                        egui::Frame::new()
                            .fill(SIDEBAR)
                            .inner_margin(egui::Margin::symmetric(24, 10)),
                    )
                    .show(ctx, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.set_max_width(860.0);
                            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                self.setup_footer(ui, ctx)
                            });
                        });
                    });
            }
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(BG))
                .show(ctx, |ui| {
                    theme::backdrop(ui);
                    egui::ScrollArea::vertical()
                        .id_salt(("setup", self.setup.reviewing(), self.oauth.active()))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.vertical_centered(|ui| {
                                let limit = if self.setup.reviewing() {
                                    912.0
                                } else {
                                    1264.0
                                };
                                ui.set_max_width(ui.available_width().min(limit));
                                egui::Frame::new().inner_margin(24).show(ui, |ui| {
                                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                        self.onboarding_page(ui, ctx)
                                    });
                                });
                            });
                        });
                });
            self.notice_panel(ctx);
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        if self.fullscreen && self.viewer.is_none() && !self.online.has_playback() {
            self.fullscreen = false;
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
        }
        if self.accepts_file_drops() {
            self.handle_drop(ctx);
        }
        if !self.fullscreen {
            self.titlebar(ctx);
            if (self.viewer.is_none() && !self.online.has_playback()) || self.capture_in_progress()
            {
                self.capture_bar(ctx);
            }
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG))
            .show(ctx, |ui| {
                if !self.fullscreen {
                    theme::backdrop(ui);
                }
                if self.online.has_playback() {
                    self.paint_online_player(ui, ctx);
                } else if self.viewer.is_some() {
                    self.viewer_page(ui, ctx);
                } else if self.page == Page::Chat && self.auth.user.is_some() {
                    self.chat_page(ui, ctx);
                } else if matches!(self.page, Page::Albums | Page::Library | Page::Favorites) {
                    egui::Frame::new()
                        .inner_margin(egui::Margin {
                            left: 34,
                            right: 34,
                            top: 0,
                            bottom: 0,
                        })
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            if self.page == Page::Albums {
                                self.albums_page(ui, ctx);
                            } else {
                                self.library_page(ui, ctx);
                            }
                        });
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt((
                            "page",
                            self.page as u8,
                            (self.page == Page::Capture).then_some(self.capture_section),
                            (self.page == Page::Settings).then_some(self.settings_section),
                            matches!(self.page, Page::Feed | Page::Account)
                                .then(|| self.online.scroll_key()),
                        ))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            egui::Frame::new()
                                .inner_margin(egui::Margin::symmetric(34, 24))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    match self.page {
                                        Page::Capture => self.capture_page(ui, ctx),
                                        Page::Settings => self.settings_page(ui, ctx),
                                        Page::Account => self.account_page(ui, ctx),
                                        Page::Chat => self.recorder_login(ui),
                                        Page::Feed => self.feed_page(ui, ctx),
                                        Page::Share => self.share_page(ui, ctx),
                                        _ => {}
                                    }
                                });
                        });
                }
            });
        self.sync_capture_settings(ctx);
        self.local_delete_dialog(ctx);
        self.notice_panel(ctx);
        if self.accepts_file_drops() && ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let p = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("drop"),
            ));
            p.rect_filled(ctx.content_rect(), 0, Color32::from_black_alpha(215));
            p.text(
                ctx.content_rect().center(),
                Align2::CENTER_CENTER,
                "Drop a folder to import clips or a video to play it",
                theme::bold(21.0),
                TEXT,
            );
        }
        ctx.request_repaint_after(Duration::from_millis(
            if self.auth.is_busy()
                || self.online.busy()
                || self.share.is_uploading()
                || self.copying_video
                || self.deletion.is_busy()
                || self.loading
                || self.exporting
                || self.capture_starting
                || self.capture_stopping
                || self.recorder.is_saving()
            {
                100
            } else if self.recording_active() || self.notice.is_some() {
                250
            } else {
                1200
            },
        ));
    }
}
