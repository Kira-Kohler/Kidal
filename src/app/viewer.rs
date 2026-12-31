use super::*;
use crate::player::Player;
use egui::{Align2, Key, pos2, vec2};

const MIN_TRIM_SECONDS: f64 = 0.01;
const STRIP_FRAMES: usize = 12;
const FRAME_WIDTH: usize = 144;
const FRAME_HEIGHT: usize = 80;
const GRIP_SIZE: Vec2 = vec2(16.0, 48.0);

#[derive(Default)]
enum Filmstrip {
    #[default]
    Idle,
    Loading(mpsc::Receiver<Option<egui::ColorImage>>),
    Ready(egui::TextureHandle),
    Unavailable,
}

impl Filmstrip {
    fn update(&mut self, path: &std::path::Path, seconds: f64, ctx: &egui::Context) {
        if let Self::Loading(rx) = self {
            *self = match rx.try_recv() {
                Ok(Some(image)) => Self::Ready(ctx.load_texture(
                    "Clip timeline",
                    image,
                    egui::TextureOptions::LINEAR,
                )),
                Err(mpsc::TryRecvError::Empty) => return,
                _ => Self::Unavailable,
            };
        }
        if !matches!(self, Self::Idle) || !seconds.is_finite() || seconds <= 0.0 {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let path = path.to_path_buf();
        let ctx = ctx.clone();
        *self = Self::Loading(receiver);
        std::thread::spawn(move || {
            let _ = sender.send(Self::read(&path, seconds));
            ctx.request_repaint();
        });
    }

    fn read(path: &std::path::Path, seconds: f64) -> Option<egui::ColorImage> {
        let mut command = library::hidden_command(library::ffmpeg_program());
        let filter = format!(
            "setpts=PTS-STARTPTS,fps={STRIP_FRAMES}/{seconds:.6}:start_time=0:eof_action=pass,scale={FRAME_WIDTH}:{FRAME_HEIGHT}:force_original_aspect_ratio=increase:flags=fast_bilinear,crop={FRAME_WIDTH}:{FRAME_HEIGHT},setsar=1"
        );
        command
            .args([
                "-v",
                "error",
                "-nostdin",
                "-threads",
                "1",
                "-skip_frame",
                "nokey",
                "-i",
            ])
            .arg(path)
            .args([
                "-map",
                "0:v:0",
                "-an",
                "-sn",
                "-filter_threads",
                "1",
                "-vf",
                &filter,
                "-frames:v",
                &STRIP_FRAMES.to_string(),
                "-pix_fmt",
                "rgba",
                "-f",
                "rawvideo",
                "pipe:1",
            ]);
        let output = library::run_media_command(command, Duration::from_secs(5)).ok()?;
        let frame_bytes = FRAME_WIDTH * FRAME_HEIGHT * 4;
        if !output.status.success() || output.stdout.len() < frame_bytes {
            return None;
        }
        let mut pixels = output.stdout;
        pixels.truncate(pixels.len() / frame_bytes * frame_bytes);
        while pixels.len() < STRIP_FRAMES * frame_bytes {
            pixels.extend_from_within(pixels.len() - frame_bytes..);
        }
        Some(egui::ColorImage::from_rgba_unmultiplied(
            [FRAME_WIDTH, FRAME_HEIGHT * STRIP_FRAMES],
            &pixels,
        ))
    }

    fn paint_frame(&self, p: &egui::Painter, rect: Rect, index: usize) {
        let Self::Ready(texture) = self else { return };
        let h = 1.0 / STRIP_FRAMES as f32;
        let aspect = rect.aspect_ratio() * FRAME_HEIGHT as f32 / FRAME_WIDTH as f32;
        let uv = Rect::from_center_size(
            pos2(0.5, (index as f32 + 0.5) * h),
            vec2(aspect.min(1.0), h / aspect.max(1.0)),
        );
        p.image(texture.id(), rect, uv, Color32::WHITE);
    }
}

fn fine_time(seconds: f64) -> String {
    let ticks = (seconds * 100.0).round() as u64;
    format!(
        "{}:{:02}.{:02}",
        ticks / 6000,
        ticks / 100 % 60,
        ticks % 100
    )
}

pub(super) fn video_click(response: egui::Response, player: &mut Player) -> bool {
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.clicked() {
        player.toggle();
    }
    response.double_clicked()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragTarget {
    Position,
    Start,
    End,
}

#[derive(Clone, Copy)]
enum ExportIntent {
    Save,
    Share,
}

pub(super) struct Viewer {
    clip: Clip,
    player: Player,
    mixer: mixer::Mixer,
    editing: bool,
    start: f64,
    end: f64,
    scrub: Option<f64>,
    drag: Option<DragTarget>,
    previewing: bool,
    filmstrip: Filmstrip,
}

impl Viewer {
    pub(super) fn pause(&mut self) {
        self.previewing = false;
        self.player.pause();
    }

    pub(super) fn editing(&self) -> bool {
        self.editing
    }

    pub(super) fn path(&self) -> &std::path::Path {
        &self.clip.path
    }

    fn seek(&mut self, time: f64) {
        self.previewing = false;
        self.player.seek(time);
    }

    fn set_start(&mut self) {
        self.start = self
            .player
            .position()
            .min((self.end - MIN_TRIM_SECONDS).max(0.0));
        self.previewing = false;
    }

    fn set_end(&mut self) {
        self.end = self
            .player
            .position()
            .max(self.start + MIN_TRIM_SECONDS)
            .min(self.player.duration());
        self.previewing = false;
    }

    fn can_save(&self) -> bool {
        self.player.error().is_none() && self.end > self.start && self.player.duration() > 0.0
    }

    fn trim_controls(&mut self, ui: &mut egui::Ui) {
        let duration = self.player.duration();
        ui.add_enabled_ui(duration > 0.0 && self.player.error().is_none(), |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                let compact = ui.available_width() < 790.0;
                if theme::secondary(ui, "Set start")
                    .on_hover_text("Start the selection here (I)")
                    .clicked()
                {
                    self.set_start();
                }
                let start = ui
                    .add(
                        egui::DragValue::new(&mut self.start)
                            .range(0.0..=(self.end - MIN_TRIM_SECONDS).max(0.0))
                            .update_while_editing(false)
                            .speed(0.02)
                            .fixed_decimals(2)
                            .suffix(" s"),
                    )
                    .on_hover_text("Drag to adjust the start or click to type seconds");
                if start.drag_stopped() || (start.lost_focus() && start.changed()) {
                    self.seek(self.start);
                }
                ui.add_space(6.0);
                if theme::secondary(ui, "Set end")
                    .on_hover_text("End the selection here (O)")
                    .clicked()
                {
                    self.set_end();
                }
                let end = ui
                    .add(
                        egui::DragValue::new(&mut self.end)
                            .range((self.start + MIN_TRIM_SECONDS).min(duration)..=duration)
                            .update_while_editing(false)
                            .speed(0.02)
                            .fixed_decimals(2)
                            .suffix(" s"),
                    )
                    .on_hover_text("Drag to adjust the end or click to type seconds");
                if end.drag_stopped() || (end.lost_focus() && end.changed()) {
                    self.seek(self.end);
                }
                ui.add_space(5.0);
                let reset = if compact {
                    theme::icon_button(ui, Icon::Refresh, "Reset selection", 30.0, MUTED)
                } else {
                    theme::action(ui, Icon::Refresh, "Reset", false)
                };
                if reset.clicked() {
                    self.start = 0.0;
                    self.end = duration;
                    self.previewing = false;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let playing = self.previewing && self.player.is_playing();
                    let preview_label = if playing {
                        "Stop preview"
                    } else if compact {
                        "Preview"
                    } else {
                        "Preview selection"
                    };
                    if theme::action(
                        ui,
                        if playing { Icon::Stop } else { Icon::Play },
                        preview_label,
                        false,
                    )
                    .on_hover_text("Play only the part you’re keeping")
                    .clicked()
                    {
                        if playing {
                            self.player.toggle();
                            self.previewing = false;
                        } else {
                            if (self.player.position() - self.start).abs() > 0.001 {
                                self.player.seek(self.start);
                            }
                            if !self.player.is_playing() {
                                self.player.toggle();
                            }
                            self.previewing = true;
                        }
                    }
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("{} selected", fine_time(self.end - self.start)))
                            .font(theme::bold(14.0))
                            .color(theme::accent()),
                    );
                });
            });
        });
    }
}

pub(super) fn video_stage(
    ui: &mut egui::Ui,
    player: &mut Player,
    preview: Option<&egui::TextureHandle>,
    fullscreen: bool,
    editing: bool,
) -> (bool, Option<egui::Ui>) {
    let area = ui.available_rect_before_wrap();
    let controls_height = if editing { 159.0 } else { 82.0 };
    let controls = Rect::from_min_max(area.left_bottom() - vec2(0.0, controls_height), area.max);
    let show_controls = if fullscreen {
        let now = ui.input(|input| input.time);
        let id = ui.id().with("last_player_input");
        let active = ui.input(|i| {
            i.pointer.delta() != Vec2::ZERO
                || i.pointer.any_down()
                || i.pointer.hover_pos().is_some_and(|p| controls.contains(p))
                || !i.keys_down.is_empty()
        });
        let shown = active
            || !player.is_playing()
            || player.is_loading()
            || egui::Popup::is_any_open(ui.ctx());
        let last = ui.data_mut(|data| {
            let time = data.get_temp_mut_or_insert_with(id, || now);
            if shown {
                *time = now;
            }
            *time
        });
        if now - last < 2.4 {
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(2.4 - (now - last)));
            true
        } else {
            false
        }
    } else {
        true
    };
    let rect = if fullscreen {
        area
    } else {
        Rect::from_min_max(area.min, controls.right_top())
    };
    let height = rect.height();
    let hit = if show_controls {
        Rect::from_min_max(area.min, controls.right_top())
    } else {
        rect
    };
    let response = ui.interact(hit, ui.id().with("video"), Sense::click());
    let p = &ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    p.rect_filled(
        rect,
        0,
        if fullscreen {
            Color32::BLACK
        } else {
            Color32::from_rgb(7, 11, 19)
        },
    );
    if let Some(texture) = player.texture().or(preview) {
        let scale = (rect.size() / texture.size_vec2()).min_elem();
        let fit = Rect::from_center_size(rect.center(), texture.size_vec2() * scale);
        p.image(
            texture.id(),
            fit,
            Rect::from_min_max(egui::Pos2::ZERO, pos2(1.0, 1.0)),
            if player.texture().is_some() {
                Color32::WHITE
            } else {
                Color32::from_gray(145)
            },
        );
    }
    if let Some(error) = player.error() {
        p.rect_filled(rect, 0, Color32::from_black_alpha(175));
        let mut job = egui::text::LayoutJob::simple(
            error.to_owned(),
            FontId::proportional(15.0),
            TEXT,
            (rect.width() - 80.0).clamp(60.0, 540.0),
        );
        job.wrap.max_rows = ((height - 80.0) / 22.0).clamp(1.0, 5.0) as usize;
        job.halign = Align::Center;
        let message = p.layout_job(job);
        let top = rect.center() - vec2(0.0, message.size().y * 0.5 + 15.0);
        p.text(
            top + vec2(0.0, message.size().y + 22.0),
            Align2::CENTER_CENTER,
            "Click to try again",
            theme::bold(14.0),
            theme::accent(),
        );
        p.galley(top, message, TEXT);
    } else if player.is_loading() {
        egui::Spinner::new()
            .color(theme::accent())
            .paint_at(ui, Rect::from_center_size(rect.center(), Vec2::splat(32.0)));
    } else if !player.is_playing() && !editing {
        browser::play_overlay(p, rect, 32.0);
    }
    if player.error().is_none()
        && let Some(warning) = player.warning()
    {
        let banner = Rect::from_min_size(
            rect.min + vec2(10.0, 10.0),
            vec2((rect.width() - 20.0).min(670.0), 30.0),
        );
        p.rect_filled(banner, 5, Color32::from_black_alpha(215));
        theme::clipped_text(
            p,
            banner.shrink2(vec2(9.0, 0.0)),
            warning,
            FontId::proportional(13.0),
            TEXT,
        );
    }
    let toggle = video_click(response, player);
    if !show_controls {
        ui.ctx().set_cursor_icon(egui::CursorIcon::None);
        return (toggle, None);
    }
    let background = if fullscreen {
        Color32::from_black_alpha(174)
    } else {
        SIDEBAR
    };
    ui.painter().rect_filled(controls, 0, background);
    let bounds = controls.shrink2(vec2(22.0, 2.0));
    let mut bar = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(bounds)
            .layout(Layout::top_down(Align::Min)),
    );
    bar.spacing_mut().item_spacing.y = 0.0;
    (toggle, Some(bar))
}

pub(super) struct Trim<'a> {
    start: &'a mut f64,
    end: &'a mut f64,
    drag: &'a mut Option<DragTarget>,
    filmstrip: &'a Filmstrip,
}

pub(super) fn timeline(
    ui: &mut egui::Ui,
    player: &mut Player,
    scrub: &mut Option<f64>,
    mut trim: Option<Trim<'_>>,
) -> bool {
    let mut moved = false;
    let duration = player.duration();
    let editing = trim.is_some();
    let height = if editing { 65.0 } else { 30.0 };
    let (r, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click_and_drag());
    let track = if editing {
        r.shrink2(vec2(10.0, 10.0))
    } else {
        r.shrink2(vec2(7.0, 13.0))
    };
    let p = &ui.painter().clone();
    p.rect_filled(track, 3, if editing { PANEL } else { LINE });
    if duration <= 0.0 || track.width() <= 0.0 {
        return false;
    }
    let at = |time: f64| track.left() + track.width() * (time / duration).clamp(0.0, 1.0) as f32;
    let time_at = |x: f32| ((x - track.left()) / track.width()).clamp(0.0, 1.0) as f64 * duration;
    let start = trim.as_ref().map_or(track.left(), |range| at(*range.start));
    let end = trim.as_ref().map_or(track.right(), |range| at(*range.end));
    let target = |x: f32| {
        let from = (x - start).abs();
        let to = (x - end).abs();
        if !editing || from.min(to) > 12.0 {
            DragTarget::Position
        } else if from <= to {
            DragTarget::Start
        } else {
            DragTarget::End
        }
    };
    if response.drag_started()
        && let Some(range) = &mut trim
    {
        *range.drag = ui
            .input(|i| i.pointer.press_origin())
            .map(|pos| target(pos.x));
    }
    let dragging = trim.as_ref().and_then(|range| *range.drag);
    if let Some(pos) = response.interact_pointer_pos() {
        if response.dragged() {
            let time = time_at(pos.x);
            *scrub = Some(match (&mut trim, dragging) {
                (Some(range), Some(DragTarget::Start)) => {
                    *range.start = time.min((*range.end - MIN_TRIM_SECONDS).max(0.0));
                    *range.start
                }
                (Some(range), Some(DragTarget::End)) => {
                    *range.end = time.max(*range.start + MIN_TRIM_SECONDS).min(duration);
                    *range.end
                }
                _ => time,
            });
        }
        if response.clicked() {
            let time = match target(pos.x) {
                DragTarget::Start => trim.as_ref().map_or(0.0, |range| *range.start),
                DragTarget::End => trim.as_ref().map_or(duration, |range| *range.end),
                DragTarget::Position => time_at(pos.x),
            };
            player.seek(time);
            moved = true;
        }
    }
    if response.drag_stopped() {
        if let Some(range) = &mut trim {
            *range.drag = None;
        }
        if let Some(time) = scrub.take() {
            player.seek(time);
            moved = true;
        }
    }
    let x = at(scrub.unwrap_or(player.position()));
    if let Some(range) = &trim {
        let from = at(*range.start);
        let to = at(*range.end);
        let width = track.width() / STRIP_FRAMES as f32;
        for index in 0..STRIP_FRAMES {
            let left = track.left() + width * index as f32;
            let frame = Rect::from_min_size(pos2(left, track.top()), vec2(width, track.height()));
            range.filmstrip.paint_frame(p, frame, index);
            if index != 0 {
                p.vline(
                    left,
                    track.y_range(),
                    Stroke::new(1.0_f32, Color32::from_black_alpha(100)),
                );
            }
        }
        let edge = |from, to| Rect::from_min_max(pos2(from, track.top()), pos2(to, track.bottom()));
        for cut in [edge(track.left(), from), edge(to, track.right())] {
            p.rect_filled(cut, 0, Color32::from_black_alpha(186));
        }
        p.rect_stroke(
            edge(from, to),
            2,
            Stroke::new(2.0_f32, theme::accent()),
            egui::StrokeKind::Inside,
        );
        for (center, kind) in [(from, DragTarget::Start), (to, DragTarget::End)] {
            let focused = dragging == Some(kind)
                || response
                    .hover_pos()
                    .is_some_and(|point| target(point.x) == kind);
            let handle = Rect::from_center_size(pos2(center, r.center().y), GRIP_SIZE);
            let accent = if focused {
                theme::accent().lerp_to_gamma(TEXT, 0.33)
            } else {
                theme::accent()
            };
            p.rect_filled(handle, 4, accent);
            for offset in [-1.6, 1.6] {
                p.vline(
                    center + offset,
                    (r.center().y - 7.0)..=(r.center().y + 7.0),
                    Stroke::new(1.4_f32, theme::contrast(accent)),
                );
            }
        }
        let marker = pos2(x, track.top() - 3.0);
        p.vline(
            x,
            marker.y..=(track.bottom() + 4.0),
            Stroke::new(4.0_f32, Color32::from_black_alpha(128)),
        );
        p.vline(
            x,
            marker.y..=(track.bottom() + 4.0),
            Stroke::new(2.0_f32, TEXT),
        );
        p.add(egui::Shape::convex_polygon(
            vec![
                marker + vec2(-6.0, -4.0),
                marker + vec2(6.0, -4.0),
                marker + vec2(0.0, 4.0),
            ],
            TEXT,
            Stroke::NONE,
        ));
    } else {
        p.rect_filled(
            Rect::from_min_max(track.min, pos2(x, track.bottom())),
            3,
            theme::accent(),
        );
        p.circle_filled(
            pos2(x, r.center().y),
            if response.hovered() || response.dragged() {
                7.0
            } else {
                5.0
            },
            TEXT,
        );
    }
    if let Some(pos) = response
        .hover_pos()
        .or_else(|| response.interact_pointer_pos())
    {
        let time = scrub.unwrap_or_else(|| time_at(pos.x));
        let role = dragging.unwrap_or_else(|| target(pos.x));
        let frame = trim
            .as_ref()
            .map(|range| range.filmstrip)
            .filter(|strip| matches!(strip, Filmstrip::Ready(_)));
        let w = r.width().min(if frame.is_some() {
            148.0
        } else if editing {
            120.0
        } else {
            84.0
        });
        let h = if frame.is_some() { 106.0 } else { 24.0 };
        let tip = Rect::from_center_size(
            pos2(
                at(time).clamp(r.left() + w * 0.5, r.right() - w * 0.5),
                r.top() - h * 0.5,
            ),
            vec2(w, h),
        );
        let p = ui.painter().with_clip_rect(ui.ctx().content_rect());
        p.rect_filled(tip, 5, HOVER);
        if let Some(strip) = frame {
            let index = ((time / duration * STRIP_FRAMES as f64) as usize).min(STRIP_FRAMES - 1);
            let image = Rect::from_min_size(tip.min + vec2(2.0, 2.0), vec2(w - 4.0, 80.0));
            strip.paint_frame(&p, image, index);
        }
        let label = match role {
            DragTarget::Start => format!("Start  {}", fine_time(time)),
            DragTarget::End => format!("End  {}", fine_time(time)),
            DragTarget::Position if editing => fine_time(time),
            _ => format_duration(time.floor()),
        };
        p.text(
            tip.center_bottom() - vec2(0.0, 12.0),
            Align2::CENTER_CENTER,
            label,
            theme::bold(12.0),
            TEXT,
        );
        let cursor = if role == DragTarget::Position {
            egui::CursorIcon::PointingHand
        } else {
            egui::CursorIcon::ResizeHorizontal
        };
        response.on_hover_and_drag_cursor(cursor);
    }
    moved
}

fn skip_button(ui: &mut egui::Ui, forward: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(35.0), Sense::click());
    let label = if forward {
        "Forward 5 seconds (→)"
    } else {
        "Back 5 seconds (←)"
    };
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    let p = ui.painter();
    let hot = response.hovered() || response.has_focus();
    let color = if hot { TEXT } else { MUTED };
    if hot {
        p.rect_filled(rect, 10, HOVER);
    }
    let sign = if forward { 1.0 } else { -1.0 };
    let center = rect.center() + vec2(0.0, 1.0);
    let at = |angle: f32| center + vec2(angle.sin() * sign, -angle.cos()) * 10.0;
    let points = (0..=24)
        .map(|i| at(0.98 + (i as f32 / 24.0) * 5.3))
        .collect();
    p.add(egui::Shape::line(points, Stroke::new(1.5_f32, color)));
    let tip = at(0.0);
    p.add(egui::Shape::convex_polygon(
        vec![
            tip + vec2(-sign, -3.4),
            tip + vec2(4.5 * sign, 0.0),
            tip + vec2(-sign, 3.4),
        ],
        color,
        Stroke::NONE,
    ));
    p.text(center, Align2::CENTER_CENTER, "5", theme::bold(11.0), color);
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
        .clicked()
}

fn play_button(ui: &mut egui::Ui, player: &mut Player) {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::click());
    let playing = player.is_playing();
    let label = if playing {
        "Pause (Space)"
    } else {
        "Play (Space)"
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    theme::glass(
        ui,
        rect,
        20,
        true,
        response.hovered() || response.has_focus(),
    );
    let p = ui.painter();
    let color = theme::contrast(theme::accent());
    let c = rect.center();
    if playing {
        for x in [-4.0, 4.0] {
            p.rect_filled(
                Rect::from_center_size(c + vec2(x, 0.0), vec2(4.5, 15.0)),
                1,
                color,
            );
        }
    } else {
        p.add(egui::Shape::convex_polygon(
            vec![
                c + vec2(-5.0, -8.0),
                c + vec2(8.5, 0.0),
                c + vec2(-5.0, 8.0),
            ],
            color,
            Stroke::NONE,
        ));
    }
    if response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
        .clicked()
    {
        player.toggle();
    }
}

impl MedalApp {
    pub(super) fn playback_controls(
        &mut self,
        ui: &mut egui::Ui,
        player: &mut Player,
        scrub: Option<f64>,
        adjacent: Option<(bool, bool)>,
        mix: Option<(&mut mixer::Mixer, bool)>,
    ) -> (isize, Option<mixer::SaveMode>) {
        let mut step = 0;
        let mut save = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if let Some((previous, _)) = adjacent {
                ui.add_enabled_ui(previous, |ui| {
                    if theme::icon_button(ui, Icon::Previous, "Previous clip", 34.0, MUTED)
                        .clicked()
                    {
                        step = -1;
                    }
                });
            }
            ui.add_enabled_ui(player.duration() > 0.0, |ui| {
                if skip_button(ui, false) {
                    player.seek(player.position() - 5.0);
                }
            });
            play_button(ui, player);
            ui.add_enabled_ui(player.duration() > 0.0, |ui| {
                if skip_button(ui, true) {
                    player.seek(player.position() + 5.0);
                }
            });
            if let Some((_, next)) = adjacent {
                ui.add_enabled_ui(next, |ui| {
                    if theme::icon_button(ui, Icon::Next, "Next clip", 34.0, MUTED).clicked() {
                        step = 1;
                    }
                });
            }
            ui.add_space(12.0);
            let current = scrub.unwrap_or_else(|| player.position());
            let editing = mix.as_ref().is_some_and(|(_, editing)| *editing);
            let format_time = |time| {
                if editing {
                    fine_time(time)
                } else {
                    format_duration(time)
                }
            };
            ui.label(
                RichText::new(format_time(if editing { current } else { current.floor() }))
                    .font(theme::bold(14.0)),
            );
            ui.label(RichText::new(format!("/  {}", format_time(player.duration()))).color(MUTED));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::icon_button(
                    ui,
                    if self.fullscreen {
                        Icon::Shrink
                    } else {
                        Icon::Expand
                    },
                    if self.fullscreen {
                        "Exit fullscreen (Esc)"
                    } else {
                        "Fullscreen (F)"
                    },
                    36.0,
                    TEXT,
                )
                .clicked()
                {
                    self.toggle_fullscreen(ui.ctx());
                }
                ui.add_space(8.0);
                if let Some((mixer, editing)) = mix {
                    save = mixer.controls(ui, player, self.exporting, editing);
                    ui.add_space(12.0);
                }
                let mut gain = player.volume();
                if mixer::level(ui, &mut gain, 100.0) {
                    player.set_volume(gain);
                }
                if theme::icon_button(
                    ui,
                    if player.volume() == 0.0 {
                        Icon::Mute
                    } else {
                        Icon::Speaker
                    },
                    "Mute or unmute (M)",
                    34.0,
                    TEXT,
                )
                .clicked()
                {
                    self.mute(player);
                }
            });
        });
        (step, save)
    }

    pub(super) fn open_clip(&mut self, ctx: &egui::Context, clip: Clip, editing: bool) {
        self.selection = None;
        self.online.stop_playback();
        self.leave_sign_in();
        let mut player = Player::open(clip.path.clone(), ctx);
        player.set_volume(self.volume);
        if editing {
            player.toggle();
        }
        self.viewer = Some(Viewer {
            clip,
            player,
            mixer: mixer::Mixer::default(),
            editing,
            start: 0.0,
            end: 0.0,
            scrub: None,
            drag: None,
            previewing: false,
            filmstrip: Filmstrip::default(),
        });
        ctx.request_repaint();
    }

    pub(super) fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        self.fullscreen = !self.fullscreen;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
    }

    fn export(&mut self, ctx: &egui::Context, viewer: &Viewer, intent: ExportIntent) {
        if self.exporting {
            return;
        }
        self.exporting = true;
        let (start, end) = if viewer.editing {
            (viewer.start, viewer.end)
        } else {
            (0.0, viewer.player.duration())
        };
        let gains: Vec<_> = (0..viewer.player.audio_tracks().len())
            .map(|index| viewer.player.track_volume(index))
            .collect();
        let input = viewer.clip.path.clone();
        let output = self.config.capture.output_directory.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = if gains.is_empty() || gains == [1.0] {
                crate::editor::trim_clip(&input, &output, start, end)
            } else {
                crate::editor::trim_with_mix(&input, &output, start, end, &gains)
            };
            let event = match intent {
                ExportIntent::Save => BackgroundEvent::Exported(result),
                ExportIntent::Share => BackgroundEvent::EditedForSharing(input, result),
            };
            let _ = tx.send(event);
            ctx.request_repaint();
        });
    }

    pub(super) fn mute(&mut self, player: &mut Player) {
        if player.volume() == 0.0 {
            player.set_volume(self.unmuted_volume);
        } else {
            self.unmuted_volume = player.volume();
            player.set_volume(0.0);
        }
    }

    fn copy_preview_video(&mut self, ctx: &egui::Context, view: &Viewer) {
        let tracks = view.player.audio_tracks().len();
        let gains = (0..tracks)
            .map(|index| view.player.track_volume(index))
            .collect::<Vec<_>>();
        if !view.editing
            && (view.player.current_mix_is_saved()
                || tracks <= 1
                    && gains.iter().all(|gain| *gain == 1.0)
                    && matches!(crate::editor::saved_mix_revision(&view.clip.path), Ok(None)))
        {
            self.copy_video(view.clip.path.clone(), ctx);
            return;
        }
        self.copying_video = true;
        self.notify("Preparing your video for the clipboard…", false);
        let input = view.clip.path.clone();
        let output = library::app_data_dir().join("ShareCopies");
        let (start, end) = if view.editing {
            (view.start, view.end)
        } else {
            (0.0, view.player.duration())
        };
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = crate::editor::trim_with_mix(&input, &output, start, end, &gains)
                .and_then(|path| crate::prepared_clip::PreparedClip::prepare_clipboard(&path));
            let _ = tx.send(BackgroundEvent::Copied(result));
            ctx.request_repaint();
        });
    }

    fn share_menu(&mut self, ui: &mut egui::Ui, view: &mut Viewer) -> bool {
        let button = theme::action(ui, Icon::Share, "Share", !view.editing);
        let mut leave_viewer = false;
        egui::Popup::from_toggle_button_response(&button)
            .align(egui::RectAlign::BOTTOM_END)
            .gap(8.0)
            .layout(Layout::top_down(Align::Min))
            .frame(
                egui::Frame::popup(ui.style())
                    .fill(PANEL)
                    .inner_margin(16)
                    .corner_radius(10),
            )
            .show(|ui| {
                ui.set_width(300.0);
                ui.spacing_mut().item_spacing = vec2(9.0, 10.0);
                ui.label(RichText::new("Share clip").font(theme::bold(17.0)));
                let info = if view.editing {
                    "Share on Medal saves the selection as a copy. Review it before uploading."
                } else if !view.player.current_mix_is_saved()
                    && (0..view.player.audio_tracks().len())
                        .any(|i| view.player.track_volume(i) != 1.0)
                {
                    "Copy video uses the current mix. Save the mix before publishing it to Medal."
                } else {
                    "Copy the video to paste into a chat, or publish it on Medal."
                };
                ui.label(RichText::new(info).size(13.0).color(MUTED));
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled_ui(
                            !self.exporting
                                && !self.copying_video
                                && view.player.error().is_none()
                                && view.player.duration() > 0.0,
                            |ui| theme::action(ui, Icon::Copy, "Copy video", false),
                        )
                        .inner
                        .on_hover_text("Copy the selected video with the current audio mix")
                        .clicked()
                    {
                        self.copy_preview_video(ui.ctx(), view);
                        ui.close();
                    }
                    if theme::action(ui, Icon::External, "Open Medal", false).clicked() {
                        match crate::platform::open_medal() {
                            Ok(()) if view.player.is_playing() => view.player.toggle(),
                            Ok(()) => (),
                            Err(error) => self.notify(error, true),
                        }
                        ui.close();
                    }
                });
                ui.vertical_centered_justified(|ui| {
                    let ready = !view.editing || (!self.exporting && view.can_save());
                    if ui
                        .add_enabled_ui(ready, |ui| theme::primary(ui, "Share on Medal"))
                        .inner
                        .clicked()
                    {
                        if view.editing {
                            self.export(ui.ctx(), view, ExportIntent::Share);
                        } else {
                            self.open_share(view.clip.path.clone());
                            leave_viewer = true;
                        }
                        ui.close();
                    }
                });
            });
        leave_viewer
    }

    pub(super) fn viewer_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(mut view) = self.viewer.take() else {
            return;
        };
        view.player.update(ctx);
        if view.end == 0.0 {
            view.end = view.player.duration();
        }
        if view.previewing && view.player.position() >= view.end {
            if view.player.is_playing() {
                view.player.toggle();
            }
            view.previewing = false;
        }
        let mut close = false;
        let mut step = 0;
        if !ctx.wants_keyboard_input() && !egui::Popup::is_any_open(ctx) {
            let pressed = |key| ctx.input(|i| i.key_pressed(key) && i.modifiers.is_none());
            if pressed(Key::Escape) {
                if self.fullscreen {
                    self.toggle_fullscreen(ctx);
                } else {
                    close = true;
                }
            }
            if pressed(Key::Space) {
                view.player.toggle();
            }
            if pressed(Key::ArrowLeft) {
                view.seek(view.player.position() - 5.0);
            }
            if pressed(Key::ArrowRight) {
                view.seek(view.player.position() + 5.0);
            }
            if pressed(Key::M) {
                self.mute(&mut view.player);
            }
            if pressed(Key::F) || pressed(Key::F11) {
                self.toggle_fullscreen(ctx);
            }
            if view.editing && pressed(Key::I) {
                view.set_start();
            }
            if view.editing && pressed(Key::O) {
                view.set_end();
            }
            if view.editing
                && view.can_save()
                && !self.exporting
                && ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, Key::S))
            {
                self.export(ctx, &view, ExportIntent::Save);
            }
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        if !self.fullscreen {
            egui::Frame::new()
                .fill(SIDEBAR)
                .inner_margin(egui::Margin::symmetric(22, 9))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if theme::icon_button(ui, Icon::Back, "Back (Esc)", 34.0, TEXT).clicked() {
                            close = true;
                        }
                        let (r, response) = ui.allocate_exact_size(
                            vec2((ui.available_width() - 380.0).max(90.0), 44.0),
                            Sense::hover(),
                        );
                        theme::clipped_text(
                            ui.painter(),
                            Rect::from_min_size(r.min, vec2(r.width(), 23.0)),
                            &browser::clip_name(&view.clip),
                            theme::bold(18.0),
                            TEXT,
                        );
                        let metadata = format!(
                            "{}  ·  {}",
                            view.clip.game,
                            format_bytes(view.clip.size_bytes)
                        );
                        theme::clipped_text(
                            ui.painter(),
                            Rect::from_min_max(r.min + vec2(0.0, 24.0), r.max),
                            if view.editing {
                                "Drag either end of the timeline to choose what to keep."
                            } else {
                                &metadata
                            },
                            FontId::proportional(13.0),
                            MUTED,
                        );
                        response.on_hover_text(format!(
                            "{}\n{}",
                            metadata,
                            view.clip.path.to_string_lossy()
                        ));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if view.editing {
                                if self.exporting {
                                    ui.label(
                                        RichText::new("Saving…")
                                            .font(theme::bold(14.0))
                                            .color(theme::accent()),
                                    );
                                    ui.spinner();
                                } else if ui
                                    .add_enabled_ui(view.can_save(), |ui| {
                                        theme::action(ui, Icon::Copy, "Save a copy", true)
                                    })
                                    .inner
                                    .on_hover_text(
                                        "Save the selection and audio mix as a new MP4 (Ctrl+S)",
                                    )
                                    .clicked()
                                {
                                    self.export(ctx, &view, ExportIntent::Save);
                                }
                            }
                            if self.share_menu(ui, &mut view) {
                                close = true;
                            }
                            if theme::action(
                                ui,
                                Icon::Trim,
                                if view.editing { "Exit editor" } else { "Trim" },
                                false,
                            )
                            .clicked()
                            {
                                view.editing = !view.editing;
                                view.previewing = false;
                                if view.editing && view.player.is_playing() {
                                    view.player.toggle();
                                }
                            }
                            if view.editing {
                                return;
                            }
                            ui.separator();
                            if theme::icon_button(
                                ui,
                                Icon::External,
                                "Open in the default video player",
                                32.0,
                                MUTED,
                            )
                            .clicked()
                            {
                                match crate::platform::open_file(&view.clip.path) {
                                    Ok(()) if view.player.is_playing() => view.player.toggle(),
                                    Err(error) => self.notify(error, true),
                                    _ => (),
                                }
                            }
                            if theme::icon_button(ui, Icon::Folder, "Show in folder", 32.0, MUTED)
                                .clicked()
                            {
                                self.reveal(&view.clip);
                            }
                            if theme::icon_button(ui, Icon::Copy, "Copy file path", 32.0, MUTED)
                                .clicked()
                            {
                                self.copy_path(ctx, &view.clip);
                            }
                            if let Some(item) = self.clips.iter().find(|c| c.path == view.clip.path)
                            {
                                let favorite = item.favorite;
                                if theme::icon_button(
                                    ui,
                                    if favorite { Icon::Starred } else { Icon::Star },
                                    if favorite {
                                        "Remove from favorites"
                                    } else {
                                        "Add to favorites"
                                    },
                                    32.0,
                                    if favorite { theme::accent() } else { MUTED },
                                )
                                .clicked()
                                {
                                    self.toggle_favorite(&view.clip.path);
                                }
                            }
                        });
                    });
                });
        }
        let editing = view.editing && !self.fullscreen;
        if editing && !view.player.is_loading() && view.player.error().is_none() {
            view.filmstrip
                .update(&view.clip.path, view.player.duration(), ctx);
        }
        let preview = self
            .textures
            .get(&view.clip.path)
            .and_then(|(texture, _)| texture.as_ref());
        let (expand, controls) =
            video_stage(ui, &mut view.player, preview, self.fullscreen, editing);
        if expand {
            self.toggle_fullscreen(ctx);
        }
        let current = self
            .visible
            .iter()
            .position(|&i| self.clips.get(i).is_some_and(|c| c.path == view.clip.path));
        if let Some(mut bar) = controls {
            let trim = editing.then_some(Trim {
                start: &mut view.start,
                end: &mut view.end,
                drag: &mut view.drag,
                filmstrip: &view.filmstrip,
            });
            if timeline(&mut bar, &mut view.player, &mut view.scrub, trim) {
                view.previewing = false;
            }
            let adjacent = current
                .filter(|_| !editing)
                .map(|index| (index > 0, index + 1 < self.visible.len()));
            let (direction, save) = self.playback_controls(
                &mut bar,
                &mut view.player,
                view.scrub,
                adjacent,
                Some((&mut view.mixer, view.editing)),
            );
            step = direction;
            match save {
                Some(mixer::SaveMode::Original) => match view.player.save_mix_on_original() {
                    Ok(()) => {
                        self.share.refresh_mix_link(&view.clip.path);
                        self.notify("Audio mix saved on this clip in Kidal.", false)
                    }
                    Err(error) => self.notify(error, true),
                },
                Some(mixer::SaveMode::Copy) => self.export(ctx, &view, ExportIntent::Save),
                None => {}
            }
            if editing {
                bar.add_space(8.0);
                view.trim_controls(&mut bar);
            }
        }
        self.volume = view.player.volume();
        if close {
            ctx.request_repaint();
        } else if step != 0
            && let Some(next) = current
                .and_then(|i| i.checked_add_signed(step))
                .and_then(|i| self.visible.get(i))
                .and_then(|&i| self.clips.get(i))
                .cloned()
        {
            self.open_clip(ctx, next, false);
        } else {
            self.viewer = Some(view);
        }
    }
}
