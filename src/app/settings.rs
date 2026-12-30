use super::*;
use egui::vec2;

const CREATOR_URL: &str = "https://kirakohler.com/";
const MEDAL_GUIDE: &str = "https://support.medal.tv/support/solutions/articles/48001210933-how-to-import-clips-into-medal";

fn group(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    theme::surface()
        .inner_margin(egui::Margin::symmetric(22, 16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 11.0;
            ui.visuals_mut().widgets.noninteractive.bg_stroke.color = LINE.gamma_multiply(0.65);
            content(ui);
        });
}

fn row(
    ui: &mut egui::Ui,
    title: &str,
    detail: &str,
    control_width: f32,
    controls: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal(|ui| {
        let width = (ui.available_width() - control_width - ui.spacing().item_spacing.x).max(130.0);
        let (rect, hover) = ui.allocate_exact_size(vec2(width, 46.0), Sense::hover());
        theme::clipped_text(
            ui.painter(),
            Rect::from_min_size(rect.min, vec2(width, 23.0)),
            title,
            theme::bold(16.0),
            TEXT,
        );
        theme::clipped_text(
            ui.painter(),
            Rect::from_min_max(rect.min + vec2(0.0, 25.0), rect.max),
            detail,
            FontId::proportional(13.5),
            MUTED,
        );
        if hover.hovered()
            && ui
                .painter()
                .layout_no_wrap(detail.to_owned(), FontId::proportional(13.5), MUTED)
                .size()
                .x
                > width
        {
            hover.on_hover_text(detail);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), controls);
    });
}

fn accent_choice(ui: &mut egui::Ui, selected: &mut [u8; 3], rgb: [u8; 3], name: &str) {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(31.0), Sense::click());
    if response.clicked() {
        *selected = rgb;
    }
    let active = *selected == rgb;
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, active, name)
    });
    let color = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
    ui.painter().circle_filled(rect.center(), 12.0, color);
    if active || response.hovered() || response.has_focus() {
        ui.painter().circle_stroke(
            rect.center(),
            15.0,
            Stroke::new(1.5_f32, if active { TEXT } else { MUTED }),
        );
    }
    if active {
        theme::icon(
            ui.painter(),
            Icon::Check,
            rect.shrink(8.5),
            theme::contrast(color),
        );
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(name);
}

fn settings_switch(ui: &mut egui::Ui, label: &str, value: &mut bool, available: bool) -> egui::Response {
    let (rect, mut response) = ui.allocate_exact_size(
        vec2(48.0, 34.0),
        if available {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if available && response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    let on = available && *value;
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Checkbox,
            available,
            on,
            label,
        )
    });
    let track = rect.shrink2(vec2(1.0, 5.0));
    let color = if on {
        theme::accent()
    } else if available {
        LINE
    } else {
        SIDEBAR
    };
    ui.painter().rect_filled(track, 12, color);
    if available && (response.hovered() || response.has_focus()) {
        ui.painter().rect_stroke(
            track.expand(2.0),
            14,
            Stroke::new(1.0_f32, MUTED),
            egui::StrokeKind::Outside,
        );
    }
    let center = track.center() + vec2(if on { 11.0 } else { -11.0 }, 0.0);
    ui.painter().circle_filled(
        center,
        9.0,
        if on {
            theme::contrast(color)
        } else if available {
            TEXT
        } else {
            MUTED
        },
    );
    if available {
        response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    response
}

impl MedalApp {
    pub(super) fn settings_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let inset = ((ui.available_width() - 904.0) / 2.0).max(0.0).floor();
        ui.horizontal_top(|ui| {
            if inset > 0.0 {
                ui.add_space(inset);
            }
            ui.vertical(|ui| {
                ui.set_width(ui.available_width().min(904.0));
                theme::tabs(
                    ui,
                    "Settings",
                    &mut self.settings_section,
                    &[
                        (SettingsSection::General, "General"),
                        (SettingsSection::Library, "Library & Medal"),
                        (SettingsSection::About, "About"),
                    ],
                );
                ui.spacing_mut().item_spacing.y = 15.0;
                match self.settings_section {
                    SettingsSection::General => {
                        self.general_settings(ui, ctx);
                        self.appearance_settings(ui, ctx);
                    }
                    SettingsSection::Library => self.library_settings(ui, ctx),
                    SettingsSection::About => self.about_settings(ui),
                }
            });
        });
    }

    fn general_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if !self.startup_checked && ctx.input(|i| i.focused) {
            self.startup_checked = true;
            if let Ok(enabled) = crate::platform::startup::enabled() {
                self.startup_enabled = enabled;
            }
        }
        group(ui, |ui| {
            row(ui, "Start with Windows", "Launch quietly in the system tray when you sign in.", 68.0, |ui| {
                let mut enabled = self.startup_enabled;
                if settings_switch(ui, "Start with Windows", &mut enabled, true).changed() {
                    match crate::platform::startup::set_enabled(enabled) {
                        Ok(active) => {
                            self.startup_enabled = active;
                            if !self.config.startup_initialized {
                                self.config.startup_initialized = true;
                                self.persist();
                            }
                        }
                        Err(error) => self.notify(error, true),
                    }
                }
            });
            ui.separator();
            let quality = format!(
                "{}  ·  {} fps  ·  {} Mbps",
                resolution_label(self.config.capture.height),
                self.config.capture.fps,
                self.config.capture.bitrate_mbps
            );
            row(ui, "Video & audio", &quality, 185.0, |ui| {
                if theme::secondary(ui, "Edit settings")
                    .on_hover_text("Capture pauses while you edit and resumes when you leave.")
                    .clicked()
                {
                    self.capture_section = CaptureSection::Quality;
                    self.navigate(Page::Capture);
                }
            });
            ui.separator();
            let hint = self.clip_shortcut_hint();
            row(ui, "Clip shortcut", &hint, 360.0, |ui| {
                self.clip_shortcut_control(ui);
            });
            ui.separator();
            let path = self.config.capture.output_directory.clone();
            row(
                ui,
                "Save new clips to",
                &path.to_string_lossy(),
                232.0,
                |ui| {
                    if ui
                        .add_enabled_ui(!self.recording_active() && !self.capture_starting, |ui| {
                            theme::secondary(ui, "Change folder")
                        })
                        .inner
                        .on_disabled_hover_text("Stop capture to change the recording folder.")
                        .clicked()
                    {
                        self.choose_folder(ctx, true);
                    }
                    if theme::icon_button(ui, Icon::Folder, "Open folder", 34.0, TEXT).clicked()
                        && let Err(error) = std::fs::create_dir_all(&path)
                            .map_err(|e| e.to_string())
                            .and_then(|_| crate::platform::open_folder(&path))
                    {
                        self.notify(error, true);
                    }
                    if theme::icon_button(ui, Icon::Copy, "Copy path", 34.0, MUTED).clicked() {
                        ctx.copy_text(path.to_string_lossy().into_owned());
                        self.notify("Folder path copied.", false);
                    }
                },
            );
        });
    }

    fn appearance_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        group(ui, |ui| {
            row(
                ui,
                "Accent color",
                "Choose a preset or mix your own color.",
                312.0,
                |ui| {
                    let old_rgb = self.config.accent_rgb;
                    ui.spacing_mut().item_spacing.x = 7.0;
                    ui.color_edit_button_srgb(&mut self.config.accent_rgb)
                        .on_hover_text("Custom color");
                    ui.label(RichText::new("Custom").color(MUTED).size(13.0));
                    ui.add_space(6.0);
                    for (rgb, name) in [
                        ([255, 132, 164], "Rose"),
                        ([110, 221, 165], "Mint"),
                        ([95, 205, 255], "Sky blue"),
                        ([164, 139, 255], "Violet"),
                        ([255, 204, 61], "Gold"),
                    ] {
                        accent_choice(ui, &mut self.config.accent_rgb, rgb, name);
                    }
                    if old_rgb != self.config.accent_rgb {
                        theme::set_accent(ctx, self.config.accent_rgb);
                        self.persist();
                    }
                },
            );
            ui.separator();
            row(
                ui,
                "Interface size",
                "Adjust the size of text and controls.",
                320.0,
                |ui| {
                    let reset = theme::secondary(ui, "Reset")
                        .on_hover_text("Reset size to 100%")
                        .clicked();
                    ui.spacing_mut().slider_width = 138.0;
                    let mut percent = (self.config.ui_scale * 100.0).round() as i32;
                    let scale = ui.add(
                        egui::Slider::new(&mut percent, 80..=150)
                            .step_by(5.0)
                            .suffix("%"),
                    );
                    if reset || scale.changed() || scale.drag_stopped() {
                        self.config.ui_scale = if reset { 1.0 } else { percent as f32 / 100.0 };
                        if !scale.dragged() {
                            ctx.set_zoom_factor(self.config.ui_scale);
                            self.persist();
                        }
                    }
                },
            );
        });
    }

    fn library_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        group(ui, |ui| {
            let folder = library::medal_clip_directory();
            let shared = folder.as_ref() == Some(&self.config.capture.output_directory);
            let detail = if shared {
                "Show clips in Medal on this PC. You may need to reopen Medal."
            } else if folder.is_some() {
                "Switch to Medal’s recording folder to enable this."
            } else {
                "Open Medal on this PC to set up its clips folder."
            };
            row(ui, "Add new clips to Medal", detail, 238.0, |ui| {
                if settings_switch(ui, "Add new clips to Medal", &mut self.config.register_medal_clips, shared).changed()
                {
                    self.persist();
                }
                if let Some(path) = folder.filter(|_| !shared)
                    && ui
                        .add_enabled_ui(!self.recording_active() && !self.capture_starting, |ui| {
                            theme::secondary(ui, "Use Medal folder")
                        })
                        .inner
                        .on_disabled_hover_text("Stop capture to change the recording folder.")
                        .clicked()
                {
                    match library::validate_output_directory(&path) {
                        Ok(()) => {
                            self.config.set_capture_directory(path);
                            self.persist();
                            self.refresh(ctx);
                        }
                        Err(error) => self.notify(error, true),
                    }
                }
            });
            ui.separator();
            let account = self
                .auth
                .user
                .as_ref()
                .map(|user| format!("Signed in as @{}", user.username));
            row(
                ui,
                "Medal account",
                account
                    .as_deref()
                    .unwrap_or("Sign in to sync albums and share clips."),
                225.0,
                |ui| {
                    if theme::secondary(
                        ui,
                        if account.is_some() {
                            "View profile"
                        } else {
                            "Sign in"
                        },
                    )
                    .clicked()
                    {
                        self.navigate(Page::Account);
                    }
                    if ui
                        .add_enabled_ui(
                            !self.medal_bridge.is_active() && !self.capture_starting,
                            |ui| theme::secondary(ui, "Open Medal"),
                        )
                        .inner
                        .on_disabled_hover_text("Stop the Medal recorder first.")
                        .clicked()
                        && let Err(error) = crate::platform::open_medal()
                    {
                        self.notify(error, true);
                    }
                },
            );
        });
        group(ui, |ui| {
            let folders: Vec<_> = self
                .config
                .import_directories
                .iter()
                .filter(|folder| *folder != &self.config.capture.output_directory)
                .cloned()
                .collect();
            let mut list = egui::collapsing_header::CollapsingState::load_with_default_open(
                ctx,
                ui.id().with("extra_library_folders"),
                false,
            );
            row(
                ui,
                "Other library folders",
                "Show videos from more folders without moving them.",
                240.0,
                |ui| {
                    if theme::action(ui, Icon::Import, "Add folder", false).clicked() {
                        self.choose_folder(ctx, false);
                    }
                    if !folders.is_empty() {
                        let label = if list.is_open() {
                            "Hide".to_owned()
                        } else {
                            format!("Show ({})", folders.len())
                        };
                        if ui.button(label).clicked() {
                            list.toggle(ui);
                        }
                    }
                },
            );
            list.show_body_unindented(ui, |ui| {
                for folder in folders {
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                        theme::icon(ui.painter(), Icon::Folder, rect, MUTED);
                        let (area, hover) = ui.allocate_exact_size(
                            vec2((ui.available_width() - 108.0).max(85.0), 34.0),
                            Sense::hover(),
                        );
                        theme::clipped_text(
                            ui.painter(),
                            area,
                            &folder.to_string_lossy(),
                            FontId::proportional(14.0),
                            TEXT,
                        );
                        hover.on_hover_text(folder.to_string_lossy());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .button("Remove")
                                .on_hover_text(
                                    "Remove this folder from Kidal. The files stay on disk.",
                                )
                                .clicked()
                            {
                                self.config
                                    .import_directories
                                    .retain(|path| path != &folder);
                                self.persist();
                                self.refresh(ctx);
                            }
                        });
                    });
                }
            });
            ui.separator();
            egui::CollapsingHeader::new(RichText::new("Medal tools").font(theme::bold(15.0)))
                .show_unindented(ui, |ui| self.integration_settings(ui, ctx));
        });
    }

    fn integration_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled_ui(!self.recording_active() && !self.capture_starting, |ui| {
                    theme::secondary(ui, "Import Medal settings")
                })
                .inner
                .on_hover_text("Use Medal’s capture settings and shortcut in Kidal.")
                .on_disabled_hover_text("Stop capture to import recording settings.")
                .clicked()
            {
                let account = self.auth.user.as_ref().map(|user| user.id.clone());
                let previous = self.config.hotkey.clone();
                match crate::medal_settings::import_into(&mut self.config, account.as_deref()) {
                    Ok(mut report) => {
                        let registered = self
                            .hotkeys
                            .as_ref()
                            .is_some_and(|manager| manager.set_hotkey(&self.config.hotkey).is_ok());
                        if !registered && self.hotkey_available && self.config.hotkey != previous {
                            self.config.hotkey = previous;
                            report.imported.retain(|setting| setting != "Clip shortcut");
                            report.warnings.push(format!(
                                "Medal’s shortcut is unavailable. Kidal kept {}.",
                                self.config.hotkey.label()
                            ));
                        } else {
                            self.hotkey_available = registered;
                        }
                        self.persist();
                        self.refresh(ctx);
                        let mut details = report.imported.join(", ");
                        if !report.warnings.is_empty() {
                            if !details.is_empty() {
                                details.push_str(". ");
                            }
                            details.push_str(&report.warnings.join(" "));
                        }
                        self.notify(details, false);
                    }
                    Err(error) => self.notify(error, true),
                }
            }
            if theme::secondary(ui, "Find Medal folders")
                .on_hover_text("Scan this PC for Medal’s clips, edits and imports.")
                .clicked()
            {
                let mut count = 0;
                for path in library::discover_medal_directories() {
                    if !self.config.import_directories.contains(&path)
                        && path != self.config.capture.output_directory
                    {
                        self.config.import_directories.push(path);
                        count += 1;
                    }
                }
                self.persist();
                self.refresh(ctx);
                self.notify(format!("Library refreshed · {count} folders added"), false);
            }
            ui.hyperlink_to("Medal import guide", MEDAL_GUIDE);
        });
    }

    fn about_settings(&self, ui: &mut egui::Ui) {
        group(ui, |ui| {
            ui.add_space(12.0);
            ui.vertical_centered(|ui| {
                let (mark, _) = ui.allocate_exact_size(Vec2::splat(64.0), Sense::hover());
                theme::logo(ui.painter(), mark);
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(RichText::new("Kidal").font(theme::display(40.0)));
                ui.label(
                    RichText::new(concat!("Version ", env!("CARGO_PKG_VERSION"))).color(MUTED),
                );
                ui.add_space(14.0);
                let author = "Kira Kohler";
                let sentence = "This app is created by";
                let font = FontId::proportional(16.0);
                let bold = theme::bold(16.0);
                let width = ui
                    .painter()
                    .layout_no_wrap(sentence.to_owned(), font.clone(), TEXT)
                    .size()
                    .x
                    + ui.painter()
                        .layout_no_wrap(author.to_owned(), bold.clone(), TEXT)
                        .size()
                        .x
                    + 5.0;
                ui.allocate_ui_with_layout(
                    vec2(width, 26.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        ui.label(RichText::new(sentence).font(font));
                        ui.hyperlink_to(
                            RichText::new(author).font(bold).color(theme::accent()),
                            CREATOR_URL,
                        );
                    },
                );
                ui.add_space(13.0);
                ui.label(
                    RichText::new(
                        "Kidal is an independent Windows app for recording and editing clips.",
                    )
                    .color(MUTED),
                );
                ui.label(
                    RichText::new(
                        "Built with Rust, FFmpeg and Windows audio capture. Supports NVIDIA NVENC.",
                    )
                    .size(13.0)
                    .color(MUTED),
                );
                ui.add_space(18.0);
            });
        });
    }
}
