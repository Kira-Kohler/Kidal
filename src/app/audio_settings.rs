use super::*;
use crate::audio_sources::{AudioSource, MAX_APP_TRACKS, default_sources, validate_sources};
use crate::microphone::{MicMode, MicrophoneSettings, input_devices};
use crate::recorder::CaptureSettings;

#[derive(Default)]
pub(super) struct TrackPicker {
    executable: String,
    problem: Option<String>,
    microphones: Option<Vec<String>>,
    pub(super) talk_key: key_picker::Picker,
}

impl MedalApp {
    pub(super) fn microphone_options(&mut self, ui: &mut egui::Ui, active: bool) {
        let locked = active || !crate::recorder::AUDIO_SUPPORTED;
        let mic = &mut self.config.capture.microphone;
        theme::surface().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("Microphone").font(theme::bold(19.0)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_enabled(
                        !locked,
                        egui::Checkbox::new(&mut self.config.follow_medal_microphone, "Use Medal settings"),
                    )
                    .on_hover_text("Sync the microphone, volume and push-to-talk key when Kidal starts. Editing them here turns off sync.");
                });
            });
            ui.add_enabled_ui(!locked, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(&mut mic.mode, MicMode::Off, "Off");
                    ui.selectable_value(&mut mic.mode, MicMode::Open, "Always on");
                    ui.selectable_value(&mut mic.mode, MicMode::PushToTalk, "Push to talk");
                });
                if !mic.enabled() {
                    return;
                }
                self.track_picker.microphone_device(ui, mic);
                ui.horizontal(|ui| {
                    ui.label("Volume");
                    ui.spacing_mut().slider_width = (ui.available_width() - 82.0).clamp(90.0, 250.0);
                    ui.add(egui::Slider::new(&mut mic.volume, 0..=200).suffix("%"));
                });
                if mic.mode == MicMode::PushToTalk {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Hold key");
                        self.track_picker.talk_key.show(ui, &mut mic.hotkey, self.hotkeys.as_ref());
                    });
                }
            });
            if mic.mode != MicMode::PushToTalk {
                self.track_picker.talk_key = key_picker::Picker::default();
            }
            if !mic.enabled() {
                return;
            }
            let (hint, color) = if self.track_picker.talk_key.listening() {
                ("Press a key or a combination. Esc cancels.".into(), theme::accent())
            } else if mic.volume == 0 {
                ("Microphone volume is at zero.".into(), theme::accent())
            } else if mic.mode == MicMode::PushToTalk {
                let key = mic.hotkey.label();
                if mic.hotkey == self.config.hotkey {
                    (format!("{key} also saves a clip. Choose a different talk key."), theme::accent())
                } else {
                    (format!("Hold {key} to record your voice. Release to mute."), MUTED)
                }
            } else {
                ("Your voice is recorded whenever capture is on.".into(), MUTED)
            };
            ui.label(RichText::new(hint).size(13.0).color(color));
        });
    }

    pub(super) fn audio_options(&mut self, ui: &mut egui::Ui, active: bool) {
        let locked = active || !crate::recorder::AUDIO_SUPPORTED;
        let capture = &mut self.config.capture;
        theme::surface().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("Audio").font(theme::bold(19.0)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_enabled(
                        !locked,
                        egui::Checkbox::new(&mut capture.capture_audio, "Record computer audio"),
                    );
                });
            });
            let mic = capture.microphone.enabled();
            if !capture.capture_audio {
                let hint = if mic {
                    "Only your microphone will be recorded."
                } else {
                    "New clips will have no sound."
                };
                ui.label(RichText::new(hint).color(MUTED));
                return;
            }
            ui.add_enabled_ui(!locked, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut capture.separate_audio, true, "Separate apps")
                        .on_hover_text(
                            "App tracks require Windows 11 or Windows 10 build 20348 or later.",
                        );
                    ui.selectable_value(&mut capture.separate_audio, false, "System mix");
                });
            });
            if capture.separate_audio {
                if mic {
                    ui.label(
                        RichText::new("Your microphone gets its own track.")
                            .size(13.0)
                            .color(MUTED),
                    );
                }
                ui.separator();
                self.track_picker
                    .show(ui, &mut capture.audio_sources, locked);
            } else {
                ui.label(
                    RichText::new(if mic {
                        "Your microphone and computer audio share one track."
                    } else {
                        "Record all computer audio on one track. Your app selections are saved."
                    })
                    .size(13.0)
                    .color(MUTED),
                );
            }
        });
    }
}

pub(super) fn summary(settings: &CaptureSettings) -> String {
    let mic = settings.microphone.enabled();
    if !settings.capture_audio {
        if mic { "Microphone only" } else { "Audio off" }.into()
    } else if !settings.separate_audio {
        if mic {
            "System mix + mic"
        } else {
            "System mix"
        }
        .into()
    } else if settings.audio_sources.is_empty() && !mic {
        "Desktop only".into()
    } else {
        format!(
            "{} audio tracks",
            settings.audio_sources.len() + 1 + usize::from(mic)
        )
    }
}

pub(super) fn track_list(ui: &mut egui::Ui, settings: &CaptureSettings) {
    let labels = settings.audio_labels();
    ui.add(
        egui::Label::new(RichText::new(labels.join("  ·  ")).size(13.0).color(MUTED)).truncate(),
    )
    .on_hover_text(labels.join("\n"));
}

fn add_source(sources: &mut Vec<AudioSource>, source: AudioSource) -> Result<(), String> {
    let mut next = sources.clone();
    next.push(source);
    validate_sources(&next)?;
    *sources = next;
    Ok(())
}

impl TrackPicker {
    fn microphone_device(&mut self, ui: &mut egui::Ui, mic: &mut MicrophoneSettings) {
        let devices = self.microphones.get_or_insert_with(input_devices);
        ui.horizontal(|ui| {
            if theme::icon_button(ui, Icon::Refresh, "Refresh microphones", 30.0, MUTED).clicked() {
                *devices = input_devices();
            }
            let label = mic
                .device
                .as_deref()
                .unwrap_or("Windows default")
                .to_owned();
            egui::ComboBox::from_id_salt("microphone_device")
                .selected_text(&label)
                .width(ui.available_width().min(470.0))
                .truncate()
                .show_ui(ui, |ui| {
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                    ui.selectable_value(&mut mic.device, None, "Windows default");
                    for device in devices.iter() {
                        ui.selectable_value(&mut mic.device, Some(device.clone()), device)
                            .on_hover_text(device);
                    }
                })
                .response
                .on_hover_text(label);
        });
        if devices.is_empty()
            || mic.device.as_ref().is_some_and(|selected| {
                !devices
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(selected))
            })
        {
            ui.label(
                RichText::new(
                    "Microphone unavailable. Reconnect it and refresh, or choose another input.",
                )
                .size(13.0)
                .color(theme::accent()),
            );
        }
    }

    fn add_executable(&mut self, sources: &mut Vec<AudioSource>) {
        let result = AudioSource::from_executable(self.executable.trim())
            .and_then(|source| add_source(sources, source));
        match result {
            Ok(()) => {
                self.executable.clear();
                self.problem = None;
            }
            Err(error) => self.problem = Some(error),
        }
    }

    fn presets(&mut self, ui: &mut egui::Ui, sources: &mut Vec<AudioSource>) {
        let columns = (ui.available_width() / 145.0).floor().clamp(1.0, 4.0) as usize;
        for start in (0..=AudioSource::PRESETS.len()).step_by(columns) {
            ui.columns(columns, |cells| {
                for (offset, cell) in cells.iter_mut().enumerate() {
                    let index = start + offset;
                    if index == 0 {
                        let mut reserved = true;
                        cell.add_enabled(false, egui::Checkbox::new(&mut reserved, "Desktop"))
                            .on_disabled_hover_text("Desktop is always recorded when audio is on.");
                        continue;
                    }
                    let Some(source) = AudioSource::PRESETS.get(index - 1) else {
                        break;
                    };
                    let mut selected = sources.contains(source);
                    let enabled = selected || sources.len() < MAX_APP_TRACKS;
                    let response = cell
                        .add_enabled(enabled, egui::Checkbox::new(&mut selected, source.label()));
                    if response.changed() {
                        if selected {
                            self.problem = add_source(sources, source.clone()).err();
                        } else {
                            sources.retain(|entry| entry != source);
                            self.problem = None;
                        }
                    }
                    if !enabled {
                        response.on_disabled_hover_text("Remove a track to choose another app.");
                    } else if source == &AudioSource::Browsers {
                        response.on_hover_text(
                            "Supported browsers share this track unless you add one by its .exe name.",
                        );
                    }
                }
            });
        }
    }

    fn custom_tracks(&mut self, ui: &mut egui::Ui, sources: &mut Vec<AudioSource>) {
        let mut remove = None;
        for (index, source) in sources.iter().enumerate() {
            let AudioSource::Custom(name) = source else {
                continue;
            };
            ui.horizontal(|ui| {
                if theme::icon_button(
                    ui,
                    Icon::Close,
                    &format!("Remove {name} track"),
                    26.0,
                    MUTED,
                )
                .clicked()
                {
                    remove = Some(index);
                }
                ui.add(egui::Label::new(name).truncate())
                    .on_hover_text(name);
            });
        }
        if let Some(index) = remove {
            sources.remove(index);
            self.problem = None;
        }
    }

    fn custom_input(&mut self, ui: &mut egui::Ui, sources: &mut Vec<AudioSource>) {
        let full = sources.len() >= MAX_APP_TRACKS;
        ui.add_enabled_ui(!full, |ui| {
            ui.horizontal(|ui| {
                let input = ui.add(
                    egui::TextEdit::singleline(&mut self.executable)
                        .hint_text("App file name, e.g. firefox.exe")
                        .desired_width((ui.available_width() - 150.0).clamp(100.0, 310.0))
                        .margin(Vec2::new(9.0, 7.0))
                        .char_limit(255),
                );
                if input.changed() {
                    self.problem = None;
                }
                let ready = ui.is_enabled() && !self.executable.trim().is_empty();
                let add = ui
                    .add_enabled_ui(ready, |ui| {
                        theme::action(ui, Icon::Import, "Add app", false)
                    })
                    .inner;
                if ready
                    && (add.clicked()
                        || (input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))))
                {
                    self.add_executable(sources);
                }
            });
        });
        if full {
            ui.label(
                RichText::new("Remove a track to choose another app.")
                    .size(13.0)
                    .color(theme::accent()),
            );
        } else if let Some(problem) = &self.problem {
            ui.colored_label(RED, problem);
        }
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, sources: &mut Vec<AudioSource>, locked: bool) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("App tracks").font(theme::bold(17.0)));
            ui.label(
                RichText::new(format!("{} of {MAX_APP_TRACKS} selected", sources.len()))
                    .size(13.0)
                    .color(MUTED),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !locked && *sources != default_sources(),
                        egui::Button::new("Use defaults"),
                    )
                    .clicked()
                {
                    *sources = default_sources();
                    self.executable.clear();
                    self.problem = None;
                }
            });
        });
        ui.label(RichText::new("Unchecked apps stay on Desktop. Each selected app gets its own track, even when silent.").size(13.0).color(MUTED));
        ui.add_enabled_ui(!locked, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.spacing_mut().interact_size.y = 27.0;
            self.presets(ui, sources);
            self.custom_tracks(ui, sources);
            ui.add_space(6.0);
            self.custom_input(ui, sources);
        });
        ui.label(RichText::new("Tabs in the same browser share audio. Add a browser by its .exe name to give it a separate track.").size(13.0).color(MUTED));
    }
}
