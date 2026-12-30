use super::*;
use crate::editor::MAX_TRACK_GAIN;
use crate::player::Player;

pub(super) fn level(ui: &mut egui::Ui, value: &mut f32, width: f32) -> bool {
    volume_slider(ui, value, width, false)
}

fn volume_slider(ui: &mut egui::Ui, value: &mut f32, width: f32, boost: bool) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width.max(20.0), 28.0), Sense::click_and_drag());
    let track = rect.shrink2(Vec2::new(6.0, 12.0));
    let unity = if boost { 0.6 } else { 1.0 };
    let maximum = if boost { MAX_TRACK_GAIN } else { 1.0 };
    let before = *value;
    if boost && response.double_clicked() {
        *value = 1.0;
    } else if let Some(pos) = response.interact_pointer_pos()
        && (response.clicked() || response.dragged())
    {
        let fraction = ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0);
        *value = if boost && (fraction - unity).abs() * track.width() <= 4.0 {
            1.0
        } else if fraction <= unity {
            fraction / unity
        } else {
            MAX_TRACK_GAIN.powf((fraction - unity) / (1.0 - unity))
        };
    }
    if response.has_focus() {
        let change = ui.input_mut(|i| {
            i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight) as i32
                - i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft) as i32
        });
        let step = if *value > 1.0 || (*value == 1.0 && change > 0) {
            0.1
        } else {
            0.05
        };
        let next = (*value + change as f32 * step).clamp(0.0, maximum);
        *value = if (*value < 1.0 && next >= 1.0) || (*value > 1.0 && next <= 1.0) {
            1.0
        } else {
            next
        };
    }
    let fraction = if *value <= 1.0 {
        *value * unity
    } else {
        unity + (1.0 - unity) * value.log(MAX_TRACK_GAIN)
    };
    let x = track.left() + track.width() * fraction;
    let p = ui.painter();
    if response.has_focus() {
        p.rect_stroke(
            rect,
            5,
            Stroke::new(1.0_f32, theme::accent()),
            egui::StrokeKind::Inside,
        );
    }
    p.rect_filled(track, 2, LINE);
    p.rect_filled(
        Rect::from_min_max(track.min, egui::pos2(x, track.bottom())),
        2,
        theme::accent(),
    );
    if boost {
        let mark = track.left() + track.width() * unity;
        p.vline(
            mark,
            track.top() - 3.0..=track.bottom() + 3.0,
            Stroke::new(1.5_f32, MUTED),
        );
    }
    p.circle_filled(
        egui::pos2(x, track.center().y),
        if response.hovered() || response.has_focus() {
            6.0
        } else {
            5.0
        },
        TEXT,
    );
    let tooltip = if boost {
        let db = if *value > 1.0 {
            format!(" (+{:.1} dB)", 20.0 * value.log10())
        } else {
            String::new()
        };
        format!(
            "{:.0}%{db}\nDrag past the mark to boost up to 400%. Double-click to reset to 100%.",
            *value * 100.0
        )
    } else {
        format!("{:.0}%", *value * 100.0)
    };
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tooltip);
    *value != before
}

#[derive(Default)]
pub(super) struct Mixer {
    restored: Vec<f32>,
    before_mute: Option<Vec<f32>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SaveMode {
    Original,
    Copy,
}

impl Mixer {
    fn toggle(&mut self, player: &mut Player, index: usize) {
        self.before_mute = None;
        let gain = player.track_volume(index);
        if gain > 0.0 {
            self.restored[index] = gain;
            player.set_track_volume(index, 0.0);
        } else {
            player.set_track_volume(index, self.restored[index]);
        }
    }

    fn toggle_all(&mut self, player: &mut Player) {
        let count = player.audio_tracks().len();
        let gains: Vec<_> = (0..count).map(|i| player.track_volume(i)).collect();
        if gains.iter().any(|gain| *gain > 0.0) {
            self.before_mute = Some(gains);
            player.set_track_volumes(&vec![0.0; count]);
        } else if let Some(previous) = self.before_mute.take().filter(|mix| mix.len() == count) {
            player.set_track_volumes(&previous);
        } else if player.has_combined_audio() {
            player.reset_audio_mix();
        } else {
            player.set_track_volumes(&self.restored);
        }
    }

    pub(super) fn controls(
        &mut self,
        ui: &mut egui::Ui,
        player: &mut Player,
        exporting: bool,
        editing: bool,
    ) -> Option<SaveMode> {
        let count = player.audio_tracks().len();
        if count == 0 {
            if !player.is_loading() && player.error().is_none() {
                ui.label(RichText::new("No audio").color(MUTED));
            }
            return None;
        }
        self.restored.resize(count, 1.0);
        for (index, restored) in self.restored.iter_mut().enumerate().take(count) {
            let gain = player.track_volume(index);
            if gain > 0.0 {
                *restored = gain;
            }
        }
        let mut save = None;
        let response =
            theme::secondary(ui, "Audio mixer").on_hover_text(player.audio_tracks().join(" · "));
        egui::Popup::from_toggle_button_response(&response)
            .align(egui::RectAlign::TOP_END)
            .gap(10.0)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .layout(Layout::top_down(Align::Min))
            .frame(
                egui::Frame::popup(ui.style())
                    .fill(PANEL)
                    .inner_margin(16)
                    .corner_radius(10),
            )
            .show(|ui| {
                ui.set_width(414.0);
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Audio mixer").font(theme::bold(17.0)));
                    let caption = if count == 1 {
                        "1 track".to_owned()
                    } else {
                        format!("{count} tracks")
                    };
                    ui.label(RichText::new(caption).size(13.0).color(MUTED));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::icon_button(ui, Icon::Close, "Close", 27.0, MUTED).clicked() {
                            ui.close();
                        }
                        if theme::icon_button(
                            ui,
                            Icon::Refresh,
                            "Reset audio mix",
                            27.0,
                            MUTED,
                        )
                        .clicked()
                        {
                            player.reset_audio_mix();
                            self.restored.fill(1.0);
                            self.before_mute = None;
                        }
                    });
                });
                ui.horizontal(|ui| {
                    if theme::secondary(ui, if player.is_playing() { "Pause preview" } else { "Play preview" }).clicked() {
                        player.toggle();
                    }
                    ui.add_space(6.0);
                    ui.label(RichText::new("Listen").color(MUTED))
                        .on_hover_text("Preview volume only. It won’t affect the saved mix.");
                    let mut volume = player.volume();
                    if level(ui, &mut volume, 150.0) {
                        player.set_volume(volume);
                    }
                    ui.label(RichText::new(format!("{:.0}%", volume * 100.0)).color(MUTED));
                });
                ui.separator();
                if player.has_combined_audio() {
                    ui.label(RichText::new("Choose All Audio or mix the separate tracks.").size(13.0).color(MUTED));
                }
                let space_above_button = response.rect.top() - ui.ctx().content_rect().top();
                egui::ScrollArea::vertical()
                    .id_salt("mixer-tracks")
                    .max_height((space_above_button - 268.0).clamp(72.0, 300.0))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.spacing_mut().interact_size.y = 32.0;
                        for index in 0..count {
                            ui.push_id(index, |ui| {
                                ui.horizontal(|ui| {
                                    let mut gain = player.track_volume(index);
                                    if theme::icon_button(
                                        ui,
                                        if gain == 0.0 {
                                            Icon::Mute
                                        } else {
                                            Icon::Speaker
                                        },
                                        if gain == 0.0 {
                                            "Unmute track"
                                        } else {
                                            "Mute track"
                                        },
                                        32.0,
                                        if gain == 0.0 { MUTED } else { TEXT },
                                    )
                                    .clicked()
                                    {
                                        self.toggle(player, index);
                                        gain = player.track_volume(index);
                                    }
                                    let (r, response) = ui.allocate_exact_size(
                                        Vec2::new(134.0, 27.0),
                                        Sense::hover(),
                                    );
                                    theme::clipped_text(
                                        ui.painter(),
                                        r,
                                        &player.audio_tracks()[index],
                                        theme::bold(14.0),
                                        if gain == 0.0 { MUTED } else { TEXT },
                                    );
                                    response.on_hover_text(&player.audio_tracks()[index]);
                                    if volume_slider(ui, &mut gain, 150.0, true) {
                                        self.before_mute = None;
                                        if gain > 0.0 {
                                            self.restored[index] = gain;
                                        }
                                        player.set_track_volume(index, gain);
                                    }
                                    ui.label(
                                        RichText::new(format!("{:.0}%", gain * 100.0))
                                            .size(13.0)
                                            .color(if gain > 1.0 { theme::accent() } else { MUTED }),
                                    );
                                })
                            });
                        }
                    });
                let silent = (0..count).all(|i| player.track_volume(i) == 0.0);
                ui.separator();
                if silent {
                    ui.label(RichText::new("All tracks are muted. The saved mix will be silent.").size(13.0).color(RED));
                }
                ui.label(RichText::new(if editing {
                    "Save a copy to keep your trim and audio together. Save on original changes only the audio in Kidal."
                } else {
                    "Save on original remembers these levels in Kidal. Save copy creates a new MP4."
                }).size(13.0).color(MUTED));
                ui.horizontal(|ui| {
                    if theme::secondary(ui, if silent { "Unmute all" } else { "Mute all" })
                        .clicked()
                    {
                        self.toggle_all(player);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if exporting || player.error().is_some() {
                            ui.disable();
                        }
                        if theme::primary(ui, if exporting { "Exporting…" } else { "Save copy" }).clicked() {
                            save = Some(SaveMode::Copy);
                            ui.close();
                        }
                        if theme::secondary(ui, "Save on original")
                            .on_hover_text("Save these track levels for this clip in Kidal without rewriting the video.")
                            .clicked() {
                            save = Some(SaveMode::Original);
                            ui.close();
                        }
                    });
                });
            });
        save
    }
}
