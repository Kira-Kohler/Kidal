use super::*;
use chrono::{DateTime, Local, NaiveDateTime};
use egui::{Align2, CornerRadius, pos2, vec2};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sort {
    #[default]
    Recent,
    Oldest,
    Largest,
    Name,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tile {
    Local(usize),
    Medal(usize),
}

impl Sort {
    fn label(self) -> &'static str {
        match self {
            Self::Recent => "Newest first",
            Self::Oldest => "Oldest first",
            Self::Largest => "Largest first",
            Self::Name => "Name",
        }
    }
}

pub(super) fn clip_name(clip: &Clip) -> String {
    if let Some(raw) = clip.title.strip_prefix("MedalTV")
        && let Some(suffix) = raw.get(raw.len().saturating_sub(17)..)
        && suffix.len() == 17
        && suffix.bytes().all(|b| b.is_ascii_digit())
        && let Ok(time) = NaiveDateTime::parse_from_str(suffix, "%Y%m%d%H%M%S%3f")
    {
        return format!("{} · {}", clip.game, time.format("%H:%M:%S"));
    }
    clip.title.clone()
}

fn clip_source(clip: &Clip) -> String {
    let stem = clip.path.file_stem().unwrap_or_default().to_string_lossy();
    let recorder = if stem.starts_with("MedalTV") {
        Some("Medal")
    } else if stem
        .strip_prefix("Clip ")
        .is_some_and(|date| NaiveDateTime::parse_from_str(date, "%Y-%m-%d %H-%M-%S-%6f").is_ok())
    {
        Some("Kidal")
    } else {
        None
    };
    let game = clip.game.trim();
    match (recorder, game) {
        (Some(name), "" | "Screen recording") => name.to_owned(),
        (Some(name), game) if !game.eq_ignore_ascii_case(name) => format!("{name}  ·  {game}"),
        (None, "" | "Screen recording") => "On this PC".into(),
        _ => game.to_owned(),
    }
}

fn short_date(created: i64) -> String {
    let Some(time) = DateTime::from_timestamp(created, 0) else {
        return String::new();
    };
    let time = time.with_timezone(&Local);
    match (Local::now().date_naive() - time.date_naive()).num_days() {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ => time.format("%b %-d, %Y").to_string(),
    }
}

pub(super) fn cover_uv(size: Vec2, frame: Vec2) -> Rect {
    let ratio = size.x * frame.y / (size.y * frame.x);
    Rect::from_center_size(pos2(0.5, 0.5), vec2((1.0 / ratio).min(1.0), ratio.min(1.0)))
}

impl MedalApp {
    pub(super) fn filtered_indices(&self) -> Vec<usize> {
        if self.page == Page::Albums {
            return self.album_indices();
        }
        let search = self.search.trim().to_lowercase();
        let mut matches: Vec<_> = self
            .clips
            .iter()
            .enumerate()
            .filter(|(_, clip)| {
                (self.page != Page::Favorites || clip.favorite)
                    && (self.game_filter.is_empty() || clip.game == self.game_filter)
                    && (search.is_empty()
                        || clip.title.to_lowercase().contains(&search)
                        || clip.game.to_lowercase().contains(&search)
                        || clip_name(clip).to_lowercase().contains(&search))
            })
            .map(|(index, _)| index)
            .collect();
        match self.sort {
            Sort::Recent => {}
            Sort::Oldest => matches.reverse(),
            Sort::Largest => matches.sort_by_key(|&i| std::cmp::Reverse(self.clips[i].size_bytes)),
            Sort::Name => matches.sort_by_cached_key(|&i| clip_name(&self.clips[i]).to_lowercase()),
        }
        matches
    }

    pub(super) fn toggle_favorite(&mut self, path: &std::path::Path) {
        let starred = self
            .clips
            .iter()
            .any(|clip| clip.path == path && clip.favorite);
        self.set_local_favorites(vec![path.to_owned()], !starred);
    }

    fn favorite_tiles(&self) -> Vec<Tile> {
        let query = self.search.trim().to_lowercase();
        let remote = self.online.favorite_clips();
        let mut tiles = self
            .visible
            .iter()
            .copied()
            .map(Tile::Local)
            .collect::<Vec<_>>();
        for (index, clip) in remote.iter().enumerate() {
            if self.online.favorite_has_local_copy(&clip.id)
                || !self.game_filter.is_empty() && self.game_filter != clip.game
                || !query.is_empty()
                    && !clip.title.to_lowercase().contains(&query)
                    && !clip.game.to_lowercase().contains(&query)
            {
                continue;
            }
            tiles.push(Tile::Medal(index));
        }
        let date = |tile: &Tile| match *tile {
            Tile::Local(i) => self.clips[i].created,
            Tile::Medal(i) => remote[i].created,
        };
        match self.sort {
            Sort::Recent => tiles.sort_by_key(|t| std::cmp::Reverse(date(t))),
            Sort::Oldest => tiles.sort_by_key(date),
            Sort::Largest => tiles.sort_by_key(|t| {
                std::cmp::Reverse(match *t {
                    Tile::Local(i) => self.clips[i].size_bytes,
                    Tile::Medal(i) => remote[i].size_bytes,
                })
            }),
            Sort::Name => tiles.sort_by_cached_key(|t| match *t {
                Tile::Local(i) => clip_name(&self.clips[i]).to_lowercase(),
                Tile::Medal(i) => remote[i].title.to_lowercase(),
            }),
        }
        tiles
    }

    pub(super) fn copy_path(&mut self, ctx: &egui::Context, clip: &Clip) {
        ctx.copy_text(clip.path.to_string_lossy().into_owned());
        self.notify("Video path copied.", false);
    }

    pub(super) fn reveal(&mut self, clip: &Clip) {
        if let Err(error) = crate::platform::reveal_file(&clip.path) {
            self.notify(error, true);
        }
    }

    pub(super) fn collection_header(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        visible: usize,
    ) {
        let albums = self.page == Page::Albums;
        let library = self.page == Page::Library;
        let cloud = library && self.online.cloud_library;
        let title = if albums {
            "Albums"
        } else if library {
            "Clip library"
        } else {
            "Favorites"
        };
        let compact = self.online.has_playback() || self.oauth.active();
        let height = if compact {
            74.0
        } else if library {
            (ctx.content_rect().height() * 0.18).clamp(124.0, 174.0)
        } else {
            100.0
        };
        let (header, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let background = Rect::from_x_y_ranges(ctx.content_rect().x_range(), header.y_range());
        if !compact {
            theme::banner(ui, background);
        }
        let title_origin =
            header.left_center() - vec2(0.0, if !compact && library { 26.0 } else { 0.0 });
        let heading = ui.painter().text(
            title_origin,
            Align2::LEFT_CENTER,
            title,
            theme::display(if compact {
                40.0
            } else {
                (height * 0.43).clamp(50.0, 64.0)
            }),
            TEXT,
        );
        if !albums
            && (!cloud || self.auth.user.is_some())
            && (!self.loading || !self.clips.is_empty() || visible > 0)
        {
            let count = if cloud {
                self.online.cloud_clip_count()
            } else {
                visible
            };
            let label = if count == 1 {
                "1 clip".to_owned()
            } else {
                format!("{count} clips")
            };
            let galley = ui.painter().layout_no_wrap(label, theme::bold(13.0), TEXT);
            let pill = Rect::from_min_size(
                heading.right_center() + vec2(18.0, -13.0),
                vec2(galley.size().x + 20.0, 26.0),
            );
            ui.painter()
                .rect_filled(pill, 9, Color32::from_white_alpha(21));
            ui.painter()
                .galley(pill.center() - galley.size() * 0.5, galley, TEXT);
        }
        if library {
            let origin = if compact {
                heading.right_center() + vec2(105.0, -23.0)
            } else {
                header.left_bottom() - vec2(0.0, 46.0 + (height * 0.13).round())
            };
            let selector = Rect::from_min_size(origin, vec2(296.0, 46.0));
            ui.painter()
                .rect_filled(selector, 16, BG.gamma_multiply(0.87));
            ui.painter().rect_stroke(
                selector,
                16,
                Stroke::new(1.0_f32, LINE),
                egui::StrokeKind::Inside,
            );
            for (remote, icon, label) in [
                (false, Icon::Desktop, "On this PC"),
                (true, Icon::Cloud, "Medal account"),
            ] {
                let x = if remote { 135.0 } else { 4.0 };
                let width = if remote { 157.0 } else { 128.0 };
                let rect = Rect::from_min_size(origin + vec2(x, 4.0), vec2(width, 38.0));
                let response = ui
                    .interact(rect, ui.id().with(("source", remote)), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                let active = remote == cloud;
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::SelectableLabel,
                        true,
                        active,
                        label,
                    )
                });
                let hot = response.hovered() || response.has_focus();
                if active || hot {
                    theme::glass(ui, rect, 12, active, hot);
                }
                let color = if active {
                    theme::contrast(theme::accent())
                } else if hot {
                    TEXT
                } else {
                    MUTED
                };
                theme::icon(
                    ui.painter(),
                    icon,
                    Rect::from_center_size(rect.left_center() + vec2(23.0, 0.0), Vec2::splat(17.0)),
                    color,
                );
                ui.painter().text(
                    rect.left_center() + vec2(40.0, 0.0),
                    Align2::LEFT_CENTER,
                    label,
                    theme::bold(15.0),
                    color,
                );
                if response.clicked() && !active {
                    self.selection = None;
                    if !remote {
                        self.leave_sign_in();
                    }
                    self.online.select_cloud_library(remote);
                }
            }
        }
        ui.add_space(8.0);
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) -> bool {
        let mut reset = false;
        ui.horizontal(|ui| {
            let width = ui.available_width();
            ui.spacing_mut().item_spacing.x = 9.0;
            let favorites = self.page == Page::Favorites;
            let games = if favorites {
                let mut games = self.games.clone();
                games.extend(
                    self.online
                        .favorite_clips()
                        .iter()
                        .filter(|c| !c.game.is_empty())
                        .map(|c| c.game.clone()),
                );
                games.sort();
                games.dedup();
                Some(games)
            } else {
                None
            };
            let filter = &mut self.game_filter;
            egui::ComboBox::from_id_salt("game_filter")
                .selected_text(if filter.is_empty() {
                    "All games"
                } else {
                    filter.as_str()
                })
                .truncate()
                .width(165.0)
                .show_ui(ui, |ui| {
                    reset |= ui
                        .selectable_value(filter, String::new(), "All games")
                        .changed();
                    for game in games.as_ref().unwrap_or(&self.games) {
                        reset |= ui.selectable_value(filter, game.clone(), game).changed();
                    }
                });
            egui::ComboBox::from_id_salt("sort")
                .selected_text(self.sort.label())
                .width(139.0)
                .show_ui(ui, |ui| {
                    for order in [Sort::Recent, Sort::Oldest, Sort::Largest, Sort::Name] {
                        reset |= ui
                            .selectable_value(&mut self.sort, order, order.label())
                            .changed();
                    }
                });
            if theme::icon_button(
                ui,
                Icon::Grid,
                if self.large_cards {
                    "Compact thumbnails"
                } else {
                    "Large thumbnails"
                },
                34.0,
                if self.large_cards {
                    theme::accent()
                } else {
                    MUTED
                },
            )
            .clicked()
            {
                self.large_cards = !self.large_cards;
            }
            if !favorites && !self.visible.is_empty() {
                let select = if width >= 820.0 {
                    theme::action(ui, Icon::Check, "Select", false)
                } else {
                    theme::icon_button(ui, Icon::Check, "Select clips", 34.0, MUTED)
                };
                if select.on_hover_text("Select multiple clips or Ctrl-click a clip").clicked() {
                    self.selection = Some(selection::Selection::default());
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if favorites && self.auth.user.is_none() {
                    if theme::action(ui, Icon::User, "Sign in to Medal", false).clicked() {
                        self.navigate(Page::Account)
                    }
                } else if favorites {
                    if self.online.favorites_loading(){
                        ui.label(RichText::new("Syncing favorites…").color(MUTED).size(13.));
                    }else{
                        let count=self.online.favorite_clips().iter().filter(|c|!self.online.favorite_has_local_copy(&c.id)).count();
                        ui.label(RichText::new(format!("{count} from Medal")).color(MUTED).size(13.)).on_hover_text("Cloud clips without a local copy. Press F5 to check your full Medal library.");
                    }
                } else if theme::action(ui, Icon::Import, "Import folder", false).clicked() {
                    self.choose_folder(ctx, false);
                }
                if self.loading || favorites && self.online.favorites_loading() {
                    ui.add_sized(
                        vec2(34.0, 34.0),
                        egui::Spinner::new().size(17.0).color(theme::accent()),
                    );
                } else if theme::icon_button(
                    ui,
                    Icon::Refresh,
                    if favorites {
                        "Refresh local and Medal favorites (F5)"
                    } else {
                        "Refresh library (F5)"
                    },
                    34.0,
                    MUTED,
                )
                .clicked()
                    || (!self.deletion.dialog_open() && ctx.input(|i| i.key_pressed(egui::Key::F5)))
                {
                    if favorites {
                        self.online.sync_favorites(ctx, true);
                    }
                    self.refresh(ctx);
                }
                let search_width = (width * 0.29).clamp(200.0, 360.0).min(ui.available_width());
                reset |= theme::search(ui, &mut self.search, "Search clips or games", search_width);
            });
        });
        reset
    }

    pub(super) fn library_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.filter_dirty {
            self.visible = self.filtered_indices();
            self.filter_dirty = false;
        }
        let favorites = self.page == Page::Favorites;
        let mut tiles = if favorites {
            self.online.sync_favorites(ctx, false);
            Some(self.favorite_tiles())
        } else {
            None
        };
        self.collection_header(ui, ctx, tiles.as_ref().map_or(self.visible.len(), Vec::len));
        if self.page == Page::Library && self.online.cloud_library {
            egui::ScrollArea::vertical()
                .id_salt(("cloud-library", self.online.has_playback()))
                .auto_shrink([false, false])
                .show(ui, |ui| self.cloud_library_page(ui, ctx));
            return;
        }
        let reset = !self.selection_toolbar(ui, ctx) && self.toolbar(ui, ctx);
        if favorites && let Some(problem) = self.online.favorites_problem().map(str::to_owned) {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(RED, problem);
                if theme::secondary(ui, "Retry").clicked() {
                    if self.online.api().is_none() {
                        self.connect_online(ctx)
                    } else {
                        self.refresh(ctx);
                    }
                    self.online.sync_favorites(ctx, true);
                }
            });
        }
        if reset || self.filter_dirty {
            self.visible = self.filtered_indices();
            self.filter_dirty = false;
            if favorites {
                tiles = Some(self.favorite_tiles());
            }
        }
        let total = tiles.as_ref().map_or(self.visible.len(), Vec::len);
        let gap = CARD_GAP;
        egui::Frame::new()
            .inner_margin(egui::Margin {
                left: 0,
                right: 0,
                top: 7,
                bottom: 0,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if total == 0 {
                    self.empty_library(ui, ctx);
                    return;
                }
                ui.spacing_mut().item_spacing = Vec2::splat(gap);
                let min = if self.large_cards {
                    365.0
                } else {
                    MIN_CARD_WIDTH
                };
                let columns = ((ui.available_width() + gap) / (min + gap))
                    .floor()
                    .max(1.0) as usize;
                let width = (ui.available_width() - (columns - 1) as f32 * gap) / columns as f32;
                let height = (width * 9.0 / 16.0).round() + CLIP_FOOTER;
                let mut scroll = egui::ScrollArea::vertical()
                    .id_salt(("clips", self.page == Page::Favorites))
                    .auto_shrink([false, false]);
                if reset {
                    scroll = scroll.vertical_scroll_offset(0.0);
                }
                scroll.show_rows(ui, height, total.div_ceil(columns), |ui, rows| {
                    for row in rows {
                        ui.horizontal_top(|ui| {
                            for i in row * columns..((row + 1) * columns).min(total) {
                                let tile = tiles
                                    .as_ref()
                                    .map_or_else(|| Tile::Local(self.visible[i]), |tiles| tiles[i]);
                                let index = match tile {
                                    Tile::Medal(index) => {
                                        self.medal_favorite_card(
                                            ui,
                                            ctx,
                                            index,
                                            vec2(width, height),
                                        );
                                        continue;
                                    }
                                    Tile::Local(index) => index,
                                };
                                let clip = self.clips[index].clone();
                                ui.push_id(&clip.path, |ui| {
                                    self.clip_card(ui, &clip, vec2(width, height))
                                });
                            }
                        });
                    }
                });
            });
    }

    fn empty_library(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let filtered = !self.game_filter.is_empty() || !self.search.is_empty();
        let favorites = self.page == Page::Favorites;
        let syncing = favorites && (self.online.favorites_loading() || self.auth.is_busy());
        let (icon, title, hint, action) = if syncing {
            (
                Icon::Star,
                "Loading favorites…",
                "Checking your Medal account.",
                "",
            )
        } else if self.loading {
            (
                Icon::Library,
                "Looking for clips…",
                "Scanning your library folders.",
                "",
            )
        } else if filtered {
            (
                Icon::Search,
                "No matching clips",
                "Try a different game or part of the clip name.",
                "Clear filters",
            )
        } else if favorites && self.online.favorites_problem().is_some() {
            (
                Icon::Cloud,
                "Medal favorites unavailable",
                "Your local favorites are still on this PC.",
                "View library",
            )
        } else if favorites {
            (
                Icon::Star,
                "No favorites yet",
                "Star a clip to find it here.",
                "View library",
            )
        } else {
            (
                Icon::Library,
                "Your library is empty",
                "Drop a video folder here or start capture to save your first clip.",
                "Import folder",
            )
        };
        ui.add_space((ui.available_height() * 0.44 - 99.0).max(8.0));
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            empty_gallery_icon(ui, icon);
            ui.label(RichText::new(title).font(theme::bold(22.0)));
            ui.label(RichText::new(hint).color(MUTED));
            ui.add_space(4.0);
            if self.loading || syncing {
                ui.spinner();
            } else if theme::primary(ui, action).clicked() {
                if filtered {
                    self.game_filter.clear();
                    self.search.clear();
                    self.filter_dirty = true;
                } else if favorites {
                    self.online.select_cloud_library(false);
                    self.navigate(Page::Library);
                } else {
                    self.choose_folder(ctx, false);
                }
            }
        });
    }

    pub(super) fn clip_card(&mut self, ui: &mut egui::Ui, clip: &Clip, size: Vec2) {
        let (card, _) = ui.allocate_exact_size(size, Sense::hover());
        if !ui.is_rect_visible(card) {
            return;
        }
        let img = Rect::from_min_max(card.min, card.max - vec2(0.0, CLIP_FOOTER));
        let p = ui.painter();
        let selecting = self.selection.is_some();
        let on_image = ui
            .interact(
                if selecting { card } else { img },
                ui.id().with(if selecting { "select" } else { "play" }),
                if selecting {
                    Sense::click()
                } else {
                    Sense::click_and_drag()
                },
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let show_play = !selecting && (on_image.hovered() || on_image.has_focus());
        let corners = PREVIEW_CORNERS;
        p.rect_filled(card, 14, PANEL);
        p.rect_filled(img, corners, SIDEBAR);
        if let Some((texture, last_used)) = self.textures.get_mut(&clip.path) {
            *last_used = ui.ctx().cumulative_frame_nr();
            if let Some(texture) = texture {
                egui::Image::new(&*texture)
                    .uv(cover_uv(texture.size_vec2(), img.size()))
                    .corner_radius(corners)
                    .paint_at(ui, img);
            } else if !show_play {
                p.text(
                    img.center(),
                    Align2::CENTER_CENTER,
                    "Preview unavailable",
                    FontId::proportional(13.0),
                    MUTED,
                );
            }
        } else {
            self.request_preview(clip);
            if !show_play {
                theme::icon(
                    p,
                    Icon::Library,
                    Rect::from_center_size(img.center(), Vec2::splat(27.0)),
                    MUTED,
                );
            }
        }
        let show_actions = ui.rect_contains_pointer(card) || on_image.has_focus();
        if show_play {
            p.rect_filled(img, corners, Color32::from_rgba_unmultiplied(5, 16, 36, 82));
            play_overlay(p, img, 22.0);
        }
        if clip.duration_seconds > 0.0 {
            let time = p.layout_no_wrap(
                format_duration(clip.duration_seconds),
                theme::bold(12.5),
                TEXT,
            );
            let badge = Rect::from_min_max(
                img.max - vec2(24.0 + time.size().x, 33.0),
                img.max - vec2(9.0, 9.0),
            );
            floating_bar(p, badge);
            p.galley(badge.center() - time.size() * 0.5, time, TEXT);
        }
        p.hline(
            img.x_range(),
            img.bottom(),
            if clip.favorite {
                Stroke::new(2.0_f32, theme::accent())
            } else {
                Stroke::new(1.0_f32, LINE)
            },
        );
        let title_rect = Rect::from_min_size(
            img.left_bottom() + vec2(13.0, 8.0),
            vec2(size.x - 85.0, 24.0),
        );
        theme::clipped_text(p, title_rect, &clip_name(clip), theme::bold(15.5), TEXT);
        let center = img.left_bottom() + vec2(20.0, 45.0);
        theme::icon(
            p,
            Icon::Desktop,
            Rect::from_center_size(center, Vec2::splat(13.0)),
            MUTED,
        );
        let source = clip_source(clip);
        let source = source.as_str();
        let date = short_date(clip.created);
        let file_size = format_bytes(clip.size_bytes);
        let details = Rect::from_min_size(center + vec2(13.0, -11.0), vec2(size.x - 45.0, 22.0));
        let font = FontId::proportional(12.5);
        let full = format!("{source}  ·  {file_size}  ·  {date}");
        let measured = p.layout_no_wrap(full.clone(), font.clone(), MUTED);
        if measured.size().x <= details.width() {
            p.galley(
                details.left_center() - vec2(0.0, measured.size().y * 0.5),
                measured,
                MUTED,
            );
        } else {
            let suffix = p.layout_no_wrap(format!("  ·  {date}"), font.clone(), MUTED);
            let name = Rect::from_min_max(details.min, details.max - vec2(suffix.size().x, 0.0));
            theme::clipped_text(p, name, source, font, MUTED);
            let width = p
                .layout_no_wrap(source.to_owned(), FontId::proportional(12.5), MUTED)
                .size()
                .x
                .min(name.width());
            p.galley(
                details.left_center() + vec2(width, -suffix.size().y * 0.5),
                suffix,
                MUTED,
            );
            if !selecting {
                ui.interact(details, ui.id().with("details"), Sense::hover())
                    .on_hover_text(full);
            }
        }
        if let Some(selection) = &self.selection {
            selection.paint(ui, card, clip, show_actions);
            on_image.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::Checkbox,
                    true,
                    selection.contains(clip),
                    clip_name(clip),
                )
            });
            if clip.favorite {
                theme::icon(
                    p,
                    Icon::Starred,
                    Rect::from_center_size(
                        img.right_bottom() + vec2(-21.0, 21.0),
                        Vec2::splat(15.0),
                    ),
                    theme::accent(),
                );
            }
            if on_image.clicked() {
                self.select_clip(clip, ui.input(|i| i.modifiers.shift));
            }
            return;
        }
        let title = ui
            .interact(title_rect, ui.id().with("title"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(clip.path.to_string_lossy());
        let star =
            Rect::from_center_size(img.right_bottom() + vec2(-51.0, 21.0), Vec2::splat(30.0));
        if card_button(
            ui,
            star,
            if clip.favorite {
                Icon::Starred
            } else {
                Icon::Star
            },
            if clip.favorite {
                "Remove from favorites"
            } else {
                "Add to favorites"
            },
            if clip.favorite {
                theme::accent()
            } else {
                MUTED
            },
        )
        .clicked()
        {
            self.toggle_favorite(&clip.path);
        }
        let mut trim = false;
        if show_actions {
            let bar = Rect::from_min_size(img.left_top() + vec2(8.0, 8.0), vec2(128.0, 32.0));
            floating_bar(p, bar);
            let button = |i: f32, icon: Icon, hint: &str| {
                card_button(
                    ui,
                    Rect::from_min_size(bar.min + vec2(i * 32.0, 0.0), Vec2::splat(32.0)),
                    icon,
                    hint,
                    TEXT,
                )
                .clicked()
            };
            trim = button(0.0, Icon::Trim, "Trim");
            if button(1.0, Icon::Share, "Share") {
                self.open_share(clip.path.clone());
            }
            if button(2.0, Icon::Copy, "Copy file path") {
                self.copy_path(ui.ctx(), clip);
            }
            if button(3.0, Icon::Folder, "Show in folder") {
                self.reveal(clip);
            }
        }
        let more = card_button(
            ui,
            Rect::from_center_size(img.right_bottom() + vec2(-20.0, 21.0), Vec2::splat(30.0)),
            Icon::More,
            "More options",
            MUTED,
        );
        let highlighted = show_actions || title.has_focus() || more.has_focus();
        card_outline(p, card, highlighted);
        egui::Popup::menu(&more).show(|ui| self.clip_menu(ui, clip));
        on_image.context_menu(|ui| self.clip_menu(ui, clip));
        title.context_menu(|ui| self.clip_menu(ui, clip));
        if on_image.drag_started_by(egui::PointerButton::Primary)
            && let Err(error) = crate::platform::drag_clip(&clip.path)
        {
            self.notify(error, true);
        }
        let modifiers = ui.input(|i| i.modifiers);
        if self.page == Page::Library
            && (on_image.clicked() || title.clicked())
            && (modifiers.command || modifiers.shift)
        {
            self.select_clip(clip, modifiers.shift);
        } else if on_image.clicked() || title.clicked() || trim {
            self.open_clip(ui.ctx(), clip.clone(), trim);
        }
    }

    fn clip_menu(&mut self, ui: &mut egui::Ui, clip: &Clip) {
        ui.set_min_width(190.0);
        ui.spacing_mut().item_spacing.y = 3.0;
        if self.page == Page::Library && ui.button("Select clip").clicked() {
            ui.close();
            self.select_clip(clip, false);
        }
        if ui.button("Play clip").clicked() {
            ui.close();
            self.open_clip(ui.ctx(), clip.clone(), false);
        }
        if ui.button("Trim").clicked() {
            ui.close();
            self.open_clip(ui.ctx(), clip.clone(), true);
        }
        if ui.button("Share").clicked() {
            ui.close();
            self.open_share(clip.path.clone());
        }
        ui.separator();
        self.album_menu(ui, &clip.path);
        if ui
            .button(if clip.favorite {
                "Remove from favorites"
            } else {
                "Add to favorites"
            })
            .clicked()
        {
            ui.close();
            self.toggle_favorite(&clip.path);
        }
        ui.separator();
        if ui.button("Copy file path").clicked() {
            ui.close();
            self.copy_path(ui.ctx(), clip);
        }
        if ui.button("Show in folder").clicked() {
            ui.close();
            self.reveal(clip);
        }
        ui.separator();
        if ui
            .button(RichText::new("Move to Recycle Bin…").color(RED))
            .clicked()
        {
            ui.close();
            self.request_local_deletes(vec![clip.clone()]);
        }
    }
}

pub(super) const CLIP_FOOTER: f32 = 66.0;
pub(super) const MIN_CARD_WIDTH: f32 = 250.0;
pub(super) const CARD_GAP: f32 = 15.0;
pub(super) const PREVIEW_CORNERS: CornerRadius = CornerRadius {
    nw: 14,
    ne: 14,
    ..CornerRadius::ZERO
};

pub(super) fn card_outline(p: &egui::Painter, card: Rect, highlighted: bool) {
    p.rect_stroke(
        card,
        14,
        if highlighted {
            Stroke::new(1.8_f32, TEXT)
        } else {
            Stroke::new(1.0_f32, LINE)
        },
        egui::StrokeKind::Inside,
    );
}

pub(super) fn empty_gallery_icon(ui: &mut egui::Ui, icon: Icon) {
    let (slot, _) = ui.allocate_exact_size(vec2(144.0, 87.0), Sense::hover());
    let p = ui.painter();
    let front = Rect::from_center_size(slot.center() + vec2(0.0, 8.0), vec2(108.0, 64.0));
    for (offset, fill) in [(vec2(-16.0, -17.0), SIDEBAR), (vec2(16.0, -11.0), PANEL)] {
        let layer = front.translate(offset);
        p.rect_filled(layer, 12, fill);
        p.rect_stroke(
            layer,
            12,
            Stroke::new(1.0_f32, LINE),
            egui::StrokeKind::Inside,
        );
    }
    p.rect_filled(front, 12, SIDEBAR);
    theme::glass(ui, front, 12, false, false);
    theme::icon(
        p,
        icon,
        Rect::from_center_size(front.center(), Vec2::splat(30.0)),
        theme::accent(),
    );
}

fn floating_bar(p: &egui::Painter, rect: Rect) {
    p.rect_filled(rect, 8, Color32::from_rgba_unmultiplied(9, 17, 34, 222));
    p.rect_stroke(
        rect,
        8,
        Stroke::new(1.0_f32, Color32::from_white_alpha(55)),
        egui::StrokeKind::Inside,
    );
}

pub(super) fn play_overlay(p: &egui::Painter, image: Rect, radius: f32) {
    p.circle(
        image.center(),
        radius,
        Color32::from_rgba_unmultiplied(11, 23, 42, 212),
        Stroke::new(1.3_f32, Color32::from_white_alpha(183)),
    );
    theme::icon(
        p,
        Icon::Play,
        Rect::from_center_size(image.center() + vec2(1.0, 0.0), Vec2::splat(radius * 0.85)),
        TEXT,
    );
}

fn card_button(
    ui: &egui::Ui,
    rect: Rect,
    icon: Icon,
    hint: &str,
    color: Color32,
) -> egui::Response {
    let response = ui
        .interact(rect, ui.id().with(hint), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint);
    let highlighted = response.hovered() || response.has_focus();
    if highlighted {
        theme::glass(ui, rect, 9, false, true);
    }
    theme::icon(
        ui.painter(),
        icon,
        rect.shrink(8.0),
        if highlighted { TEXT } else { color },
    );
    response
}
