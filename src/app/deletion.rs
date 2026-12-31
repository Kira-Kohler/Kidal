use super::*;
use crate::platform::{self, LocalClipVersion};
use std::sync::atomic::AtomicUsize;

struct PendingDelete {
    clip: Clip,
    version: LocalClipVersion,
}

#[derive(Default)]
struct Plan {
    files: Vec<PendingDelete>,
    skipped: Vec<(PathBuf, String)>,
}

#[derive(Default)]
struct Report {
    moved: HashSet<PathBuf>,
    skipped: Vec<(PathBuf, String)>,
}

#[derive(Default)]
enum Stage {
    #[default]
    Idle,
    Checking(Receiver<Plan>),
    Confirm(Plan),
    Moving {
        total: usize,
        completed: Arc<AtomicUsize>,
        receiver: Receiver<Report>,
    },
    Report(Report),
}

#[derive(Default)]
pub(super) struct Deletion {
    stage: Stage,
}

impl Deletion {
    pub(super) fn dialog_open(&self) -> bool {
        !matches!(self.stage, Stage::Idle)
    }

    pub(super) fn is_busy(&self) -> bool {
        matches!(self.stage, Stage::Checking(_) | Stage::Moving { .. })
    }

    fn summary(ui: &mut egui::Ui, files: &[PendingDelete], skipped: &[(PathBuf, String)]) {
        egui::Frame::new()
            .fill(PANEL)
            .inner_margin(12)
            .corner_radius(8)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical()
                    .max_height((ui.ctx().content_rect().height() * 0.32).min(270.0))
                    .auto_shrink([false, true])
                    .show_rows(ui, 46.0, files.len() + skipped.len(), |ui, rows| {
                        for row in rows {
                            let (name, detail, path, color) = if let Some(item) = files.get(row) {
                                let clip = &item.clip;
                                (
                                    browser::clip_name(clip),
                                    clip.path.to_string_lossy().into_owned(),
                                    &clip.path,
                                    MUTED,
                                )
                            } else {
                                let (path, error) = &skipped[row - files.len()];
                                let name = path.file_name().unwrap_or_default().to_string_lossy();
                                (format!("Skipped · {name}"), error.clone(), path, RED)
                            };
                            let (rect, response) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 46.0),
                                Sense::hover(),
                            );
                            let title =
                                Rect::from_min_size(rect.min, Vec2::new(rect.width(), 23.0));
                            theme::clipped_text(
                                ui.painter(),
                                title,
                                &name,
                                theme::bold(15.0),
                                TEXT,
                            );
                            theme::clipped_text(
                                ui.painter(),
                                title.translate(egui::vec2(0.0, 22.0)),
                                &detail,
                                FontId::proportional(13.0),
                                color,
                            );
                            response.on_hover_text(if row < files.len() {
                                detail
                            } else {
                                format!("{}\n{detail}", path.display())
                            });
                        }
                    });
            });
    }
}

impl MedalApp {
    pub(super) fn request_local_deletes(&mut self, clips: Vec<Clip>) {
        if clips.is_empty() || self.deletion.dialog_open() {
            return;
        }
        if self.video_operation_busy() {
            self.notify("Wait for the current video operation to finish.", true);
            return;
        }
        let (sender, receiver) = mpsc::channel();
        self.deletion.stage = Stage::Checking(receiver);
        std::thread::spawn(move || {
            let mut plan = Plan::default();
            let mut seen = HashSet::new();
            for clip in clips {
                if !seen.insert(library::comparable_path(&clip.path)) {
                    continue;
                }
                match platform::local_clip_version(&clip.path) {
                    Ok(version) if clip.version.as_ref() == Some(&version) => {
                        plan.files.push(PendingDelete { clip, version });
                    }
                    Ok(_) => plan.skipped.push((
                        clip.path,
                        "This video changed. Refresh your library and select it again.".into(),
                    )),
                    Err(error) => plan.skipped.push((clip.path, error)),
                }
            }
            let _ = sender.send(plan);
        });
    }

    pub(super) fn local_delete_dialog(&mut self, ctx: &egui::Context) {
        if !self.deletion.dialog_open() {
            return;
        }
        let ready = !self.video_operation_busy();
        let mut confirm = false;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("local_clip_delete"))
            .frame(theme::surface())
            .show(ctx, |ui| {
                ui.set_width(490.0_f32.min((ctx.content_rect().width() - 70.0).max(250.0)));
                match &self.deletion.stage {
                    Stage::Idle => {}
                    Stage::Checking(_) => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Checking local files…");
                        });
                    }
                    Stage::Moving { total, completed, .. } => {
                        let done = completed.load(Ordering::Relaxed);
                        ui.label(RichText::new("Moving to Recycle Bin…").font(theme::bold(20.0)));
                        ui.add(egui::ProgressBar::new(done as f32 / *total as f32)
                            .fill(theme::accent()).text(format!("{done} of {total}")));
                        ui.label(RichText::new("Keep Kidal open while Windows moves the files.").color(MUTED));
                    }
                    Stage::Report(report) => {
                        let summary = format!("{} moved · {} skipped", report.moved.len(), report.skipped.len());
                        ui.label(RichText::new(summary).font(theme::bold(21.0)));
                        ui.label("Kidal couldn’t recycle the following files.");
                        Deletion::summary(ui, &[], &report.skipped);
                        close = theme::secondary(ui, "Close").clicked();
                    }
                    Stage::Confirm(plan) => {
                        let count = plan.files.len();
                        let title = if count == 1 {
                            "Move this clip to the Recycle Bin?".to_owned()
                        } else {
                            format!("Move {count} clips to the Recycle Bin?")
                        };
                        ui.label(RichText::new(title).font(theme::bold(21.0)));
                        ui.label("Only local videos will move. Your Medal posts and stories will stay online.");
                        let bytes = plan.files.iter().map(|item| item.clip.size_bytes).sum::<u64>();
                        let mut summary = format!("{} on this PC", format_bytes(bytes));
                        if !plan.skipped.is_empty() {
                            summary.push_str(&format!(" · {} will be skipped", plan.skipped.len()));
                        }
                        ui.label(RichText::new(summary).color(MUTED));
                        Deletion::summary(ui, &plan.files, &plan.skipped);
                        ui.label(RichText::new("Restore videos from the Windows Recycle Bin. If Windows can’t recycle a file, Kidal will leave it in place.").size(13.0).color(MUTED));
                        if !ready {
                            ui.label(RichText::new("Wait for the current video operation to finish.").color(MUTED));
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                confirm = ui.add_enabled(ready,
                                    egui::Button::new(RichText::new("Move to Recycle Bin").font(theme::bold(14.0)).color(if ready { theme::contrast(RED) } else { MUTED }))
                                        .fill(if ready { RED } else { LINE }).corner_radius(7))
                                    .clicked();
                                close = theme::secondary(ui, "Cancel").clicked();
                            });
                        });
                    }
                }
            });
        if self.deletion.is_busy() {
            ctx.request_repaint_after(Duration::from_millis(75));
        } else if close || modal.should_close() {
            self.deletion.stage = Stage::Idle;
        } else if confirm && ready {
            self.start_local_delete(ctx);
        }
    }

    fn start_local_delete(&mut self, ctx: &egui::Context) {
        let Stage::Confirm(plan) = std::mem::take(&mut self.deletion.stage) else {
            return;
        };
        if self.viewer.as_ref().is_some_and(|viewer| {
            plan.files
                .iter()
                .any(|item| viewer.path() == item.clip.path)
        }) {
            self.viewer = None;
        }
        if self.fullscreen {
            self.fullscreen = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        let (sender, receiver) = mpsc::channel();
        let completed = Arc::new(AtomicUsize::new(0));
        self.deletion.stage = Stage::Moving {
            total: plan.files.len(),
            completed: completed.clone(),
            receiver,
        };
        let worker_ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut report = Report {
                skipped: plan.skipped,
                ..Report::default()
            };
            for item in plan.files {
                let path = item.clip.path;
                match platform::recycle_clip(&path, &item.version) {
                    Ok(()) => {
                        report.moved.insert(path);
                    }
                    Err(error) => report.skipped.push((path, error)),
                }
                completed.fetch_add(1, Ordering::Relaxed);
            }
            let _ = sender.send(report);
            worker_ctx.request_repaint();
        });
    }

    pub(super) fn poll_local_deletions(&mut self, ctx: &egui::Context) {
        let report = match &self.deletion.stage {
            Stage::Checking(receiver) => match receiver.try_recv() {
                Ok(plan) if plan.files.is_empty() => {
                    self.deletion.stage = Stage::Report(Report {
                        skipped: plan.skipped,
                        ..Report::default()
                    });
                    return;
                }
                Ok(plan) => {
                    self.deletion.stage = Stage::Confirm(plan);
                    return;
                }
                Err(error) => Err(error),
            },
            Stage::Moving { receiver, .. } => receiver.try_recv(),
            _ => return,
        };
        let report = match report {
            Ok(report) => report,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.deletion.stage = Stage::Idle;
                self.notify(
                    "The recycle operation stopped. Check the original folder before trying again.",
                    true,
                );
                self.refresh(ctx);
                return;
            }
            Err(mpsc::TryRecvError::Empty) => return,
        };
        let count = report.moved.len();
        if count > 0 {
            self.clips.retain(|clip| !report.moved.contains(&clip.path));
            let moved = report
                .moved
                .iter()
                .map(|path| library::comparable_path(path))
                .collect::<HashSet<_>>();
            for path in &report.moved {
                self.textures.remove(path);
                self.preview_pending.remove(path);
            }
            self.config.remove_favorites(&moved);
            self.config.hidden_medal_favorites.retain(|_, paths| {
                paths.retain(|path| !moved.contains(path));
                !paths.is_empty()
            });
            self.filter_dirty = true;
            self.persist();
        }
        self.selection = None;
        self.refresh(ctx);
        if report.skipped.is_empty() {
            self.deletion.stage = Stage::Idle;
            let message = if count == 1 {
                "Local video moved to Recycle Bin.".to_owned()
            } else {
                format!("{count} local videos moved to Recycle Bin.")
            };
            self.notify(message, false);
        } else {
            self.deletion.stage = Stage::Report(report);
        }
    }
}
