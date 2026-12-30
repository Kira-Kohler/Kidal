use super::*;
use crate::platform::{self, LocalClipVersion};

struct PendingDelete {
    clip: Clip,
    version: LocalClipVersion,
}

struct DeleteWorker {
    clip: Clip,
    receiver: Receiver<Result<(), String>>,
}

#[derive(Default)]
pub(super) struct Deletion {
    pending: Option<PendingDelete>,
    worker: Option<DeleteWorker>,
}

impl Deletion {
    pub(super) fn dialog_open(&self) -> bool {
        self.pending.is_some() || self.is_busy()
    }

    pub(super) fn is_busy(&self) -> bool {
        self.worker.is_some()
    }

    fn file_summary(ui: &mut egui::Ui, clip: &Clip) {
        egui::Frame::new()
            .fill(PANEL)
            .inner_margin(12)
            .corner_radius(8)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let title = crate::emoji::display_text(&clip.title);
                ui.add(
                    egui::Label::new(RichText::new(title.as_ref()).font(theme::bold(16.0)))
                        .truncate(),
                )
                .on_hover_text(title.as_ref());
                egui::ScrollArea::vertical()
                    .max_height(90.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(clip.path.to_string_lossy())
                                    .size(13.0)
                                    .color(MUTED),
                            )
                            .wrap()
                            .selectable(true),
                        );
                    });
            });
    }
}

impl MedalApp {
    pub(super) fn request_local_delete(&mut self, clip: Clip) {
        if self.deletion.is_busy()
            || self.exporting
            || self.share.is_uploading()
            || self.copying_video
        {
            self.notify(
                "Wait for the current export, upload or recycle operation to finish.",
                true,
            );
            return;
        }
        match platform::local_clip_version(&clip.path) {
            Ok(version) => self.deletion.pending = Some(PendingDelete { clip, version }),
            Err(error) => self.notify(error, true),
        }
    }

    pub(super) fn local_delete_dialog(&mut self, ctx: &egui::Context) {
        if let Some(worker) = &self.deletion.worker {
            egui::Modal::new(egui::Id::new("local_clip_delete_busy"))
                .frame(theme::surface())
                .show(ctx, |ui| {
                    ui.set_width(480.0_f32.min((ctx.content_rect().width() - 70.0).max(250.0)));
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new("Moving clip to Recycle Bin…").font(theme::bold(20.0)),
                        );
                    });
                    Deletion::file_summary(ui, &worker.clip);
                    ui.label(
                        RichText::new("Keep Kidal open while Windows moves the file.")
                            .size(13.0)
                            .color(MUTED),
                    );
                });
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        let Some(pending) = &self.deletion.pending else {
            return;
        };
        let ready = !self.exporting && !self.share.is_uploading() && !self.copying_video;
        let mut confirm = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("local_clip_delete_confirm"))
            .frame(theme::surface())
            .show(ctx, |ui| {
                ui.set_width(458.0_f32.min((ctx.content_rect().width() - 70.0).max(250.0)));
                ui.label(RichText::new("Move this clip to the Recycle Bin?").font(theme::bold(21.0)));
                ui.label("Only the local video will move. Your Medal posts and stories will stay online.");
                ui.add_space(3.0);
                Deletion::file_summary(ui, &pending.clip);
                ui.label(RichText::new("You can restore the video from the Windows Recycle Bin. If Windows can’t recycle it, Kidal will leave it in place.").size(13.0).color(MUTED));
                if !ready {
                    ui.label(RichText::new("Wait for the current upload or export to finish.").color(MUTED));
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        confirm = ui.add_enabled(ready,
                            egui::Button::new(RichText::new("Move to Recycle Bin").font(theme::bold(14.0)).color(if ready { theme::contrast(RED) } else { MUTED }))
                                .fill(if ready { RED } else { LINE }).corner_radius(7))
                            .clicked();
                        cancel = theme::secondary(ui, "Cancel").clicked();
                    });
                });
            });
        if cancel || modal.should_close() {
            self.deletion.pending = None;
        } else if confirm {
            self.start_local_delete(ctx);
        }
    }

    fn start_local_delete(&mut self, ctx: &egui::Context) {
        if self.exporting
            || self.share.is_uploading()
            || self.copying_video
            || self.deletion.is_busy()
        {
            return;
        }
        let Some(pending) = self.deletion.pending.take() else {
            return;
        };
        if platform::local_clip_version(&pending.clip.path)
            .ok()
            .as_ref()
            != Some(&pending.version)
        {
            self.notify(
                "The clip changed after you selected it. Choose it again before deleting.",
                true,
            );
            return;
        }
        if self
            .viewer
            .as_ref()
            .is_some_and(|viewer| viewer.path() == pending.clip.path)
        {
            self.viewer = None;
        }
        if self.fullscreen {
            self.fullscreen = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        let (sender, receiver) = mpsc::channel();
        let worker_clip = pending.clip.clone();
        self.deletion.worker = Some(DeleteWorker {
            clip: pending.clip,
            receiver,
        });
        let worker_ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = platform::local_clip_version(&worker_clip.path).and_then(|current| {
                if current != pending.version {
                    return Err(
                        "The clip changed before Windows could recycle it. Choose it again.".into(),
                    );
                }
                platform::recycle_clip(&worker_clip.path, &pending.version)
            });
            let _ = sender.send(result);
            worker_ctx.request_repaint();
        });
    }

    pub(super) fn poll_local_deletions(&mut self, ctx: &egui::Context) {
        let Some(worker) = &self.deletion.worker else {
            return;
        };
        let result = match worker.receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Disconnected) => Err("The recycle operation stopped before Windows confirmed its result. Check the original folder before trying again.".into()),
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
        };
        let Some(worker) = self.deletion.worker.take() else {
            return;
        };
        match result {
            Ok(()) => {
                let path = &worker.clip.path;
                self.clips.retain(|clip| clip.path != *path);
                self.textures.remove(path);
                self.preview_pending.remove(path);
                let key = library::comparable_path(path);
                self.config
                    .favorites
                    .retain(|favorite| library::comparable_path(favorite) != key);
                self.config.hidden_medal_favorites.retain(|_, paths| {
                    paths.remove(&key);
                    !paths.is_empty()
                });
                self.filter_dirty = true;
                self.persist();
                self.refresh(ctx);
                self.notify(
                    "Local video moved to Recycle Bin. Your Medal posts remain on your account.",
                    false,
                );
            }
            Err(error) => {
                self.notify(error, true);
                self.refresh(ctx);
            }
        }
    }
}
