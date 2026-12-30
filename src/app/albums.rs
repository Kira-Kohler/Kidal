use super::*;
use egui::vec2;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Serialize, Deserialize)]
struct Album {
    name: String,
    clips: Vec<PathBuf>,
}

enum Form {
    Rename,
    Remove,
}

#[derive(Default)]
pub(super) struct Albums {
    path: Option<PathBuf>,
    problem: Option<String>,
    entries: Vec<Album>,
    selected: usize,
    form: Option<Form>,
    name: String,
    focus: bool,
    adding: bool,
    query: String,
}

impl Albums {
    pub(super) fn load() -> Self {
        Self::read(library::app_data_dir().join("albums.json"))
    }

    fn read(path: PathBuf) -> Self {
        let contents = match std::fs::read(&path) {
            Ok(bytes) => {
                serde_json::from_slice::<Vec<Album>>(&bytes).map_err(|error| error.to_string())
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error.to_string()),
        };
        let mut albums = Self {
            path: Some(path),
            ..Default::default()
        };
        match contents {
            Ok(entries) => albums.entries = entries,
            Err(error) => albums.problem = Some(format!("Couldn’t load your albums. {error}")),
        }
        albums
    }

    fn commit(&mut self, entries: Vec<Album>) -> Result<(), String> {
        if let Some(problem) = &self.problem {
            return Err(problem.clone());
        }
        if let Some(path) = &self.path {
            let bytes = serde_json::to_vec_pretty(&entries)
                .map_err(|error| format!("Couldn’t save your albums. {error}"))?;
            library::atomic_write(path, &bytes)?;
        }
        self.entries = entries;
        Ok(())
    }

    fn select(&mut self, index: usize) {
        self.selected = index.min(self.entries.len().saturating_sub(1));
        self.form = None;
        self.adding = false;
        self.query.clear();
    }

    fn edit(&mut self, form: Form) {
        self.name = if matches!(form, Form::Rename) {
            self.entries[self.selected].name.clone()
        } else {
            String::new()
        };
        self.focus = true;
        self.form = Some(form);
    }

    fn submit(&mut self) -> Result<(), String> {
        let Some(form) = &self.form else {
            return Ok(());
        };
        let name = self.name.trim();
        if !matches!(form, Form::Remove) {
            if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
                return Err("Use an album name between 1 and 64 characters.".into());
            }
            if self.entries.iter().enumerate().any(|(i, album)| {
                i != self.selected && album.name.to_lowercase() == name.to_lowercase()
            }) {
                return Err("An album with that name already exists.".into());
            }
        }
        let mut entries = self.entries.clone();
        let selected = self.selected;
        match form {
            Form::Rename => entries[selected].name = name.into(),
            Form::Remove => {
                entries.remove(selected);
            }
        }
        self.commit(entries)?;
        self.select(selected);
        Ok(())
    }

    fn toggle(&mut self, album: usize, path: &Path) -> Result<bool, String> {
        let mut entries = self.entries.clone();
        let clips = &mut entries[album].clips;
        let added = if let Some(index) = clips.iter().position(|p| p == path) {
            clips.remove(index);
            false
        } else {
            clips.push(path.to_owned());
            true
        };
        self.commit(entries)?;
        Ok(added)
    }
}

#[derive(Clone, Copy)]
enum Row {
    Clip(usize, bool),
    Missing(usize),
}

const THUMBNAIL: Vec2 = vec2(121.0, 68.0);
const ROW_HEIGHT: f32 = THUMBNAIL.y + 16.0;

impl MedalApp {
    pub(super) fn album_menu(&mut self, ui: &mut egui::Ui, path: &Path) {
        ui.menu_button("Add to album", |ui| {
            ui.set_min_width(185.0);
            let Some(user) = &self.auth.user else {
                if ui.button("Sign in to Medal").clicked() {
                    self.navigate(Page::Account);
                    ui.close();
                }
                return;
            };
            if !self.share.album_links_ready(&user.id, &self.clips) {
                ui.spinner();
                return;
            }
            if let Some(id) = self.share.album_content_id(path) {
                self.medal_album_choices(ui, &id);
            } else {
                ui.set_max_width(245.0);
                ui.label("This clip needs a Medal link. Review visibility and upload it first, then choose Add to album.");
                if ui.button("Review upload…").clicked() {
                    self.open_share(path.to_owned());
                    ui.close();
                }
            }
        });
    }

    fn change_membership(&mut self, index: usize, path: &Path) {
        match self.albums.toggle(index, path) {
            Ok(added) => {
                let action = if added { "Added to" } else { "Removed from" };
                self.notify(
                    format!("{action} {}.", self.albums.entries[index].name),
                    false,
                );
            }
            Err(error) => self.notify(error, true),
        }
    }

    fn album_rows(&self) -> Vec<Row> {
        let Some(album) = self.albums.entries.get(self.albums.selected) else {
            return Vec::new();
        };
        let query = self.albums.query.trim().to_lowercase();
        let matches = |clip: &Clip| {
            query.is_empty()
                || clip.game.to_lowercase().contains(&query)
                || browser::clip_name(clip).to_lowercase().contains(&query)
        };
        if self.albums.adding {
            let members: HashSet<_> = album.clips.iter().collect();
            self.clips
                .iter()
                .enumerate()
                .filter(|(_, clip)| matches(clip))
                .map(|(i, clip)| Row::Clip(i, members.contains(&clip.path)))
                .collect()
        } else {
            let available: HashMap<_, _> = self
                .clips
                .iter()
                .enumerate()
                .map(|(i, c)| (&c.path, i))
                .collect();
            album
                .clips
                .iter()
                .enumerate()
                .filter_map(|(i, path)| {
                    if let Some(&j) = available.get(path) {
                        matches(&self.clips[j]).then_some(Row::Clip(j, true))
                    } else {
                        path.to_string_lossy()
                            .to_lowercase()
                            .contains(&query)
                            .then_some(Row::Missing(i))
                    }
                })
                .collect()
        }
    }

    pub(super) fn album_indices(&self) -> Vec<usize> {
        self.album_rows()
            .into_iter()
            .filter_map(|row| match row {
                Row::Clip(index, _) => Some(index),
                Row::Missing(_) => None,
            })
            .collect()
    }

    pub(super) fn previous_albums(&mut self, ui: &mut egui::Ui) {
        if let Some(problem) = &self.albums.problem {
            ui.label(RichText::new(problem).color(RED));
            if theme::secondary(ui, "Retry").clicked() {
                self.albums = Albums::load();
            }
            return;
        }
        let mut selected = None;
        for (index, album) in self.albums.entries.iter().enumerate() {
            ui.push_id(("previous-album", index), |ui| {
                let (rect, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 60.0), Sense::click());
                if !ui.is_rect_visible(rect) {
                    return;
                }
                let active = response.hovered() || response.has_focus();
                let p = ui.painter();
                p.rect_filled(rect, 14, if active { HOVER } else { PANEL });
                browser::card_outline(p, rect, active);
                theme::icon(
                    p,
                    Icon::Folder,
                    Rect::from_center_size(rect.left_center() + vec2(29.0, 0.0), Vec2::splat(21.0)),
                    MUTED,
                );
                theme::clipped_text(
                    p,
                    Rect::from_min_max(rect.min + vec2(55.0, 0.0), rect.max - vec2(220.0, 0.0)),
                    &album.name,
                    theme::bold(16.0),
                    TEXT,
                );
                p.text(
                    rect.right_center() - vec2(18.0, 0.0),
                    egui::Align2::RIGHT_CENTER,
                    format!("Local copy  ·  {} clips", album.clips.len()),
                    FontId::proportional(13.0),
                    MUTED,
                );
                if response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Review this previous Kidal album and save it to Medal")
                    .clicked()
                {
                    selected = Some(index);
                }
            });
        }
        if let Some(index) = selected {
            self.albums.select(index);
            self.online.select_medal_albums(false);
        }
    }

    pub(super) fn albums_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.collection_header(ui, ctx, self.visible.len());
        if self.online.medal_albums || self.albums.entries.is_empty() {
            egui::ScrollArea::vertical()
                .id_salt(("medal-albums", self.online.album_scroll_key()))
                .auto_shrink([false, false])
                .show(ui, |ui| self.medal_albums_page(ui, ctx));
            return;
        }
        if self.albums.form.is_some() {
            self.album_form(ui);
            return;
        }
        egui::Frame::new()
            .fill(SIDEBAR.gamma_multiply(0.78))
            .stroke(Stroke::new(1.0_f32, LINE))
            .corner_radius(16)
            .inner_margin(egui::Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    if theme::icon_button(ui, Icon::Back, "All albums", 34.0, TEXT).clicked() {
                        self.online.select_medal_albums(true);
                    }
                    let album = &self.albums.entries[self.albums.selected];
                    let (rect, _) = ui.allocate_exact_size(
                        vec2((ui.available_width() - 412.0).clamp(110.0, 460.0), 34.0),
                        Sense::hover(),
                    );
                    theme::clipped_text(ui.painter(), rect, &album.name, theme::bold(18.0), TEXT);
                    if theme::secondary(ui, "Rename").clicked() {
                        self.albums.edit(Form::Rename);
                    }
                    if theme::secondary(ui, "Remove album").clicked() {
                        self.albums.edit(Form::Remove);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(user) = &self.auth.user {
                            let ready = self.share.album_links_ready(&user.id, &self.clips);
                            if ui
                                .add_enabled_ui(ready && self.online.can_edit_albums(), |ui| {
                                    theme::action(ui, Icon::Cloud, "Save to Medal", true)
                                })
                                .inner
                                .clicked()
                            {
                                let album = &self.albums.entries[self.albums.selected];
                                let mut seen = HashSet::new();
                                let ids: Vec<_> = album
                                    .clips
                                    .iter()
                                    .filter_map(|path| self.share.album_content_id(path))
                                    .filter(|id| seen.insert(id.clone()))
                                    .collect();
                                let skipped = album.clips.len().saturating_sub(ids.len());
                                self.import_previous_album(album.name.clone(), ids, skipped);
                            }
                        } else if theme::primary(ui, "Sign in to Medal").clicked() {
                            self.navigate(Page::Account);
                        }
                    });
                });
            });
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(0, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("This local copy is separate from your account. Save to Medal to copy only clips with existing links.").color(MUTED));
                self.album_contents(ui, ctx);
            });
    }

    fn album_form(&mut self, ui: &mut egui::Ui) {
        let (heading, action) = match &self.albums.form {
            Some(Form::Rename) => ("Rename album", "Save changes"),
            Some(Form::Remove) => ("Remove album?", "Remove album"),
            None => return,
        };
        ui.add_space((ui.available_height() * 0.25).max(12.0));
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(heading).font(theme::bold(24.0)));
            let mut submit = false;
            if matches!(self.albums.form, Some(Form::Remove)) {
                ui.label(
                    RichText::new(format!(
                        "“{}” will be removed. All videos will stay on disk.",
                        self.albums.entries[self.albums.selected].name
                    ))
                    .color(MUTED),
                );
            } else {
                let input = ui.add(
                    egui::TextEdit::singleline(&mut self.albums.name)
                        .hint_text("Album name")
                        .char_limit(64)
                        .desired_width(355.0),
                );
                if std::mem::take(&mut self.albums.focus) {
                    input.request_focus();
                }
                submit = input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() - 230.0).max(0.0) / 2.0);
                if theme::secondary(ui, "Cancel").clicked()
                    || ui.input(|i| i.key_pressed(egui::Key::Escape))
                {
                    self.albums.form = None;
                }
                if (theme::primary(ui, action).clicked() || submit)
                    && let Err(error) = self.albums.submit()
                {
                    self.notify(error, true);
                }
            });
        });
    }

    fn album_contents(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let index = self.albums.selected;
        let count = self.albums.entries[index].clips.len();
        let mut reset = false;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(if self.albums.adding {
                    "Choose clips"
                } else {
                    "Album clips"
                })
                .font(theme::bold(21.0)),
            );
            egui::Frame::new()
                .fill(theme::accent().gamma_multiply(0.14))
                .corner_radius(7)
                .inner_margin(egui::Margin::symmetric(8, 3))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(count.to_string())
                            .font(theme::bold(13.0))
                            .color(theme::accent()),
                    );
                });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::action(
                    ui,
                    if self.albums.adding {
                        Icon::Check
                    } else {
                        Icon::Import
                    },
                    if self.albums.adding {
                        "Done"
                    } else {
                        "Add clips"
                    },
                    true,
                )
                .clicked()
                {
                    self.albums.adding = !self.albums.adding;
                    self.albums.query.clear();
                    reset = true;
                }
                reset |= theme::search(ui, &mut self.albums.query, "Search clips or games", 260.0);
            });
        });
        let rows = self.album_rows();
        if rows.is_empty() {
            ui.add_space((ui.available_height() * 0.25).max(10.0));
            ui.vertical_centered(|ui| {
                if self.loading {
                    ui.spinner();
                } else if !self.albums.query.is_empty() {
                    ui.label("No matching clips");
                    if theme::secondary(ui, "Clear search").clicked() {
                        self.albums.query.clear();
                    }
                } else if self.albums.adding {
                    ui.label("Import a video folder to start adding clips.");
                    if theme::secondary(ui, "Import folder").clicked() {
                        self.choose_folder(ctx, false);
                    }
                } else {
                    ui.label(RichText::new("This album is empty").font(theme::bold(20.0)));
                    ui.label(
                        RichText::new("Choose Add clips or right-click a video in your library.")
                            .color(MUTED),
                    );
                }
            });
            return;
        }
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt(("album_clips", index, self.albums.adding))
            .auto_shrink([false, false]);
        if reset {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        let mut toggle = None;
        scroll.show_rows(ui, ROW_HEIGHT, rows.len(), |ui, range| {
            for &row in &rows[range] {
                if let Some(path) = self.album_row(ui, row) {
                    toggle = Some(path);
                }
            }
        });
        if let Some(path) = toggle {
            self.change_membership(index, &path);
        }
    }

    fn album_row(&mut self, ui: &mut egui::Ui, row: Row) -> Option<PathBuf> {
        let (path, title, detail, member, playable) = match row {
            Row::Clip(j, member) => {
                let clip = &self.clips[j];
                let mut detail = format!("{}  ·  {}", clip.game, format_bytes(clip.size_bytes));
                if clip.duration_seconds > 0.0 {
                    detail.push_str(&format!("  ·  {}", format_duration(clip.duration_seconds)));
                }
                (
                    clip.path.clone(),
                    browser::clip_name(clip),
                    detail,
                    member,
                    Some(j),
                )
            }
            Row::Missing(j) => {
                let path = self.albums.entries[self.albums.selected].clips[j].clone();
                let title = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                (path, title, "Not in your library".into(), true, None)
            }
        };
        let mut toggle = false;
        ui.push_id(&path, |ui| {
            let selected = member && self.albums.adding;
            let accent = theme::accent();
            egui::Frame::new()
                .fill(if selected {
                    PANEL.lerp_to_gamma(accent, 0.07)
                } else {
                    PANEL
                })
                .stroke(Stroke::new(1.0_f32, if selected { accent } else { LINE }))
                .corner_radius(15)
                .inner_margin(egui::Margin {
                    left: 7,
                    top: 7,
                    bottom: 7,
                    right: 14,
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let sense = if playable.is_some() {
                            Sense::click()
                        } else {
                            Sense::hover()
                        };
                        let (r, response) = ui.allocate_exact_size(
                            vec2(ui.available_width() - 120.0, THUMBNAIL.y),
                            sense,
                        );
                        let thumb = Rect::from_min_size(r.min, THUMBNAIL);
                        let highlighted =
                            playable.is_some() && (response.hovered() || response.has_focus());
                        self.album_preview(ui, &path, thumb, playable, highlighted);
                        let text_left = THUMBNAIL.x + 17.0;
                        let width = (r.width() - text_left).max(20.0);
                        for (y, text, font, color) in [
                            (
                                10.0,
                                title.as_str(),
                                theme::bold(16.0),
                                if highlighted { accent } else { TEXT },
                            ),
                            (
                                35.0,
                                detail.as_str(),
                                FontId::proportional(13.0),
                                if playable.is_some() { MUTED } else { RED },
                            ),
                        ] {
                            theme::clipped_text(
                                ui.painter(),
                                Rect::from_min_size(r.min + vec2(text_left, y), vec2(width, 22.0)),
                                text,
                                font,
                                color,
                            );
                        }
                        let response = response.on_hover_text(path.to_string_lossy());
                        if let Some(j) = playable
                            && response
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                        {
                            self.visible = self.album_indices();
                            self.open_clip(ui.ctx(), self.clips[j].clone(), false);
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let button = if member {
                                theme::secondary(ui, "Remove").on_hover_text(
                                    "Remove from this album and keep the video on disk",
                                )
                            } else {
                                theme::action(ui, Icon::Import, "Add", false)
                            };
                            toggle = button.clicked();
                        });
                    });
                });
        });
        toggle.then_some(path)
    }

    fn album_preview(
        &mut self,
        ui: &egui::Ui,
        path: &Path,
        rect: Rect,
        clip_index: Option<usize>,
        highlight: bool,
    ) {
        let p = ui.painter();
        p.rect_filled(rect, 9, SIDEBAR);
        let mut placeholder = true;
        if let Some((texture, used)) = self.textures.get_mut(path) {
            *used = ui.ctx().cumulative_frame_nr();
            if let Some(texture) = texture {
                egui::Image::new(&*texture)
                    .uv(browser::cover_uv(texture.size_vec2(), rect.size()))
                    .corner_radius(9)
                    .paint_at(ui, rect);
                placeholder = false;
            }
        } else if let Some(index) = clip_index
            && !self.preview_pending.contains(path)
        {
            self.request_preview(&self.clips[index].clone());
        }
        let symbol = Rect::from_center_size(rect.center(), Vec2::splat(18.0));
        let available = clip_index.is_some();
        if available && highlight {
            browser::play_overlay(p, rect, 17.0);
        } else if placeholder {
            theme::icon(
                p,
                if available { Icon::Library } else { Icon::Info },
                symbol,
                MUTED,
            );
        }
    }
}
