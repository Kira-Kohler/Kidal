use super::*;
use egui::{Key, Modifiers, vec2};

#[derive(Default)]
pub(super) struct Selection {
    paths: HashSet<PathBuf>,
    anchor: Option<PathBuf>,
}

impl Selection {
    fn all(clips: &[Clip], visible: &[usize]) -> Self {
        Self {
            paths: visible.iter().map(|&i| clips[i].path.clone()).collect(),
            anchor: None,
        }
    }

    fn indices(&self, clips: &[Clip], visible: &[usize]) -> Vec<usize> {
        visible
            .iter()
            .copied()
            .filter(|&i| self.contains(&clips[i]))
            .collect()
    }

    fn toggle(&mut self, clips: &[Clip], visible: &[usize], clip: &Clip, range: bool) {
        let position = |path: &PathBuf| visible.iter().position(|&i| clips[i].path == *path);
        if range
            && let Some(start) = self.anchor.as_ref().and_then(position)
            && let Some(end) = position(&clip.path)
        {
            for &i in &visible[start.min(end)..=start.max(end)] {
                self.paths.insert(clips[i].path.clone());
            }
        } else {
            if !self.paths.remove(&clip.path) {
                self.paths.insert(clip.path.clone());
            }
            self.anchor = (!self.paths.is_empty()).then(|| clip.path.clone());
        }
    }

    pub(super) fn retain_unchanged(&mut self, unchanged: &HashSet<&PathBuf>) {
        self.paths.retain(|path| unchanged.contains(path));
        if self.anchor.as_ref().is_some_and(|p| !unchanged.contains(p)) {
            self.anchor = None;
        }
    }

    pub(super) fn contains(&self, clip: &Clip) -> bool {
        self.paths.contains(&clip.path)
    }

    pub(super) fn paint(&self, ui: &egui::Ui, card: Rect, clip: &Clip, hot: bool) {
        let selected = self.contains(clip);
        let accent = theme::accent();
        let p = ui.painter();
        if selected {
            p.rect_filled(card, 14, accent.gamma_multiply(0.13));
            p.rect_stroke(
                card,
                14,
                Stroke::new(2.5_f32, accent),
                egui::StrokeKind::Inside,
            );
        } else {
            browser::card_outline(p, card, hot);
        }
        let check = Rect::from_min_size(card.min + vec2(11.0, 11.0), Vec2::splat(25.0));
        p.rect_filled(check, 7, if selected { accent } else { BG });
        if selected {
            theme::icon(p, Icon::Check, check.shrink(5.0), theme::contrast(accent));
        } else {
            p.rect_stroke(
                check,
                7,
                Stroke::new(1.5_f32, if hot { TEXT } else { MUTED }),
                egui::StrokeKind::Inside,
            );
        }
    }
}

impl MedalApp {
    pub(super) fn select_clip(&mut self, clip: &Clip, range: bool) {
        self.selection
            .get_or_insert_with(Selection::default)
            .toggle(&self.clips, &self.visible, clip, range);
    }

    pub(super) fn selection_toolbar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) -> bool {
        if self.page != Page::Library || self.online.cloud_library || self.visible.is_empty() {
            self.selection = None;
            return false;
        }
        let shortcuts = !self.deletion.dialog_open()
            && !egui::Popup::is_any_open(ctx)
            && (self.selection.is_some() || !ctx.wants_keyboard_input());
        let pressed = |modifiers: Modifiers, key: Key| {
            shortcuts
                && ctx.input_mut(|i| {
                    i.modifiers.matches_exact(modifiers) && i.consume_key(modifiers, key)
                })
        };
        if pressed(Modifiers::COMMAND, Key::A) {
            self.selection = Some(Selection::all(&self.clips, &self.visible));
        }
        let Some(selection) = &self.selection else {
            return false;
        };
        if pressed(Modifiers::NONE, Key::Escape) {
            self.selection = None;
            return false;
        }
        let selected = selection.indices(&self.clips, &self.visible);
        let count = selected.len();
        let all = count == self.visible.len();
        let starred = count > 0 && selected.iter().all(|&i| self.clips[i].favorite);
        let mut recycle = count > 0 && pressed(Modifiers::NONE, Key::Delete);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 9.0;
            ui.label(
                RichText::new(format!("{count} selected"))
                    .font(theme::bold(16.0))
                    .color(theme::accent()),
            );
            if theme::secondary(ui, if all { "Clear all" } else { "Select all" })
                .on_hover_text(if all {
                    "Clear the selection"
                } else {
                    "Select all clips matching the current filters (Ctrl+A)"
                })
                .clicked()
            {
                if all {
                    self.selection = Some(Selection::default());
                } else {
                    self.selection = Some(Selection::all(&self.clips, &self.visible));
                }
            }
            if count == 0 {
                ui.label(
                    RichText::new("Click clips to select them. Shift-click selects a range.")
                        .color(MUTED),
                );
            } else {
                if theme::action(
                    ui,
                    if starred { Icon::Starred } else { Icon::Star },
                    if starred { "Unfavorite" } else { "Favorite" },
                    false,
                )
                .on_hover_text("Update favorites in Kidal only")
                .clicked()
                {
                    let paths = selected
                        .iter()
                        .filter(|&&i| self.clips[i].favorite == starred)
                        .map(|&i| self.clips[i].path.clone())
                        .collect();
                    self.set_local_favorites(paths, !starred);
                    self.selection = None;
                    self.notify(
                        if starred {
                            "Removed from favorites."
                        } else {
                            "Added to favorites."
                        },
                        false,
                    );
                }
                if theme::action(ui, Icon::Copy, "Copy paths", false).clicked() {
                    let paths = selected
                        .iter()
                        .map(|&i| self.clips[i].path.to_string_lossy())
                        .collect::<Vec<_>>();
                    ctx.copy_text(paths.join("\r\n"));
                    self.notify("Video paths copied.", false);
                }
                recycle |= ui
                    .add(
                        egui::Button::new(
                            RichText::new("Delete…").font(theme::bold(14.0)).color(RED),
                        )
                        .min_size(vec2(90.0, 34.0))
                        .corner_radius(10)
                        .stroke(Stroke::new(1.0_f32, RED)),
                    )
                    .on_hover_text(
                        "Review the clips before moving them to the Recycle Bin (Delete)",
                    )
                    .clicked();
            }
            if theme::action(ui, Icon::Close, "Done", false)
                .on_hover_text("Exit selection (Esc)")
                .clicked()
            {
                self.selection = None;
            }
        });
        if recycle && self.selection.is_some() {
            self.request_local_deletes(
                selected
                    .into_iter()
                    .map(|i| self.clips[i].clone())
                    .collect(),
            );
        }
        true
    }
}
