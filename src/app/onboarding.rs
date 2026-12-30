use super::*;
use crate::medal_settings::ImportReport;
use egui::{Align2, vec2};
use zeroize::Zeroize;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    SignIn,
    Loading,
    Settings,
    Complete,
}

pub(super) struct Setup {
    step: Step,
    reviewed_account: Option<String>,
    before_import: Option<Box<Config>>,
    report: Option<ImportReport>,
    problem: Option<String>,
}

impl Default for Setup {
    fn default() -> Self {
        Self::new(false)
    }
}

impl Setup {
    pub(super) fn for_launch(config: &Config) -> Self {
        let mut setup = Self::new(!config.needs_capture_setup());
        if setup.is_active() && config.setup_completed {
            setup.step = Step::Loading;
        }
        setup
    }

    pub(super) fn new(completed: bool) -> Self {
        Self {
            step: if completed {
                Step::Complete
            } else {
                Step::SignIn
            },
            reviewed_account: None,
            before_import: None,
            report: None,
            problem: None,
        }
    }

    pub(super) fn reviewing(&self) -> bool {
        self.step == Step::Settings
    }

    pub(super) fn is_active(&self) -> bool {
        self.step != Step::Complete
    }

    pub(super) fn progress(&self, ui: &egui::Ui, origin: egui::Pos2) {
        let painter = ui.painter();
        for i in 0..2 {
            painter.rect_filled(
                Rect::from_min_size(origin + vec2(i as f32 * 27.0, -2.0), vec2(23.0, 4.0)),
                2,
                if i == 0 || self.reviewing() {
                    theme::accent()
                } else {
                    LINE
                },
            );
        }
        painter.text(
            origin + vec2(60.0, 0.0),
            Align2::LEFT_CENTER,
            if self.reviewing() {
                "Step 2 of 2"
            } else {
                "Step 1 of 2"
            },
            theme::bold(13.0),
            MUTED,
        );
    }
}

fn section_title(ui: &mut egui::Ui, icon: Icon, title: &str) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
        theme::icon(ui.painter(), icon, rect, theme::accent());
        ui.label(RichText::new(title).font(theme::bold(18.0)));
    });
}

impl MedalApp {
    pub(super) fn review_previous_setup(&mut self) {
        if self.setup.step == Step::Loading && !self.auth.is_busy() {
            let previous_default = crate::platform::Hotkey {
                key: 0x77,
                ctrl: true,
                shift: true,
                alt: false,
            };
            if self.config.capture_setup_version == 0 && self.config.hotkey == previous_default {
                self.config.hotkey = crate::platform::Hotkey::default();
            }
            self.import_setup_settings();
        }
    }

    pub(super) fn setup_account_connected(&mut self) {
        if self.setup.step == Step::SignIn {
            self.import_setup_settings();
        }
    }

    pub(super) fn onboarding_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.setup.step == Step::SignIn {
            ui.set_width(ui.available_width());
            self.recorder_login(ui);
            return;
        }
        ui.set_width(ui.available_width().min(860.0));
        ui.spacing_mut().item_spacing.y = 12.0;
        if self.setup.step == Step::Loading {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Checking your Medal account for recording settings…");
            });
            return;
        }
        if self.setup.step != Step::Settings {
            return;
        }
        let heading =
            ui.label(RichText::new("How do you want to capture?").font(theme::display(40.0)));
        if !self.config.setup_completed {
            self.setup.progress(
                ui,
                egui::pos2(ui.max_rect().right() - 130.0, heading.rect.center().y),
            );
        }
        if let Some(report) = &self.setup.report {
            if report.source.is_some() && !report.imported.is_empty() {
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                    theme::icon(ui.painter(), Icon::Check, rect, GREEN);
                    ui.label(
                        RichText::new("Medal settings applied")
                            .font(theme::bold(16.0))
                            .color(GREEN),
                    );
                    ui.label(
                        RichText::new("Review them below and change anything you like.")
                            .color(MUTED),
                    );
                });
            } else {
                ui.label(
                    RichText::new("Choose what to save when you press the clip shortcut. You can change these settings later.").color(MUTED),
                );
            }
            if !report.imported.is_empty() || !report.warnings.is_empty() {
                let title = if report.imported.is_empty() {
                    "Import notes"
                } else {
                    "View applied settings and notes"
                };
                egui::CollapsingHeader::new(title).show(ui, |ui| {
                    for setting in &report.imported {
                        ui.label(setting);
                    }
                    for warning in &report.warnings {
                        ui.label(RichText::new(warning).size(13.0).color(MUTED));
                    }
                });
            }
        }
        let audio_locked =
            self.capture_starting || self.recording_active() || !crate::recorder::AUDIO_SUPPORTED;
        self.setup_video(ui);
        theme::surface().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                section_title(ui, Icon::Speaker, "Computer audio");
                ui.add_enabled_ui(!audio_locked, |ui| {
                    ui.checkbox(
                        &mut self.config.capture.capture_audio,
                        "Record computer audio",
                    );
                    if !self.config.use_medal_engine {
                        ui.add_enabled(
                            self.config.capture.capture_audio,
                            egui::Checkbox::new(
                                &mut self.config.capture.separate_audio,
                                "Separate app tracks",
                            ),
                        );
                    }
                });
            });
            if self.config.capture.capture_audio
                && self.config.capture.separate_audio
                && !self.config.use_medal_engine
            {
                egui::CollapsingHeader::new("Choose app tracks")
                    .id_salt("setup_audio_tracks")
                    .show(ui, |ui| {
                        audio_settings::track_list(ui, &self.config.capture);
                        self.track_picker.show(
                            ui,
                            &mut self.config.capture.audio_sources,
                            audio_locked,
                        );
                    });
            }
        });
        self.microphone_panel(ui, audio_locked);
        theme::surface().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                section_title(ui, Icon::Folder, "Clip folders");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled_ui(!self.folder_dialog, |ui| {
                            theme::secondary(ui, "Add a clip folder")
                        })
                        .inner
                        .clicked()
                    {
                        self.choose_folder(ctx, false);
                    }
                    if ui
                        .add_enabled_ui(!self.folder_dialog, |ui| {
                            theme::secondary(ui, "Change folder")
                        })
                        .inner
                        .clicked()
                    {
                        self.choose_folder(ctx, true);
                    }
                });
            });
            ui.label(RichText::new("Save new recordings to").color(MUTED));
            ui.add(egui::Label::new(self.config.capture.output_directory.to_string_lossy()).wrap());
            if !self.config.import_directories.is_empty() {
                ui.add_space(5.0);
                ui.label(RichText::new("Also show clips from").color(MUTED));
                for directory in &self.config.import_directories {
                    ui.label(RichText::new(directory.to_string_lossy()).size(13.0));
                }
            }
        });
    }

    fn setup_video(&mut self, ui: &mut egui::Ui) {
        let displays = crate::recorder::capture_displays();
        theme::surface().show(ui, |ui| {
            let capture = &mut self.config.capture;
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(24.0, 8.0);
            ui.columns(2, |columns| {
                let ui = &mut columns[0];
                section_title(ui, Icon::Capture, "Video");
                egui::Grid::new("setup_recording_quality")
                    .num_columns(2)
                    .spacing(vec2(24.0, 12.0))
                    .show(ui, |ui| {
                        ui.label("Clip length");
                        duration_picker(ui, &mut capture.duration_seconds);
                        ui.end_row();
                        ui.label("Resolution");
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;
                            for height in [720, 1080] {
                                ui.selectable_value(&mut capture.height, height, resolution_label(height));
                            }
                            let extra = !matches!(capture.height, 720 | 1080);
                            egui::ComboBox::from_id_salt("setup_resolution")
                                .width(if extra { 118.0 } else { 78.0 })
                                .selected_text(if extra { resolution_label(capture.height) } else { "More".into() })
                                .show_ui(ui, |ui| {
                                    for height in [0, 1440, 2160] {
                                        ui.selectable_value(&mut capture.height, height, resolution_label(height));
                                    }
                                });
                        });
                        ui.end_row();
                        ui.label("Frame rate");
                        frame_rate_picker(ui, &mut capture.fps);
                        ui.end_row();
                    });
                let ui = &mut columns[1];
                ui.spacing_mut().item_spacing.x = 10.0;
                if self.config.use_medal_engine {
                    section_title(ui, Icon::Game, "Medal games");
                    ui.label("Medal captures the active game.");
                } else {
                    section_title(ui, Icon::Desktop, "Display");
                    display_picker(ui, &mut capture.display_index, &displays, ui.available_width());
                }
                ui.horizontal(|ui| {
                    ui.label("Bitrate");
                    ui.spacing_mut().slider_width = (ui.available_width() - 92.0).max(100.0);
                    ui.add(egui::Slider::new(&mut capture.bitrate_mbps, 2..=80).suffix(" Mbps"));
                });
                bitrate_summary(ui, capture, &displays, false);
            });
            ui.separator();
            ui.label(RichText::new(format!(
                "We recommend {} Mbps for 720p and 1080p. Lower rates can blur motion. Higher rates use more disk space and resources.",
                CaptureSettings::DEFAULT_BITRATE
            )).color(MUTED).size(13.0));
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                section_title(ui, Icon::Game, "Clip shortcut");
                self.clip_shortcut_control(ui);
                let color = if self.clip_key.listening() { theme::accent() } else { MUTED };
                ui.label(RichText::new(self.clip_shortcut_hint()).color(color));
            });
        });
    }

    pub(super) fn setup_footer(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.set_width(ui.available_width().min(860.0));
        ui.spacing_mut().item_spacing.y = 5.0;
        if let Some(problem) = &self.setup.problem {
            ui.label(RichText::new(problem).color(RED));
        }
        ui.horizontal(|ui| {
            if !self.config.setup_completed && theme::secondary(ui, "Back to account").clicked() {
                self.setup.step = Step::SignIn;
                self.setup.problem = None;
            }
            if theme::secondary(ui, "Use Kidal defaults").clicked() {
                self.use_recording_defaults();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled_ui(!self.folder_dialog, |ui| theme::primary(ui, "Finish setup"))
                    .inner
                    .clicked()
                {
                    self.finish_setup(ctx);
                }
            });
        });
    }

    fn use_recording_defaults(&mut self) {
        self.config.capture = CaptureSettings {
            output_directory: self.config.capture.output_directory.clone(),
            ..Default::default()
        };
        self.config.hotkey = crate::platform::Hotkey::default();
        self.config.follow_medal_microphone = false;
        self.clip_key = key_picker::Picker::default();
        self.track_picker = audio_settings::TrackPicker::default();
        self.setup.report = Some(ImportReport::default());
        self.setup.problem = None;
    }

    pub(super) fn import_setup_settings(&mut self) {
        self.password.zeroize();
        self.password_visible = false;
        self.mfa_code.zeroize();
        self.setup.step = Step::Settings;
        let account = self.auth.user.as_ref().map(|user| user.id.clone());
        if let Some(original) = &self.setup.before_import {
            if self.setup.reviewed_account == account {
                return;
            }
            self.config.clone_from(original);
        } else {
            self.setup.before_import = Some(Box::new(self.config.clone()));
        }
        self.setup.reviewed_account = account.clone();
        self.clip_key = key_picker::Picker::default();
        self.track_picker = audio_settings::TrackPicker::default();
        self.config.follow_medal_microphone = false;
        self.setup.problem = None;
        self.setup.report = Some(
            match crate::medal_settings::import_into(&mut self.config, account.as_deref()) {
                Ok(report) if report.source.is_some() => report,
                Ok(_) => ImportReport::default(),
                Err(error) => ImportReport {
                    warnings: vec![error],
                    ..Default::default()
                },
            },
        );
    }

    fn finish_setup(&mut self, ctx: &egui::Context) {
        if let Err(error) = self
            .config
            .capture
            .validate()
            .and_then(|_| self.config.hotkey.validate())
        {
            self.setup.problem = Some(error);
            return;
        }
        let mut reviewed = self.config.clone();
        reviewed.setup_completed = true;
        reviewed.capture_setup_version = Config::CAPTURE_SETUP_VERSION;
        if let Err(error) = reviewed.save() {
            self.setup.problem = Some(error);
            return;
        }
        self.config = reviewed;
        self.hotkey_available = self
            .hotkeys
            .as_ref()
            .is_some_and(|manager| manager.set_hotkey(&self.config.hotkey).is_ok());
        self.engine_mode
            .store(self.config.use_medal_engine, Ordering::SeqCst);
        self.startup_capture_pending = true;
        self.setup = Setup::new(true);
        self.online.select_cloud_library(
            self.auth.user.is_some()
                && self.config.import_directories.is_empty()
                && self.clips.is_empty(),
        );
        self.navigate(Page::Library);
        self.refresh(ctx);
        self.notify(
            if self.hotkey_available {
                "Setup complete. Your clips are ready to browse."
            } else {
                "Setup complete. Choose an available shortcut in Settings."
            },
            false,
        );
    }
}
