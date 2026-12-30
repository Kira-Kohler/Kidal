use super::*;
use crate::library::favorites::Catalog;
use std::collections::BTreeSet;
use std::path::Path;

#[derive(Default)]
pub(super) struct Favorites {
    pub session: Arc<()>,
    catalog: Option<Catalog>,
    scanned: bool,
    catalog_error: Option<String>,
    changed: bool,
    full: bool,
    requested: Option<Instant>,
    imported: HashSet<PathBuf>,
    linked: HashSet<String>,
}

impl Favorites {
    pub(super) fn request_index(&mut self, current: &[RemoteClip]) -> Option<BTreeSet<String>> {
        self.requested = Some(Instant::now());
        self.changed = false;
        if std::mem::take(&mut self.full) {
            return None;
        }
        let mut ids = self.catalog.as_ref()?.remote.clone();
        ids.extend(current.iter().map(|clip| clip.id.clone()));
        (!ids.is_empty()).then_some(ids)
    }
}

impl Online {
    pub(in crate::app) fn accept_favorite_catalog(
        &mut self,
        result: Result<Option<Catalog>, String>,
    ) {
        let favorites = &mut self.favorites;
        favorites.scanned = true;
        match result {
            Ok(catalog) => {
                favorites.changed |= favorites.catalog.as_ref().map(|c| &c.remote)
                    != catalog.as_ref().map(|c| &c.remote);
                favorites.catalog = catalog;
                favorites.catalog_error = None;
            }
            Err(error) => favorites.catalog_error = Some(error),
        }
    }

    pub(in crate::app) fn sync_favorites(&mut self, ctx: &egui::Context, full: bool) {
        if full {
            self.favorites.full = true
        }
        if self.api.is_none() || !self.favorites.scanned || self.favorites_loading() {
            return;
        }
        let stale = self
            .favorites
            .requested
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(600));
        if self.favorites.changed || self.favorites.full || stale {
            self.load(Source::Favorites, false, ctx);
        }
    }

    pub(in crate::app) fn favorites_loading(&self) -> bool {
        self.connecting
            || self
                .collections
                .get(&Source::Favorites)
                .is_some_and(|c| c.loading)
    }

    pub(in crate::app) fn favorites_problem(&self) -> Option<&str> {
        self.connection_problem
            .as_deref()
            .or_else(|| self.collections.get(&Source::Favorites)?.problem.as_deref())
            .or(self.favorites.catalog_error.as_deref())
    }

    pub(in crate::app) fn favorite_clips(&self) -> &[RemoteClip] {
        self.collections
            .get(&Source::Favorites)
            .map_or(&[], |c| c.clips.as_slice())
    }

    pub(in crate::app) fn favorite_has_local_copy(&self, id: &str) -> bool {
        self.favorites.linked.contains(id)
    }
}

impl MedalApp {
    pub(in crate::app) fn update_favorite_flags(&mut self) {
        let manual = self
            .config
            .favorites
            .iter()
            .map(|p| library::comparable_path(p))
            .collect::<HashSet<_>>();
        let hidden = self
            .auth
            .user
            .as_ref()
            .and_then(|u| self.config.hidden_medal_favorites.get(&u.id));
        let state = &mut self.online.favorites;
        state.linked.clear();
        state.imported.clear();
        if let Some(catalog) = &state.catalog {
            state.imported.clone_from(&catalog.local);
            if let Some(collection) = self.online.collections.get(&Source::Favorites) {
                for clip in &collection.clips {
                    if let Some(path) = catalog.links.get(&clip.id) {
                        state.imported.insert(path.clone());
                    }
                }
            }
        }
        let mut available = HashSet::new();
        for clip in &mut self.clips {
            let path = library::comparable_path(&clip.path);
            clip.favorite = manual.contains(&path)
                || (state.imported.contains(&path)
                    && !hidden.is_some_and(|set| set.contains(&path)));
            if state.imported.contains(&path) {
                available.insert(path);
            }
        }
        if let Some(catalog) = &state.catalog {
            state.linked.extend(
                catalog
                    .links
                    .iter()
                    .filter(|(_, path)| available.contains(*path))
                    .map(|(id, _)| id.clone()),
            );
        }
        self.filter_dirty = true;
    }

    pub(in crate::app) fn change_local_favorite(&mut self, path: &Path) {
        let key = library::comparable_path(path);
        let starred = self
            .clips
            .iter()
            .any(|clip| clip.path == path && clip.favorite);
        if self.online.favorites.imported.contains(&key)
            && let Some(user) = &self.auth.user
        {
            let hidden = self
                .config
                .hidden_medal_favorites
                .entry(user.id.clone())
                .or_default();
            if starred {
                hidden.insert(key.clone());
            } else {
                hidden.remove(&key);
            }
        }
        if starred {
            self.config
                .favorites
                .retain(|p| library::comparable_path(p) != key);
        } else {
            self.config.toggle_favorite(path);
        }
        self.update_favorite_flags();
    }

    pub(in crate::app) fn medal_favorite_card(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        index: usize,
        size: Vec2,
    ) {
        let Some(clip) = self.online.favorite_clips().get(index).cloned() else {
            return;
        };
        let (card, _) = ui.allocate_exact_size(size, Sense::hover());
        if !ui.is_rect_visible(card) {
            return;
        }
        self.online_card(ui, ctx, &clip, card, true);
        let badge = Rect::from_min_size(card.right_top() + vec2(-98., 9.), vec2(88., 28.));
        ui.painter()
            .rect_filled(badge, 9, Color32::from_black_alpha(205));
        theme::icon(
            ui.painter(),
            Icon::Starred,
            Rect::from_center_size(badge.left_center() + vec2(17., 0.), Vec2::splat(14.)),
            theme::accent(),
        );
        ui.painter().text(
            badge.left_center() + vec2(32., 0.),
            Align2::LEFT_CENTER,
            "Medal",
            theme::bold(13.),
            TEXT,
        );
    }
}
