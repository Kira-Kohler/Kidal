use crate::game_catalog::{self, Game, normalize};
use crate::theme::{self, BG, HOVER, LINE, MUTED, SIDEBAR, TEXT};
use eframe::egui::{self, Key, RichText, Stroke, vec2};
use std::sync::mpsc::{self, Receiver, TryRecvError};

enum Update {
    Local(Vec<Game>),
    Progress(usize),
    Complete(Result<Vec<Game>, String>),
}

#[derive(Default)]
pub(super) struct GamePicker {
    games: Vec<Game>,
    loading: Option<Receiver<Update>>,
    progress: usize,
    failed: bool,
    last_id: String,
    last_suggestion: String,
    selected: Option<usize>,
    query: String,
    filter: String,
    results: Vec<usize>,
    cursor: Option<usize>,
    generation: u64,
}

impl GamePicker {
    pub(super) fn reset(&mut self) {
        self.last_id.clear();
        self.last_suggestion.clear();
        self.selected = None;
        self.clear_search();
        self.generation = self.generation.wrapping_add(1);
    }

    fn clear_search(&mut self) {
        self.query.clear();
        self.filter.clear();
        self.results.clear();
        self.cursor = None;
    }

    fn start(&mut self, ctx: &egui::Context) {
        let (sender, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        let worker = std::thread::Builder::new()
            .name("kidal-games".into())
            .spawn(move || {
                let send = |update| {
                    let _ = sender.send(update);
                    ctx.request_repaint();
                };
                if let Ok(games) = game_catalog::installed_games()
                    && !games.is_empty()
                {
                    send(Update::Local(games));
                }
                send(Update::Complete(game_catalog::load_with_progress(|n| {
                    send(Update::Progress(n))
                })));
            });
        self.progress = 0;
        self.failed = worker.is_err();
        self.loading = worker.ok().map(|_| receiver);
    }

    fn poll(&mut self) {
        while let Some(receiver) = &self.loading {
            match receiver.try_recv() {
                Ok(Update::Progress(n)) => self.progress = n,
                Ok(Update::Local(games)) => self.set_games(games),
                Ok(Update::Complete(Ok(games))) => {
                    self.set_games(games);
                    self.loading = None;
                }
                Ok(Update::Complete(Err(_))) | Err(TryRecvError::Disconnected) => {
                    self.failed = true;
                    self.loading = None;
                }
                Err(TryRecvError::Empty) => break,
            }
        }
    }

    fn set_games(&mut self, games: Vec<Game>) {
        self.games = games;
        self.last_id.clear();
        self.last_suggestion.clear();
        self.selected = None;
        self.filter.clear();
        self.results.clear();
        self.cursor = None;
        self.filter_games();
    }

    fn resolve(&mut self, id: &mut String, suggested: &str, fixed: bool) {
        if *id == self.last_id && (fixed || !id.is_empty() || self.last_suggestion == suggested) {
            return;
        }
        self.selected = if !id.is_empty() {
            self.games.iter().position(|g| g.category_id == *id)
        } else if !fixed {
            let query = normalize(suggested);
            self.last_suggestion = suggested.into();
            if matches!(
                query.as_str(),
                "" | "other" | "desktop" | "unknown" | "other game"
            ) {
                None
            } else {
                self.games.iter().position(|g| g.exact(&query))
            }
        } else {
            None
        };
        if let Some(index) = self.selected {
            id.clone_from(&self.games[index].category_id);
        }
        self.last_id.clone_from(id);
    }

    fn filter_games(&mut self) {
        let query = normalize(&self.query);
        if self.filter == query {
            return;
        }
        if query.is_empty() {
            self.results.clear();
        } else if !self.filter.is_empty() && query.starts_with(&self.filter) {
            self.results
                .retain(|&index| self.games[index].matches(&query));
        } else {
            self.results = self
                .games
                .iter()
                .enumerate()
                .filter_map(|(i, game)| game.matches(&query).then_some(i))
                .collect();
        }
        self.cursor = self
            .results
            .iter()
            .position(|&i| self.games[i].exact(&query))
            .or_else(|| (!self.results.is_empty()).then_some(0));
        self.filter = query;
    }

    fn index(&self, row: usize) -> usize {
        if self.filter.is_empty() {
            row
        } else {
            self.results[row]
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        category_id: &mut String,
        suggested_game: &str,
        fixed: bool,
    ) {
        if self.games.is_empty() && self.loading.is_none() && !self.failed {
            self.start(ui.ctx());
        }
        self.poll();
        self.resolve(category_id, suggested_game, fixed);
        let name = self.selected.map(|i| self.games[i].name.as_str());
        if fixed {
            ui.add(egui::Label::new(name.unwrap_or("Game linked on Medal")).truncate());
            return;
        }

        let label = RichText::new(name.unwrap_or("Choose a game")).color(if name.is_some() {
            TEXT
        } else {
            MUTED
        });
        let button = ui.add_sized(
            [ui.available_width(), 36.0],
            egui::Button::new(label)
                .right_text(egui::Atom::custom(
                    egui::Id::new("chevron"),
                    vec2(12.0, 10.0),
                ))
                .fill(BG)
                .stroke(Stroke::new(1.0_f32, LINE))
                .corner_radius(8)
                .truncate(),
        );
        let center = button.rect.right_center() - vec2(17.0, 0.0);
        let color = if button.hovered() {
            theme::accent()
        } else {
            MUTED
        };
        for x in [-4.5, 4.5] {
            ui.painter().line_segment(
                [center + vec2(x, -2.0), center + vec2(0.0, 2.5)],
                Stroke::new(1.6_f32, color),
            );
        }
        if button.clicked() {
            self.clear_search();
        }
        let screen = ui.ctx().content_rect();
        let below = screen.bottom() - button.rect.bottom();
        let above = button.rect.top() - screen.top();
        let height = (above.max(below) - 96.0).clamp(56.0, 290.0);
        let popup = egui::Popup::from_toggle_button_response(&button)
            .id(button.id.with(("games", self.generation)))
            .width(button.rect.width())
            .align(if below >= above || below >= 390.0 {
                egui::RectAlign::BOTTOM_START
            } else {
                egui::RectAlign::TOP_START
            })
            .gap(4.0)
            .layout(egui::Layout::top_down(egui::Align::Min))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .frame(
                egui::Frame::popup(ui.style())
                    .fill(SIDEBAR)
                    .inner_margin(8)
                    .corner_radius(10),
            )
            .show(|ui| {
                ui.set_width((button.rect.width() - 18.0).max(64.0));
                self.choices(ui, height, button.clicked())
            });
        if let Some(index) = popup.and_then(|p| p.inner) {
            self.selected = Some(index);
            category_id.clone_from(&self.games[index].category_id);
            self.last_id.clone_from(category_id);
        }
        if self.failed {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Couldnâ€™t load the full game list.").color(MUTED));
                if ui.link("Retry").clicked() {
                    self.start(ui.ctx());
                }
            });
        } else if self.loading.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                let text = if self.progress == 0 {
                    "Loading gamesâ€¦".to_owned()
                } else {
                    format!("Loading gamesâ€¦ {}", self.progress)
                };
                ui.label(RichText::new(text).color(MUTED).size(13.0));
            });
        }
    }

    fn choices(&mut self, ui: &mut egui::Ui, height: f32, opening: bool) -> Option<usize> {
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.query)
                .hint_text("Search games")
                .desired_width(f32::INFINITY)
                .char_limit(128)
                .margin(vec2(9.0, 7.0)),
        );
        if opening {
            search.request_focus();
        }
        if search.changed() {
            self.filter_games();
        }
        let count = if self.filter.is_empty() {
            self.games.len()
        } else {
            self.results.len()
        };
        if count == 0 {
            let text = if self.loading.is_some() {
                "Loading more gamesâ€¦"
            } else {
                "No games found"
            };
            ui.label(RichText::new(text).color(MUTED));
            return None;
        }
        let mut scroll = egui::ScrollArea::vertical()
            .max_height(height)
            .auto_shrink([false, true]);
        ui.spacing_mut().item_spacing.y = 2.0;
        let row_height = ui.spacing().interact_size.y.max(30.0);
        let advance = ui.input(|i| i.key_pressed(Key::ArrowDown));
        let back = ui.input(|i| i.key_pressed(Key::ArrowUp));
        if advance {
            self.cursor = Some(self.cursor.map_or(0, |row| (row + 1).min(count - 1)));
        } else if back {
            self.cursor = Some(self.cursor.map_or(count - 1, |row| row.saturating_sub(1)));
        }
        if search.changed() || opening || advance || back {
            scroll = scroll.vertical_scroll_offset(
                (self.cursor.unwrap_or(0) as f32 * (row_height + 2.0) - height / 2.0).max(0.0),
            );
        }
        let mut chosen = None;
        if !opening && ui.input(|i| i.key_pressed(Key::Enter)) {
            chosen = self.cursor.map(|row| self.index(row));
        }
        scroll.show_rows(ui, row_height, count, |ui, rows| {
            for row in rows {
                let index = self.index(row);
                let game = &self.games[index];
                let selected = Some(index) == self.selected;
                let label =
                    RichText::new(&game.name).color(if selected { theme::accent() } else { TEXT });
                let highlighted = self.cursor == Some(row);
                let mut button = egui::Button::new(label)
                    .right_text(egui::Atom::grow())
                    .truncate()
                    .frame_when_inactive(highlighted);
                if highlighted {
                    button = button.fill(HOVER);
                }
                if ui
                    .add_sized([ui.available_width(), row_height], button)
                    .on_hover_text(&game.name)
                    .clicked()
                {
                    chosen = Some(index);
                }
            }
        });
        if chosen.is_some() {
            ui.close();
        }
        chosen
    }
}
