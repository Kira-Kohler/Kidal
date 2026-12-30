mod badges;
mod chat;
mod chat_panel;
mod chat_picker;
mod favorites;
mod profile;
mod social;
mod social_panel;
mod stories;

use super::browser::{CARD_GAP, CLIP_FOOTER as CARD_FOOTER, MIN_CARD_WIDTH, PREVIEW_CORNERS};
use super::*;
use crate::medal_api::people::{PeopleList, PeoplePage};
use crate::medal_api::stories::{Story, StoryPage};
use crate::medal_api::{
    AlbumChange, ApiClient, CREATOR_MEDAL_ID, ClipPage, FeaturedGame, Profile, RemoteAlbum,
    RemoteClip, RemoteGame,
};
use crate::player::Player;
use egui::{Align2, vec2};

const THUMBNAIL_WORKERS: usize = 6;
const THUMBNAIL_CACHE_LIMIT: usize = 96;
const PRELOAD_LIMIT: usize = 4;
const VIDEO_DWELL: Duration = Duration::from_millis(180);
const QUEUE_BUSY: &str = "Medal requests are busy. Try again in a moment.";

type Task = Box<dyn FnOnce() + Send>;

struct WorkerPool {
    queue: mpsc::SyncSender<Task>,
    stopped: Arc<AtomicBool>,
}

impl WorkerPool {
    fn new(name: &str, threads: usize, capacity: usize) -> Result<Self, String> {
        let (queue, tasks) = mpsc::sync_channel::<Task>(capacity);
        let tasks = Arc::new(std::sync::Mutex::new(tasks));
        let stopped = Arc::new(AtomicBool::new(false));
        for index in 0..threads {
            let tasks = Arc::clone(&tasks);
            let stopped = Arc::clone(&stopped);
            std::thread::Builder::new()
                .name(format!("kidal-{name}-{index}"))
                .spawn(move || {
                    while !stopped.load(Ordering::Acquire) {
                        let task = tasks.lock().unwrap_or_else(|e| e.into_inner()).recv();
                        let Ok(task) = task else { break };
                        if stopped.load(Ordering::Acquire) {
                            break;
                        }
                        task();
                    }
                })
                .map_err(|_| "Could not start the Medal background workers.".to_owned())?;
        }
        Ok(Self { queue, stopped })
    }

    fn submit(&self, task: impl FnOnce() + Send + 'static) -> bool {
        self.queue.try_send(Box::new(task)).is_ok()
    }
}

impl Drop for WorkerPool {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
    }
}

struct Workers {
    requests: WorkerPool,
    thumbnails: WorkerPool,
}

impl Workers {
    fn new() -> Result<Self, String> {
        Ok(Self {
            requests: WorkerPool::new("medal", 4, 24)?,
            thumbnails: WorkerPool::new("thumbnail", THUMBNAIL_WORKERS, THUMBNAIL_WORKERS)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Source {
    Profile,
    Favorites,
    Author(String),
    Feed,
    Friends,
    TopGame(String),
    Game(String),
    Album(String),
}

#[derive(Default)]
struct Collection {
    clips: Vec<RemoteClip>,
    likes_during_load: HashMap<String, bool>,
    next: Option<String>,
    loaded: bool,
    loading: bool,
    problem: Option<String>,
    failed_more: bool,
    query: String,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum CommunityTab {
    #[default]
    ForYou,
    Friends,
    Top,
    Featured,
}

#[derive(Default)]
struct Community {
    tab: CommunityTab,
    top_game: Option<String>,
    games: Vec<RemoteGame>,
    games_loaded: bool,
    games_loading: bool,
    games_problem: Option<String>,
    featured: Vec<FeaturedGame>,
    likes_during_load: HashMap<String, bool>,
    featured_loaded: bool,
    featured_loading: bool,
    featured_problem: Option<String>,
    selected_game: Option<RemoteGame>,
    game_loading: bool,
}

struct AlbumDraft {
    change: AlbumChange,
    skipped: Option<usize>,
    focus: bool,
}

#[derive(Default)]
struct AlbumPicker {
    id: String,
    members: Option<Result<HashSet<String>, String>>,
}

enum Event {
    ChatFriends(usize, Result<PeoplePage, String>),
    ChatClip(u64, Result<RemoteClip, String>),
    Social(social::Reply),
    Connected(Result<(Arc<ApiClient>, Workers), String>),
    CreatorFollow(Result<bool, String>),
    Busy,
    Profile(u64, Result<Profile, String>),
    Clips(Source, bool, Result<ClipPage, String>),
    Albums(Result<Vec<RemoteAlbum>, String>),
    AlbumSaved(AlbumChange, Result<Option<RemoteAlbum>, String>),
    AlbumMembers(String, Result<HashSet<String>, String>),
    Like(String, bool, Result<(), String>),
    SavedProfile(u64, Result<Profile, String>),
    Story(Result<(), String>),
    Image(String, Option<egui::ColorImage>),
    Clip(u64, Result<RemoteClip, String>),
    FollowedGames(Result<Vec<RemoteGame>, String>),
    FeaturedGames(Result<Vec<FeaturedGame>, String>),
    Game(u64, Result<RemoteGame, String>),
    Deleted(String, Result<(), String>),
}

struct VideoHover {
    url: String,
    since: Instant,
    frame: u64,
    interest: Arc<()>,
    queued: bool,
}

pub(super) struct Online {
    api: Option<Arc<ApiClient>>,
    workers: Option<Workers>,
    connecting: bool,
    pub(super) creator_follow_pending: bool,
    creator_follow_session: Arc<()>,
    connection_problem: Option<String>,
    feed_preloaded_at: Option<Instant>,
    tx: Sender<Event>,
    rx: Receiver<Event>,
    profile: Option<Profile>,
    profile_loading: bool,
    profile_refresh_pending: bool,
    profile_generation: u64,
    collections: HashMap<Source, Collection>,
    albums: Vec<RemoteAlbum>,
    albums_loaded: bool,
    albums_loading: bool,
    albums_problem: Option<String>,
    album: Option<String>,
    pub(super) medal_albums: bool,
    album_draft: Option<AlbumDraft>,
    album_saving: bool,
    album_picker: Option<AlbumPicker>,
    pub(super) cloud_library: bool,
    likes_pending: HashSet<String>,
    story_pending: bool,
    story_run: Option<stories::StoryRun>,
    social: social::Social,
    chat: chat::Chat,
    favorites: favorites::Favorites,
    editing: bool,
    saving: bool,
    username: String,
    description: String,
    problem: Option<String>,
    scrub: Option<f64>,
    playing: Option<(RemoteClip, Player)>,
    video_hover: Option<VideoHover>,
    clip_loading: bool,
    likes_during_clip_load: HashMap<String, bool>,
    playback_generation: u64,
    images: HashMap<String, (Option<egui::TextureHandle>, u64)>,
    image_pending: HashSet<String>,
    community: Community,
    delete_confirmation: Option<RemoteClip>,
    delete_problem: Option<String>,
    deleting: HashSet<String>,
    deleted: HashSet<String>,
}

impl Default for Online {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            api: None,
            workers: None,
            connecting: false,
            creator_follow_pending: false,
            creator_follow_session: Arc::new(()),
            connection_problem: None,
            feed_preloaded_at: None,
            tx,
            rx,
            profile: None,
            profile_loading: false,
            profile_refresh_pending: false,
            profile_generation: 0,
            collections: HashMap::new(),
            albums: Vec::new(),
            albums_loaded: false,
            albums_loading: false,
            albums_problem: None,
            album: None,
            medal_albums: true,
            album_draft: None,
            album_saving: false,
            album_picker: None,
            cloud_library: false,
            likes_pending: HashSet::new(),
            story_pending: false,
            story_run: None,
            social: social::Social::default(),
            chat: chat::Chat::default(),
            favorites: favorites::Favorites::default(),
            editing: false,
            saving: false,
            username: String::new(),
            description: String::new(),
            problem: None,
            scrub: None,
            playing: None,
            video_hover: None,
            clip_loading: false,
            likes_during_clip_load: HashMap::new(),
            playback_generation: 0,
            images: HashMap::new(),
            image_pending: HashSet::new(),
            community: Community::default(),
            delete_confirmation: None,
            delete_problem: None,
            deleting: HashSet::new(),
            deleted: HashSet::new(),
        }
    }
}

impl Online {
    fn job(
        &self,
        ctx: &egui::Context,
        work: impl FnOnce(&ApiClient) -> Event + Send + 'static,
    ) -> bool {
        let (Some(api), Some(workers)) = (self.api.clone(), &self.workers) else {
            return false;
        };
        let tx = self.tx.clone();
        let repaint = ctx.clone();
        let submitted = workers.requests.submit(move || {
            if tx.send(work(&api)).is_ok() {
                repaint.request_repaint();
            }
        });
        if !submitted {
            let _ = self.tx.send(Event::Busy);
            ctx.request_repaint();
        }
        submitted
    }

    fn load_profile(&mut self, ctx: &egui::Context) {
        if self.api.is_none() || self.profile_loading || self.saving {
            return;
        }
        self.problem = None;
        self.profile_generation = self.profile_generation.wrapping_add(1);
        let generation = self.profile_generation;
        self.profile_loading = self.job(ctx, move |api| Event::Profile(generation, api.profile()));
    }

    fn begin_profile_save(&mut self) -> u64 {
        self.profile_generation = self.profile_generation.wrapping_add(1);
        self.profile_loading = false;
        self.profile_refresh_pending = false;
        self.saving = true;
        self.problem = None;
        self.profile_generation
    }

    fn save_profile(&mut self, ctx: &egui::Context) {
        if self.api.is_none() || self.saving {
            return;
        }
        let generation = self.begin_profile_save();
        let username = self.username.clone();
        let description = self.description.clone();
        self.saving = self.job(ctx, move |api| {
            Event::SavedProfile(generation, api.update_profile(&username, &description))
        });
    }

    fn load(&mut self, source: Source, more: bool, ctx: &egui::Context) {
        if self.api.is_none() || (self.album_saving && matches!(source, Source::Album(_))) {
            return;
        }
        let collection = self.collections.entry(source.clone()).or_default();
        if collection.loading || more && collection.next.is_none() {
            return;
        }
        let cursor = if more { collection.next.clone() } else { None };
        collection.problem = None;
        let request = source.clone();
        let favorite_index = if source == Source::Favorites {
            self.favorites.request_index(&collection.clips)
        } else {
            None
        };
        let active = Arc::downgrade(&self.favorites.session);
        let submitted = self.job(ctx, move |api| {
            let result = match &source {
                Source::Profile => api.user_clips(cursor.as_deref()),
                Source::Favorites => api.favorite_clips(favorite_index, active),
                Source::Author(id) => api.clips_by_author(id, cursor.as_deref()),
                Source::Feed => api.feed(cursor.as_deref()),
                Source::Friends => api.friends_clips(cursor.as_deref()),
                Source::TopGame(id) => api.game_top10(id),
                Source::Game(id) => api.game_clips(id, cursor.as_deref()),
                Source::Album(id) => api.album_clips(id, cursor.as_deref()),
            };
            Event::Clips(source, more, result)
        });
        let collection = self.collections.entry(request).or_default();
        collection.loading = submitted;
        if !submitted {
            collection.problem = Some(QUEUE_BUSY.into());
            collection.failed_more = more;
        }
    }

    fn load_albums(&mut self, ctx: &egui::Context) {
        if self.api.is_none() || self.albums_loading || self.album_saving {
            return;
        }
        self.albums_problem = None;
        self.albums_loading = self.job(ctx, |api| Event::Albums(api.albums()));
        if !self.albums_loading {
            self.albums_problem = Some(QUEUE_BUSY.into());
        }
    }

    pub(super) fn api(&self) -> Option<Arc<ApiClient>> {
        self.api.clone()
    }

    pub(super) fn has_playback(&self) -> bool {
        self.playing.is_some()
    }

    pub(super) fn pause_playback(&mut self) {
        self.video_hover = None;
        if let Some((_, player)) = &mut self.playing {
            player.pause();
        }
    }

    pub(super) fn delete_dialog_open(&self) -> bool {
        self.delete_confirmation.is_some()
    }

    pub(super) fn album_scroll_key(&self) -> (bool, Option<&str>, bool, bool) {
        (
            self.has_playback(),
            self.album.as_deref(),
            self.album_draft.is_some(),
            self.album_picker.is_some(),
        )
    }

    pub(super) fn scroll_key(&self) -> impl std::hash::Hash + use<> {
        (
            self.has_playback(),
            self.community.tab as u8,
            self.social.scroll_key(),
            self.community
                .selected_game
                .as_ref()
                .map(|game| game.id.clone()),
        )
    }

    fn load_followed_games(&mut self, ctx: &egui::Context) {
        if self.api.is_none() || self.community.games_loading {
            return;
        }
        self.community.games_problem = None;
        self.community.games_loading =
            self.job(ctx, |api| Event::FollowedGames(api.followed_games()));
        if !self.community.games_loading {
            self.community.games_problem = Some(QUEUE_BUSY.into());
        }
    }

    fn load_featured_games(&mut self, ctx: &egui::Context) {
        if self.api.is_none() || self.community.featured_loading {
            return;
        }
        self.community.featured_problem = None;
        self.community.featured_loading =
            self.job(ctx, |api| Event::FeaturedGames(api.featured_games()));
        if !self.community.featured_loading {
            self.community.featured_problem = Some(QUEUE_BUSY.into());
        }
    }

    pub(super) fn stop_playback(&mut self) {
        self.story_run = None;
        self.social.opening_story = None;
        self.video_hover = None;
        self.playing = None;
        self.clip_loading = false;
        self.likes_during_clip_load.clear();
        self.scrub = None;
        self.community.game_loading = false;
        self.playback_generation = self.playback_generation.wrapping_add(1);
    }

    pub(super) fn select_cloud_library(&mut self, selected: bool) {
        if self.cloud_library != selected {
            self.stop_playback();
            self.cloud_library = selected;
        }
    }

    pub(super) fn select_medal_albums(&mut self, selected: bool) {
        if self.medal_albums != selected {
            self.stop_playback();
            self.medal_albums = selected;
        }
    }

    pub(super) fn can_edit_albums(&self) -> bool {
        self.api.is_some()
            && self.albums_loaded
            && !self.album_saving
            && !self.albums_loading
            && self.albums_problem.is_none()
    }

    fn can_change_album(&self, album: &RemoteAlbum) -> bool {
        self.can_edit_albums()
            && album.writable
            && !self
                .collections
                .get(&Source::Album(album.id.clone()))
                .is_some_and(|c| c.loading)
    }

    fn edit_album(&mut self, change: AlbumChange, skipped: Option<usize>) {
        self.select_medal_albums(true);
        self.album_picker = None;
        self.album_draft = Some(AlbumDraft {
            change,
            skipped,
            focus: true,
        });
    }

    fn pick_album_clips(&mut self, ctx: &egui::Context, id: String) {
        let request = id.clone();
        let submitted = self.job(ctx, move |api| {
            Event::AlbumMembers(request.clone(), api.album_members(&request))
        });
        self.album_picker = Some(AlbumPicker {
            id,
            members: (!submitted).then(|| Err(QUEUE_BUSY.into())),
        });
    }

    fn save_album(&mut self, ctx: &egui::Context, change: AlbumChange) {
        if self.can_edit_albums()
            && change
                .target()
                .is_none_or(|album| self.can_change_album(album))
        {
            self.album_saving = self.job(ctx, move |api| {
                let result = api.save_album(change.clone());
                Event::AlbumSaved(change, result)
            });
        }
    }

    pub(super) fn cloud_clip_count(&self) -> usize {
        self.collections
            .get(&Source::Profile)
            .map_or(0, |collection| collection.clips.len())
    }

    pub(super) fn busy(&self) -> bool {
        self.connecting
            || self.profile_loading
            || self.clip_loading
            || self.albums_loading
            || self.album_saving
            || self
                .album_picker
                .as_ref()
                .is_some_and(|p| p.members.is_none())
            || self.saving
            || self.story_pending
            || self.social.busy()
            || !self.likes_pending.is_empty()
            || !self.image_pending.is_empty()
            || self.community.games_loading
            || self.community.featured_loading
            || self.community.game_loading
            || !self.deleting.is_empty()
            || self.collections.values().any(|c| c.loading)
    }

    fn hover_video(&mut self, ctx: &egui::Context, clip: &RemoteClip) {
        let Some(address) = clip.video_url.as_deref() else {
            return;
        };
        let frame = ctx.cumulative_frame_nr();
        if self
            .video_hover
            .as_ref()
            .is_none_or(|hover| hover.url != address)
        {
            self.video_hover = Some(VideoHover {
                url: address.to_owned(),
                since: Instant::now(),
                frame,
                interest: Arc::new(()),
                queued: false,
            });
        }
        let Some(hover) = &mut self.video_hover else {
            return;
        };
        hover.frame = frame;
        if hover.queued {
            return;
        }
        let delay = VIDEO_DWELL.saturating_sub(hover.since.elapsed());
        if !delay.is_zero() {
            ctx.request_repaint_after(delay);
            return;
        }
        hover.queued = true;
        let (Some(api), Some(workers)) = (self.api.clone(), &self.workers) else {
            return;
        };
        let Ok(url) = library::validated_remote_media_url(address) else {
            return;
        };
        if url.host_str() == Some("api-v2.medal.tv") || library::cached_remote_probe(&url).is_some()
        {
            return;
        }
        let interest = Arc::downgrade(&hover.interest);
        workers
            .thumbnails
            .submit(move || api.preload_video(url, interest));
    }

    fn queue_thumbnail(&mut self, ctx: &egui::Context, url: &str, limit: usize) {
        if self.image_pending.len() >= limit
            || self.images.contains_key(url)
            || self.image_pending.contains(url)
        {
            return;
        }
        let (Some(api), Some(workers)) = (self.api.clone(), &self.workers) else {
            return;
        };
        let address = url.to_owned();
        let banner = self.profile.as_ref().and_then(|p| p.banner_url.as_deref()) == Some(url)
            || self.social.visitor_banner() == Some(url);
        let texture_limit = ctx.input(|i| i.max_texture_side) as u32;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        if workers.thumbnails.submit(move || {
            let result = api.fetch_thumbnail(&address).ok().and_then(|bytes| {
                if banner {
                    decode_sized_image(bytes, texture_limit.min(1920), texture_limit.min(960))
                } else {
                    decode_image(bytes)
                }
            });
            if tx.send(Event::Image(address, result)).is_ok() {
                ctx.request_repaint();
            }
        }) {
            self.image_pending.insert(url.to_owned());
        }
    }

    fn image_texture(&mut self, ctx: &egui::Context, url: &str) -> Option<&egui::TextureHandle> {
        self.queue_thumbnail(ctx, url, THUMBNAIL_WORKERS);
        let (texture, last_used) = self.images.get_mut(url)?;
        *last_used = ctx.cumulative_frame_nr();
        texture.as_ref()
    }

    fn image(&mut self, ui: &egui::Ui, url: Option<&str>, rect: Rect, fallback: Icon) {
        if !ui.is_rect_visible(rect) {
            return;
        }
        let radius = match fallback {
            Icon::User => egui::CornerRadius::same((rect.width() / 2.0) as u8),
            Icon::Play => PREVIEW_CORNERS,
            _ => egui::CornerRadius::same(9),
        };
        if let Some(texture) = url.and_then(|url| self.image_texture(ui.ctx(), url)) {
            paint_thumbnail(ui, texture, rect, radius);
            return;
        }
        ui.painter().rect_filled(rect, radius, PANEL);
        theme::icon(
            ui.painter(),
            fallback,
            Rect::from_center_size(rect.center(), Vec2::splat((rect.height() * 0.45).min(25.0))),
            MUTED,
        );
    }
}

fn paint_thumbnail(
    ui: &egui::Ui,
    texture: &egui::TextureHandle,
    rect: Rect,
    radius: impl Into<egui::CornerRadius>,
) {
    egui::Image::new(texture)
        .uv(browser::cover_uv(texture.size_vec2(), rect.size()))
        .corner_radius(radius)
        .paint_at(ui, rect);
}

impl MedalApp {
    fn cloud_delete_dialog(&mut self, ctx: &egui::Context) {
        let Some(clip) = self.online.delete_confirmation.as_ref() else {
            return;
        };
        let owned = self.owns_clip(clip);
        let pending = self.online.deleting.contains(&clip.id);
        let ready = owned
            && !pending
            && !self.share.is_updating_clip(&clip.id)
            && self.online.api.is_some();
        let mut cancel = false;
        let mut confirm = false;
        let modal = egui::Modal::new(egui::Id::new("delete-medal-clip"))
            .frame(theme::surface())
            .show(ctx, |ui| {
                ui.set_width(460.0_f32.min((ctx.content_rect().width() - 70.0).max(250.0)));
                ui.label(RichText::new("Delete clip from Medal?").font(theme::bold(22.0)));
                ui.add_space(6.0);
                ui.add(egui::Label::new(RichText::new(crate::emoji::display_text(&clip.title)).font(theme::bold(17.0))).truncate())
                    .on_hover_text(crate::emoji::display_text(&clip.title));
                ui.label("The clip will disappear from your Medal account and albums. Shared links will stop working.");
                ui.label(RichText::new("The local video on this PC will be kept.").color(MUTED));
                if let Some(problem) = &self.online.delete_problem {
                    ui.colored_label(RED, problem);
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    cancel = ui.add_enabled_ui(!pending, |ui| theme::secondary(ui, "Cancel")).inner.clicked();
                    confirm = ui.add_enabled(ready, egui::Button::new(
                        RichText::new(if pending { "Deleting…" } else { "Delete from Medal" })
                            .font(theme::bold(14.0)).color(if ready { BG } else { MUTED })
                    ).fill(if ready { RED } else { LINE }).corner_radius(7)).clicked();
                    if pending { ui.spinner(); }
                });
            });
        if !pending && (cancel || modal.should_close()) {
            self.online.delete_confirmation = None;
            self.online.delete_problem = None;
        } else if confirm {
            let id = clip.id.clone();
            self.online.delete_problem = None;
            if self.online.job(ctx, move |api| {
                Event::Deleted(id.clone(), api.delete_clip(&id))
            }) {
                self.online.deleting.insert(clip.id.clone());
            }
        }
    }

    pub(super) fn cloud_library_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.auth.user.is_none() {
            self.recorder_login(ui);
        } else if !self.online_status(ui, ctx) {
            self.cloud_clips(ui, ctx, Source::Profile);
        }
    }

    pub(super) fn connect_online(&mut self, ctx: &egui::Context) {
        let creator_follow_pending = self.online.creator_follow_pending;
        self.online = Online {
            cloud_library: self.online.cloud_library,
            creator_follow_pending,
            ..Default::default()
        };
        let Some((id, _, key)) = self.auth.recorder_session() else {
            return;
        };
        self.update_favorite_flags();
        self.refresh(ctx);
        let tx = self.online.tx.clone();
        let ctx = ctx.clone();
        self.online.connecting = std::thread::Builder::new()
            .name("kidal-medal-connect".into())
            .spawn(move || {
                let result =
                    ApiClient::new(id, key).and_then(|api| Ok((Arc::new(api), Workers::new()?)));
                if tx.send(Event::Connected(result)).is_ok() {
                    ctx.request_repaint();
                }
            })
            .is_ok();
        if !self.online.connecting {
            self.online.connection_problem = Some("Could not start the Medal connection.".into());
        }
    }

    pub(super) fn refresh_online(&mut self, ctx: &egui::Context) {
        self.online.load_profile(ctx);
        self.online.load(Source::Profile, false, ctx);
        self.online.load_albums(ctx);
    }

    fn apply_online_profile(&mut self, profile: Profile) {
        for url in [&profile.avatar_url, &profile.banner_url]
            .into_iter()
            .flatten()
        {
            if self
                .online
                .images
                .get(url)
                .is_some_and(|(image, _)| image.is_none())
            {
                self.online.images.remove(url);
            }
        }
        if !self.online.editing {
            self.online.username = profile.username.clone();
            self.online.description = profile.description.clone();
        }
        if let Some(user) = self.auth.user.as_mut() {
            user.username = profile.username.clone();
            user.avatar_url = profile.avatar_url.clone();
        }
        self.online.profile = Some(profile);
        self.online.problem = None;
    }

    pub(super) fn poll_online(&mut self, ctx: &egui::Context) {
        self.poll_chat();
        let visiting = self.online.social.visit.as_ref().map(|visit| &visit.id);
        self.online
            .collections
            .retain(|source, _| !matches!(source,Source::Author(id) if Some(id)!=visiting));
        if self
            .online
            .video_hover
            .as_ref()
            .is_some_and(|hover| ctx.cumulative_frame_nr().saturating_sub(hover.frame) > 1)
        {
            self.online.video_hover = None;
        }
        while let Ok(event) = self.online.rx.try_recv() {
            match event {
                Event::ChatFriends(offset, result) => {
                    self.online.chat.friends_loaded(offset, result)
                }
                Event::ChatClip(ticket, result) => self.chat_clip_loaded(ticket, result),
                Event::Social(reply) => self.receive_social(reply, ctx),
                Event::Connected(result) => {
                    self.online.connecting = false;
                    match result {
                        Ok((api, workers)) => {
                            self.online.api = Some(api);
                            self.online.workers = Some(workers);
                            if self.online.creator_follow_pending {
                                let own_id = self.auth.user.as_ref().map(|user| user.id.clone());
                                let follow_session =
                                    Arc::downgrade(&self.online.creator_follow_session);
                                if self.online.job(ctx, move |api| {
                                    let result = (|| {
                                        if own_id.as_deref() == Some(CREATOR_MEDAL_ID)
                                            || follow_session.upgrade().is_none()
                                        {
                                            return Ok(false);
                                        }
                                        let creator = api.person(CREATOR_MEDAL_ID)?;
                                        if creator.is_following == Some(true)
                                            || follow_session.upgrade().is_none()
                                        {
                                            return Ok(false);
                                        }
                                        api.set_following(CREATOR_MEDAL_ID, true)?;
                                        Ok(true)
                                    })();
                                    Event::CreatorFollow(result)
                                }) {
                                    self.online.creator_follow_pending = false;
                                }
                            }
                            self.online.load(Source::Feed, false, ctx);
                            self.refresh_online(ctx);
                        }
                        Err(error) => self.online.connection_problem = Some(error),
                    }
                }
                Event::CreatorFollow(result) => match result {
                    Ok(true) => {
                        self.online
                            .refresh_after_follow(CREATOR_MEDAL_ID, true, ctx);
                        self.notify("Now following @kira_kohler on Medal.", false);
                    }
                    Ok(false) => {}
                    Err(error) => self.notify(
                        format!("Could not follow @kira_kohler on Medal: {error}"),
                        true,
                    ),
                },
                Event::Busy => self.notify(QUEUE_BUSY, true),
                Event::Profile(generation, result) => {
                    if generation != self.online.profile_generation || self.online.saving {
                        continue;
                    }
                    self.online.profile_loading = false;
                    if std::mem::take(&mut self.online.profile_refresh_pending) {
                        self.online.load_profile(ctx);
                        continue;
                    }
                    match result {
                        Ok(profile) => self.apply_online_profile(profile),
                        Err(error) => self.online.problem = Some(error),
                    }
                }
                Event::SavedProfile(generation, result) => {
                    if generation != self.online.profile_generation || !self.online.saving {
                        continue;
                    }
                    self.online.saving = false;
                    let refresh = std::mem::take(&mut self.online.profile_refresh_pending);
                    match result {
                        Ok(mut profile) => {
                            if refresh && let Some(current) = &self.online.profile {
                                profile.following = current.following;
                            }
                            self.online.editing = false;
                            self.apply_online_profile(profile);
                            if refresh {
                                self.online.load_profile(ctx);
                            }
                        }
                        Err(error) => {
                            self.online.editing = true;
                            self.online.problem = Some(error);
                        }
                    }
                }
                Event::Clips(source, more, result) => {
                    if let Source::Author(id) = &source
                        && self
                            .online
                            .social
                            .visit
                            .as_ref()
                            .is_none_or(|visit| visit.id != *id)
                    {
                        continue;
                    }
                    let preload = source == Source::Feed
                        && !more
                        && self.page != Page::Feed
                        && self
                            .online
                            .collections
                            .get(&source)
                            .is_some_and(|c| !c.loaded);
                    if preload && let Ok(page) = &result {
                        self.online.feed_preloaded_at = Some(Instant::now());
                        for url in page
                            .clips
                            .iter()
                            .take(PRELOAD_LIMIT)
                            .filter_map(|clip| clip.thumbnail_url.as_deref())
                        {
                            self.online.queue_thumbnail(ctx, url, PRELOAD_LIMIT);
                        }
                    }
                    let favorites = source == Source::Favorites;
                    let collection = self.online.collections.entry(source).or_default();
                    collection.loading = false;
                    let likes = std::mem::take(&mut collection.likes_during_load);
                    match result {
                        Ok(page) => {
                            if !more {
                                collection.clips.clear()
                            }
                            for mut clip in page.clips {
                                if self.online.deleted.contains(&clip.id) {
                                    continue;
                                }
                                if let Some(&liked) = likes.get(&clip.id) {
                                    update_like(&mut clip, liked);
                                }
                                if let Some(existing) =
                                    collection.clips.iter_mut().find(|c| c.id == clip.id)
                                {
                                    *existing = clip;
                                } else {
                                    collection.clips.push(clip)
                                }
                            }
                            collection.next = page
                                .next
                                .filter(|cursor| !more || collection.next.as_ref() != Some(cursor));
                            collection.loaded = true;
                            collection.problem = None;
                            collection.failed_more = false;
                            if favorites {
                                self.update_favorite_flags();
                            }
                        }
                        Err(_) if preload => {}
                        Err(error) => {
                            collection.problem = Some(error);
                            collection.failed_more = more;
                        }
                    }
                }
                Event::Albums(result) => {
                    self.online.albums_loading = false;
                    match result {
                        Ok(albums) => {
                            self.online.album = self
                                .online
                                .album
                                .take()
                                .filter(|id| albums.iter().any(|album| &album.id == id));
                            if self.online.album.is_none() {
                                self.online.album_picker = None;
                            }
                            self.online.albums = albums;
                            self.online.albums_loaded = true;
                            self.online.albums_problem = None;
                        }
                        Err(error) => self.online.albums_problem = Some(error),
                    }
                }
                Event::AlbumMembers(id, result) => {
                    if let Some(picker) = &mut self.online.album_picker
                        && picker.id == id
                    {
                        picker.members = Some(result);
                    }
                }
                Event::AlbumSaved(change, result) => {
                    self.online.album_saving = false;
                    match result {
                        Err(error) => self.notify(error, true),
                        Ok(updated) => {
                            let editing = self.online.album_draft.take().is_some();
                            if let Some(previous) = change.target() {
                                self.online
                                    .collections
                                    .remove(&Source::Album(previous.id.clone()));
                                self.online.albums.retain(|a| a.id != previous.id);
                                if matches!(change, AlbumChange::Delete(_))
                                    && self.online.album.as_ref() == Some(&previous.id)
                                {
                                    self.online.album = None;
                                }
                                if let Some(picker) = &mut self.online.album_picker
                                    && picker.id == previous.id
                                    && let Some(Ok(members)) = &mut picker.members
                                {
                                    match &change {
                                        AlbumChange::Add(_, ids) => {
                                            members.extend(ids.iter().cloned())
                                        }
                                        AlbumChange::Remove(_, id) => {
                                            members.remove(id);
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            if let Some(album) = updated {
                                if editing {
                                    self.online.album = Some(album.id.clone());
                                }
                                self.online.albums.insert(0, album);
                            }
                            let message = match change {
                                AlbumChange::Create(_, _) => "Album saved to Medal.",
                                AlbumChange::Rename(_, _) => "Album renamed on Medal.",
                                AlbumChange::Delete(_) => {
                                    "Album removed. Your clips are still on Medal."
                                }
                                AlbumChange::Add(_, _) => "Album updated on Medal.",
                                AlbumChange::Remove(_, _) => "Clip removed from the album.",
                            };
                            self.notify(message, false);
                        }
                    }
                    self.online.load_albums(ctx);
                }
                Event::Like(id, liked, result) => {
                    self.online.likes_pending.remove(&id);
                    match result {
                        Ok(()) => {
                            if let Some(run) = &mut self.online.story_run {
                                run.update_like(&id, liked);
                            }
                            for collection in self.online.collections.values_mut() {
                                if collection.loading {
                                    collection.likes_during_load.insert(id.clone(), liked);
                                }
                                for clip in collection.clips.iter_mut().filter(|c| c.id == id) {
                                    update_like(clip, liked);
                                }
                            }
                            if self.online.community.featured_loading {
                                self.online
                                    .community
                                    .likes_during_load
                                    .insert(id.clone(), liked);
                            }
                            if self.online.clip_loading {
                                self.online.likes_during_clip_load.insert(id.clone(), liked);
                            }
                            for featured in &mut self.online.community.featured {
                                if let Some(clip) =
                                    featured.clip.as_mut().filter(|clip| clip.id == id)
                                {
                                    update_like(clip, liked);
                                }
                            }
                            if let Some((clip, _)) = self
                                .online
                                .playing
                                .as_mut()
                                .filter(|(clip, _)| clip.id == id)
                            {
                                update_like(clip, liked);
                            }
                        }
                        Err(error) => self.notify(error, true),
                    }
                }
                Event::Story(result) => {
                    self.online.story_pending = false;
                    match result {
                        Ok(()) => {
                            self.notify("Clip added to your Medal story.", false);
                            self.online.load_profile(ctx);
                            self.online.refresh_stories(ctx);
                        }
                        Err(error) => self.notify(error, true),
                    }
                }
                Event::Image(url, image) => {
                    self.online.image_pending.remove(&url);
                    if self.online.images.len() >= THUMBNAIL_CACHE_LIMIT
                        && let Some(oldest) = self
                            .online
                            .images
                            .iter()
                            .min_by_key(|(_, (_, frame))| *frame)
                            .map(|(key, _)| key.clone())
                    {
                        self.online.images.remove(&oldest);
                    }
                    let texture = image.map(|image| {
                        ctx.load_texture("Medal preview", image, egui::TextureOptions::LINEAR)
                    });
                    self.online
                        .images
                        .insert(url, (texture, ctx.cumulative_frame_nr()));
                }
                Event::Clip(generation, result) => {
                    if generation == self.online.playback_generation {
                        self.online.clip_loading = false;
                        let likes = std::mem::take(&mut self.online.likes_during_clip_load);
                        match result {
                            Ok(mut clip) if !self.online.deleted.contains(&clip.id) => {
                                if let Some(&liked) = likes.get(&clip.id) {
                                    update_like(&mut clip, liked);
                                }
                                self.play_online(clip, ctx)
                            }
                            Ok(_) => {}
                            Err(error) => self.notify(error, true),
                        }
                    }
                }
                Event::FollowedGames(result) => {
                    self.online.community.games_loading = false;
                    match result {
                        Ok(games) => {
                            self.online.community.top_game = self
                                .online
                                .community
                                .top_game
                                .take()
                                .filter(|id| games.iter().any(|game| &game.id == id));
                            self.online.community.games = games;
                            self.online.community.games_loaded = true;
                            self.online.community.games_problem = None;
                        }
                        Err(error) => self.online.community.games_problem = Some(error),
                    }
                }
                Event::FeaturedGames(result) => {
                    self.online.community.featured_loading = false;
                    let likes = std::mem::take(&mut self.online.community.likes_during_load);
                    match result {
                        Ok(mut games) => {
                            for game in &mut games {
                                if let Some(clip) = &mut game.clip {
                                    if self.online.deleted.contains(&clip.id) {
                                        game.clip = None;
                                    } else if let Some(&liked) = likes.get(&clip.id) {
                                        update_like(clip, liked);
                                    }
                                }
                            }
                            self.online.community.featured = games;
                            self.online.community.featured_loaded = true;
                            self.online.community.featured_problem = None;
                        }
                        Err(error) => self.online.community.featured_problem = Some(error),
                    }
                }
                Event::Game(generation, result) => {
                    if generation != self.online.playback_generation
                        || !self.online.community.game_loading
                    {
                        continue;
                    }
                    self.online.community.game_loading = false;
                    match result {
                        Ok(game) => {
                            self.online.community.selected_game = Some(game);
                        }
                        Err(error) => self.notify(error, true),
                    }
                }
                Event::Deleted(id, result) => {
                    self.online.deleting.remove(&id);
                    match result {
                        Ok(()) => {
                            self.online.deleted.insert(id.clone());
                            if let Some(user) = &self.auth.user {
                                self.share.forget_deleted_clip(&user.id, &id);
                            }
                            for collection in self.online.collections.values_mut() {
                                collection.clips.retain(|clip| clip.id != id);
                            }
                            self.update_favorite_flags();
                            for featured in &mut self.online.community.featured {
                                if featured.clip.as_ref().is_some_and(|clip| clip.id == id) {
                                    featured.clip = None;
                                }
                            }
                            if self
                                .online
                                .playing
                                .as_ref()
                                .is_some_and(|(clip, _)| clip.id == id)
                            {
                                self.online.stop_playback();
                                if self.fullscreen {
                                    self.fullscreen = false;
                                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
                                }
                            }
                            if self
                                .online
                                .delete_confirmation
                                .as_ref()
                                .is_some_and(|clip| clip.id == id)
                            {
                                self.online.delete_confirmation = None;
                            }
                            self.online.delete_problem = None;
                            self.online.load_albums(ctx);
                            self.notify("Clip deleted from your Medal account.", false);
                        }
                        Err(error) => {
                            self.online.delete_problem = Some(error.clone());
                            if !self
                                .online
                                .delete_confirmation
                                .as_ref()
                                .is_some_and(|clip| clip.id == id)
                            {
                                self.notify(error, true);
                            }
                        }
                    }
                }
            }
        }
        self.cloud_delete_dialog(ctx);
        self.unfollow_dialog(ctx);
        self.story_picker_dialog(ctx);
    }

    pub(super) fn view_medal_link(&mut self, link: &str, ctx: &egui::Context) {
        let Some(id) = url::Url::parse(link).ok().and_then(|url| {
            url.path_segments()
                .and_then(|mut segments| segments.rfind(|s| !s.is_empty()).map(str::to_owned))
        }) else {
            return;
        };
        self.navigate(Page::Account);
        self.online.stop_playback();
        if self.online.api.is_none() {
            self.notify("Sign in to watch this Medal clip inside Kidal.", false);
            return;
        }
        let generation = self.online.playback_generation;
        self.online.clip_loading = self
            .online
            .job(ctx, move |api| Event::Clip(generation, api.clip(&id)));
    }

    fn play_online(&mut self, clip: RemoteClip, ctx: &egui::Context) {
        self.online.stop_playback();
        let Some(url) = clip.video_url.clone() else {
            self.notify("Medal has not made this video available for playback yet. Refresh after processing.", true);
            return;
        };
        match Player::open_remote(url, ctx) {
            Ok(mut player) => {
                player.set_volume(self.volume);
                self.online.playing = Some((clip, player));
            }
            Err(error) => self.notify(error, true),
        }
    }

    fn owns_clip(&self, clip: &RemoteClip) -> bool {
        self.auth
            .user
            .as_ref()
            .is_some_and(|user| user.id == clip.author_id)
    }

    fn like_button(&mut self, ui: &egui::Ui, rect: Rect, clip: &RemoteClip) {
        let pending =
            self.online.likes_pending.contains(&clip.id) || self.online.deleting.contains(&clip.id);
        let response = ui.interact(
            rect,
            ui.id().with(("like", &clip.id)),
            if pending {
                Sense::hover()
            } else {
                Sense::click()
            },
        );
        let active = response.hovered() || response.has_focus();
        let color = if pending {
            MUTED
        } else if clip.liked {
            RED
        } else if active {
            TEXT
        } else {
            MUTED
        };
        if active {
            ui.painter().rect_filled(rect, 6, HOVER);
        }
        let count = compact_count(clip.likes);
        let text = ui.painter().layout_no_wrap(count, theme::bold(12.5), color);
        let origin = rect.center() - vec2((text.size().x + 19.0) / 2.0, 0.0);
        theme::icon(
            ui.painter(),
            if clip.liked {
                Icon::HeartFilled
            } else {
                Icon::Heart
            },
            Rect::from_center_size(origin + vec2(7.0, 0.0), Vec2::splat(14.0)),
            color,
        );
        ui.painter()
            .galley(origin + vec2(19.0, -text.size().y * 0.5), text, color);
        let label = if pending {
            "Updating"
        } else if clip.liked {
            "Unlike"
        } else {
            "Like"
        };
        if response
            .on_hover_cursor(if pending {
                egui::CursorIcon::Wait
            } else {
                egui::CursorIcon::PointingHand
            })
            .on_hover_text(format!("{label} · {} likes", clip.likes))
            .clicked()
            && !pending
            && self.online.api.is_some()
        {
            let id = clip.id.clone();
            let liked = !clip.liked;
            if self.online.job(ui.ctx(), move |api| {
                Event::Like(id.clone(), liked, api.set_like(&id, liked))
            }) {
                self.online.likes_pending.insert(clip.id.clone());
            }
        }
    }

    fn online_actions(&mut self, ui: &mut egui::Ui, clip: &RemoteClip, include_play: bool) {
        ui.set_min_width(166.0);
        if include_play && ui.button("Play clip").clicked() {
            ui.close();
            self.play_online(clip.clone(), ui.ctx());
        }
        if let Some(link) = &clip.share_url
            && ui.button("Copy link").clicked()
        {
            ui.close();
            ui.ctx().copy_text(link.clone());
            self.notify("Medal link copied.", false);
        }
        if self.chat_shareable(clip) && ui.button("Send in chat").clicked() {
            ui.close();
            self.share_in_chat(clip.clone());
        }
        if !self.owns_clip(clip) {
            return;
        }
        ui.menu_button("Add to album", |ui| self.medal_album_choices(ui, &clip.id));
        let available = self.online.api.is_some()
            && !self.online.story_pending
            && !self.online.deleting.contains(&clip.id);
        if ui
            .add_enabled(available, egui::Button::new("Add to story"))
            .clicked()
        {
            ui.close();
            self.add_story_clip(clip, ui.ctx());
        }
        ui.separator();
        let updating = self.share.is_updating_clip(&clip.id);
        if ui
            .add_enabled(
                available && !updating && !self.online.likes_pending.contains(&clip.id),
                egui::Button::new(RichText::new("Delete from Medal").color(RED)),
            )
            .on_disabled_hover_text(if updating {
                "Wait for this upload to finish."
            } else {
                "Wait for the current Medal request to finish."
            })
            .clicked()
        {
            ui.close();
            self.online.delete_confirmation = Some(clip.clone());
            self.online.delete_problem = None;
        }
    }

    fn online_status(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) -> bool {
        if self.online.connecting {
            loading_row(ui, "Connecting to Medal…");
            return true;
        }
        if let Some(problem) = &self.online.connection_problem {
            if retry_error(ui, problem) {
                self.connect_online(ctx);
            }
            return true;
        }
        if self.online.clip_loading || self.online.social.opening_story.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(if self.online.clip_loading {
                    "Opening Medal clip…"
                } else {
                    "Opening story…"
                });
                if theme::secondary(ui, "Cancel").clicked() {
                    self.online.stop_playback();
                }
            });
            return true;
        }
        false
    }

    pub(super) fn paint_online_player(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some((clip, mut player)) = self.online.playing.take() else {
            return;
        };
        let fullscreen = self.fullscreen;
        let generation = self.online.playback_generation;
        let adjacent = self
            .online
            .story_run
            .as_ref()
            .map(|run| run.adjacent(&self.online.deleted));
        let was_playing = adjacent.is_some() && player.is_playing();
        player.update(ctx);
        let finished = was_playing && !player.is_playing() && self.online.scrub.is_none();
        let mut step = 0;
        let mut close = false;
        let mut toggle_fullscreen = false;
        if !ctx.wants_keyboard_input()
            && !egui::Popup::is_any_open(ctx)
            && self.online.delete_confirmation.is_none()
        {
            let pressed = |key| ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key));
            if pressed(egui::Key::Escape) {
                if fullscreen {
                    toggle_fullscreen = true;
                } else {
                    close = true;
                }
            }
            toggle_fullscreen |= pressed(egui::Key::F11) || pressed(egui::Key::F);
            if pressed(egui::Key::Space) {
                player.toggle();
            }
            if pressed(egui::Key::M) {
                self.mute(&mut player);
            }
            if adjacent.is_some() {
                if pressed(egui::Key::ArrowLeft) {
                    step = -1;
                } else if pressed(egui::Key::ArrowRight) {
                    step = 1;
                }
            } else {
                if pressed(egui::Key::ArrowLeft) {
                    player.seek(player.position() - 5.0);
                }
                if pressed(egui::Key::ArrowRight) {
                    player.seek(player.position() + 5.0);
                }
            }
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        if !fullscreen {
            egui::Frame::new()
                .fill(SIDEBAR)
                .inner_margin(egui::Margin::symmetric(22, 9))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        close |=
                            theme::icon_button(ui, Icon::Back, "Back to clips (Esc)", 34.0, TEXT)
                                .clicked();
                        let (r, response) = ui.allocate_exact_size(
                            vec2((ui.available_width() - 248.0).max(90.0), 44.0),
                            Sense::hover(),
                        );
                        let title = crate::emoji::display_text(&clip.title);
                        theme::clipped_text(
                            ui.painter(),
                            Rect::from_min_size(r.min, vec2(r.width(), 23.0)),
                            &title,
                            theme::bold(18.0),
                            TEXT,
                        );
                        let metadata = Rect::from_min_max(r.min + vec2(0.0, 23.0), r.max);
                        if stories::author_line(ui, metadata, &clip) {
                            self.open_author(&clip, ctx);
                            return;
                        }
                        if response
                            .hover_pos()
                            .is_some_and(|pos| pos.y < metadata.top())
                        {
                            response.on_hover_text(title.as_ref());
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if self.chat_shareable(&clip)
                                && theme::icon_button(ui, Icon::Chat, "Send in chat", 34.0, TEXT)
                                    .clicked()
                            {
                                self.share_in_chat(clip.clone());
                                return;
                            }
                            if self.owns_clip(&clip) {
                                let more =
                                    theme::icon_button(ui, Icon::More, "Clip options", 34.0, TEXT);
                                egui::Popup::menu(&more)
                                    .show(|ui| self.online_actions(ui, &clip, false));
                            } else if let Some(link) = &clip.share_url
                                && theme::secondary(ui, "Copy link").clicked()
                            {
                                ctx.copy_text(link.clone());
                                self.notify("Medal link copied.", false);
                            }
                            let (rect, _) =
                                ui.allocate_exact_size(vec2(74.0, 32.0), Sense::hover());
                            self.like_button(ui, rect, &clip);
                        });
                    });
                });
        }
        if close {
            self.online.stop_playback();
            ctx.request_repaint();
            return;
        }
        if self.online.playback_generation != generation {
            ctx.request_repaint();
            return;
        }
        let preview = clip
            .thumbnail_url
            .as_deref()
            .and_then(|url| self.online.images.get(url))
            .and_then(|(texture, _)| texture.as_ref());
        let (expand, controls) = viewer::video_stage(ui, &mut player, preview, fullscreen, false);
        let mut sought = false;
        if let Some(mut bar) = controls {
            sought = viewer::timeline(&mut bar, &mut player, &mut self.online.scrub, None);
            let (button, _) =
                self.playback_controls(&mut bar, &mut player, self.online.scrub, adjacent, None);
            if button != 0 {
                step = button;
            }
        }
        if toggle_fullscreen || expand {
            self.toggle_fullscreen(ctx);
        }
        self.volume = player.volume();
        if let Some(run) = &self.online.story_run {
            run.paint_progress(
                ui,
                self.online.scrub.unwrap_or_else(|| player.position()),
                player.duration(),
            );
            if step == 0
                && finished
                && !sought
                && self.online.scrub.is_none()
                && !player.is_playing()
                && !player.is_loading()
                && player.error().is_none()
                && player.duration() > 0.0
                && player.position() >= player.duration()
                && !egui::Popup::is_any_open(ctx)
                && self.online.delete_confirmation.is_none()
            {
                step = 1;
            }
            if step != 0 && self.step_story(step, ctx) {
                return;
            }
        }
        self.online.playing = Some((clip, player));
    }
}

impl MedalApp {
    fn cloud_clips(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, source: Source) {
        ui.horizontal(|ui| {
            let collection = self.online.collections.entry(source.clone()).or_default();
            theme::search(
                ui,
                &mut collection.query,
                "Search clips or players",
                ui.available_width().min(320.0),
            );
            let loading = collection.loading;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if refresh_button(ui, "Refresh clips", loading) {
                    self.online.load(source.clone(), false, ctx);
                }
            });
        });
        ui.add_space(4.0);
        let empty = match &source {
            Source::Author(_) => "This player has no clips to show.",
            Source::Album(_) => "This album has no clips yet.",
            Source::Game(_) => "No clips for this game yet.",
            _ => "No clips on your Medal account yet.",
        };
        self.clip_listing(ui, ctx, source, empty);
    }

    fn clip_listing(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        source: Source,
        empty: &str,
    ) {
        if source == Source::Feed
            && let Some(at) = self.online.feed_preloaded_at.take()
        {
            self.online
                .images
                .retain(|_, (texture, _)| texture.is_some());
            if at.elapsed() >= Duration::from_secs(300) {
                self.online.load(Source::Feed, false, ctx);
            }
        }
        let collection = self.online.collections.entry(source.clone()).or_default();
        if !collection.loaded && !collection.loading && collection.problem.is_none() {
            self.online.load(source.clone(), false, ctx);
        }
        let collection = &self.online.collections[&source];
        let query = collection.query.trim().to_lowercase();
        let indices: Vec<_> = collection
            .clips
            .iter()
            .enumerate()
            .filter_map(|(index, clip)| {
                (query.is_empty()
                    || clip.title.to_lowercase().contains(&query)
                    || clip.username.to_lowercase().contains(&query))
                .then_some(index)
            })
            .collect();
        let more = collection.next.is_some() && collection.problem.is_none();
        let loading = collection.loading;
        let failed_more = collection.failed_more;
        if let Some(problem) = &collection.problem {
            if retry_error(ui, problem) {
                self.online.load(source.clone(), failed_more, ctx);
            }
        } else if indices.is_empty() {
            if loading {
                loading_row(ui, "Loading clips…");
            } else if query.is_empty() {
                empty_row(ui, Icon::Library, empty);
            } else {
                empty_row(ui, Icon::Search, "No clips match this search.");
            }
        }
        let (columns, width) = grid_size(ui.available_width());
        let height = (width * 9.0 / 16.0).round() + CARD_FOOTER;
        let privacy = matches!(source, Source::Profile | Source::Album(_));
        for row in indices.chunks(columns) {
            let (bounds, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
            if ui.is_rect_visible(bounds) {
                for (column, index) in row.iter().enumerate() {
                    let rect = Rect::from_min_size(
                        bounds.min + vec2(column as f32 * (width + CARD_GAP), 0.0),
                        vec2(width, height),
                    );
                    let clip = self.online.collections[&source].clips[*index].clone();
                    self.online_card(ui, ctx, &clip, rect, privacy);
                    if self.page == Page::Albums && self.online.medal_albums {
                        self.album_card_button(ui, &clip, rect, &source);
                    }
                }
            } else if bounds.top() >= ui.clip_rect().bottom()
                && bounds.top() - ui.clip_rect().bottom() <= height
                && self.online.image_pending.len() < PRELOAD_LIMIT
            {
                for index in row {
                    if let Some(url) = self.online.collections[&source].clips[*index]
                        .thumbnail_url
                        .clone()
                    {
                        self.online.queue_thumbnail(ctx, &url, PRELOAD_LIMIT);
                    }
                }
            }
            ui.add_space(5.0);
        }
        if more {
            ui.vertical_centered(|ui| {
                if loading {
                    ui.spinner();
                } else if theme::secondary(ui, "Load more clips").clicked() {
                    self.online.load(source, true, ctx);
                }
            });
        }
    }

    fn online_card(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        clip: &RemoteClip,
        card: Rect,
        privacy: bool,
    ) {
        let preview = Rect::from_min_max(card.min, card.max - vec2(0.0, CARD_FOOTER));
        let p = ui.painter();
        let id = ui.id().with(("online-clip", &clip.id));
        let watch = ui
            .interact(preview, id.with("play"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        p.rect_filled(card, 14, PANEL);
        self.online
            .image(ui, clip.thumbnail_url.as_deref(), preview, Icon::Play);
        if watch.hovered() || watch.has_focus() {
            p.rect_filled(
                preview,
                PREVIEW_CORNERS,
                Color32::from_rgba_unmultiplied(5, 16, 36, 82),
            );
            browser::play_overlay(p, preview, 22.0);
        }
        p.hline(
            preview.x_range(),
            preview.bottom(),
            Stroke::new(1.0_f32, LINE),
        );
        if let Some(rank) = clip.rank {
            badge(p, preview, &format!("#{rank}"), true);
        } else if privacy {
            badge(
                p,
                preview,
                match clip.privacy {
                    0 => "Public",
                    1 => "Unlisted",
                    _ => "Private",
                },
                false,
            );
        }
        let title_rect = Rect::from_min_max(
            preview.left_bottom() + vec2(13.0, 8.0),
            preview.right_bottom() + vec2(-43.0, 32.0),
        );
        theme::clipped_text(p, title_rect, &clip.title, theme::bold(15.5), TEXT);
        let title = ui
            .interact(title_rect, id.with("title"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(crate::emoji::display_text(&clip.title));
        let show_game = self.page == Page::Favorites && !clip.game.is_empty();
        let author = if show_game {
            clip.game.clone()
        } else if clip.username.is_empty() {
            "Medal".to_owned()
        } else {
            format!("@{}", clip.username)
        };
        let details = Rect::from_min_max(
            preview.left_bottom() + vec2(13.0, 34.0),
            card.max - vec2(82.0, 10.0),
        );
        let mut author_color = MUTED;
        if !show_game && !clip.author_id.is_empty() {
            let response = ui
                .interact(details, id.with("author"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!("View {author}"));
            if response.hovered() || response.has_focus() {
                author_color = theme::accent();
            }
            if response.clicked() {
                self.open_author(clip, ctx);
            }
        }
        self.online.badged_name(
            ui,
            details,
            &author,
            FontId::proportional(13.0),
            author_color,
            if show_game { &[] } else { &clip.author_badges },
        );
        self.like_button(
            ui,
            Rect::from_min_max(card.max - vec2(78.0, 34.0), card.max - vec2(6.0, 8.0)),
            clip,
        );
        let menu = Rect::from_center_size(
            preview.right_bottom() + vec2(-20.0, 21.0),
            Vec2::splat(30.0),
        );
        let more = ui
            .interact(menu, id.with("more"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Clip options");
        if more.hovered() || more.has_focus() {
            p.rect_filled(menu, 6, HOVER);
        }
        theme::icon(p, Icon::More, menu.shrink(7.5), MUTED);
        browser::card_outline(
            p,
            card,
            ui.rect_contains_pointer(card)
                || watch.has_focus()
                || title.has_focus()
                || more.has_focus(),
        );
        egui::Popup::menu(&more).show(|ui| self.online_actions(ui, clip, true));
        watch.context_menu(|ui| self.online_actions(ui, clip, true));
        if watch.clicked() || title.clicked() {
            self.play_online(clip.clone(), ctx);
        } else if watch.hovered() || title.hovered() {
            self.online.hover_video(ctx, clip);
        }
    }

    pub(super) fn medal_album_choices(&mut self, ui: &mut egui::Ui, id: &str) {
        ui.set_min_width(198.0);
        ui.set_max_width(290.0);
        if !self.online.can_edit_albums() {
            if let Some(problem) = &self.online.albums_problem {
                if retry_error(ui, problem) {
                    self.online.load_albums(ui.ctx());
                }
            } else if self.online.api.is_none() {
                ui.label("Connect to Medal to manage albums.");
            } else {
                loading_row(ui, "Updating albums…");
            }
            return;
        }
        let mut action = None;
        egui::ScrollArea::vertical()
            .max_height(240.0)
            .show(ui, |ui| {
                for album in self.online.albums.iter().filter(|album| album.writable) {
                    let name = if album.shared {
                        format!("{} · Shared", album.name)
                    } else {
                        album.name.clone()
                    };
                    if ui.add(egui::Button::new(name).truncate()).clicked() {
                        action = Some(AlbumChange::Add(album.clone(), vec![id.to_owned()]));
                    }
                }
            });
        if ui.button("New album…").clicked() {
            action = Some(AlbumChange::Create(String::new(), vec![id.to_owned()]));
        }
        if let Some(action) = action {
            self.online.stop_playback();
            self.online.edit_album(action, None);
            self.navigate(Page::Albums);
            ui.close();
        }
    }

    pub(super) fn import_previous_album(&mut self, name: String, ids: Vec<String>, skipped: usize) {
        let key = name.trim().to_lowercase();
        let mut matches = self
            .online
            .albums
            .iter()
            .filter(|a| a.name.trim().to_lowercase() == key);
        let target = matches.next().cloned();
        if matches.next().is_some() {
            self.notify(
                "More than one album has this name on Medal. Rename the local copy first.",
                true,
            );
            return;
        }
        let change = if let Some(album) = target {
            if !album.writable {
                self.notify(
                    "An album with that name already exists and cannot be changed.",
                    true,
                );
                return;
            }
            AlbumChange::Add(album, ids)
        } else {
            AlbumChange::Create(name, ids)
        };
        self.online.edit_album(change, Some(skipped));
    }

    fn medal_album_form(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(mut draft) = self.online.album_draft.take() else {
            return;
        };
        let enabled = self.online.can_edit_albums()
            && draft
                .change
                .target()
                .is_none_or(|album| self.online.can_change_album(album));
        let mut submit = false;
        let mut cancel = false;
        let mut valid = true;
        let (heading, label) = match &draft.change {
            AlbumChange::Create(_, _) => ("New album", "Create album"),
            AlbumChange::Rename(_, _) => ("Rename album", "Save changes"),
            AlbumChange::Delete(_) => ("Remove album from Medal?", "Remove album"),
            AlbumChange::Add(_, _) => ("Add to album", "Add to album"),
            AlbumChange::Remove(_, _) => ("Remove clip from album?", "Remove clip"),
        };
        theme::surface().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(heading).font(theme::bold(22.0)));
            if let Some(album) = draft.change.target() {
                ui.label(RichText::new(crate::emoji::display_text(&album.name)).font(theme::bold(17.0)));
                if album.shared {
                    ui.colored_label(theme::accent(), "This album is shared. Other people with access can see its clips.");
                }
            }
            if let AlbumChange::Create(name, _) | AlbumChange::Rename(_, name) = &mut draft.change {
                let input = ui.add_enabled(!self.online.album_saving, egui::TextEdit::singleline(name).hint_text("Album name").char_limit(64).desired_width(355.0));
                if std::mem::take(&mut draft.focus) {
                    input.request_focus();
                }
                valid = !name.trim().is_empty();
                submit = input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            }
            match &draft.change {
                AlbumChange::Add(_, ids) | AlbumChange::Create(_, ids) => {
                    if let Some(skipped) = draft.skipped {
                        ui.label(format!("{} linked clips. {skipped} unlinked or duplicate files will stay in the local copy.", ids.len()));
                        if matches!(draft.change, AlbumChange::Add(_, _)) {
                            ui.label("Only missing clips will be added to the existing album on Medal.");
                        }
                        ui.label(RichText::new("No files will be uploaded. For clips without a link, review the upload in Share, then choose Add to album.").color(MUTED));
                    } else if ids.is_empty() {
                        ui.label(RichText::new("The album will be saved to your Medal account.").color(MUTED));
                    } else {
                        ui.label(RichText::new("The selected Medal clip will be added to this album.").color(MUTED));
                    }
                }
                AlbumChange::Delete(_) => { ui.label("All videos will stay on Medal. This removes the album for everyone who has access."); }
                AlbumChange::Remove(_, _) => { ui.label("The clip will stay in your Medal library."); }
                AlbumChange::Rename(_, _) => {}
            }
            ui.horizontal(|ui| {
                cancel = ui.add_enabled_ui(!self.online.album_saving, |ui| theme::secondary(ui, "Cancel")).inner.clicked()
                    || (!self.online.album_saving && ui.input(|i| i.key_pressed(egui::Key::Escape)));
                submit |= ui.add_enabled_ui(enabled && valid, |ui| theme::primary(ui, label)).inner.clicked();
                if self.online.album_saving {
                    loading_row(ui,"Saving to Medal…");
                }
            });
        });
        if cancel {
            if draft.skipped.is_some() {
                self.online.select_medal_albums(false);
            }
            return;
        }
        if submit && enabled && valid {
            self.online.save_album(ctx, draft.change.clone());
        }
        self.online.album_draft = Some(draft);
    }

    fn album_card_button(
        &mut self,
        ui: &mut egui::Ui,
        clip: &RemoteClip,
        card: Rect,
        source: &Source,
    ) {
        let Some(album) = self
            .online
            .albums
            .iter()
            .find(|album| Some(&album.id) == self.online.album.as_ref() && album.writable)
        else {
            return;
        };
        let member = match source {
            Source::Album(_) => true,
            Source::Profile => {
                let Some(Ok(members)) = self
                    .online
                    .album_picker
                    .as_ref()
                    .and_then(|picker| picker.members.as_ref())
                else {
                    return;
                };
                members.contains(&clip.id)
            }
            _ => return,
        };
        if !member && !self.owns_clip(clip) {
            return;
        }
        let enabled =
            self.online.can_change_album(album) && !self.online.deleting.contains(&clip.id);
        let rect = Rect::from_min_size(card.right_top() + vec2(-98.0, 9.0), vec2(88.0, 30.0));
        let response = ui.interact(
            rect,
            ui.id().with(("album-clip", &clip.id)),
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let p = ui.painter();
        let hot = enabled && (response.hovered() || response.has_focus());
        p.rect_filled(
            rect,
            10,
            if hot {
                HOVER
            } else {
                Color32::from_black_alpha(212)
            },
        );
        p.rect_stroke(
            rect,
            10,
            Stroke::new(1.0_f32, if hot { TEXT } else { LINE }),
            egui::StrokeKind::Inside,
        );
        p.text(
            rect.center(),
            Align2::CENTER_CENTER,
            if member { "Remove" } else { "Add" },
            theme::bold(13.0),
            if !enabled {
                MUTED
            } else if member {
                TEXT
            } else {
                theme::accent()
            },
        );
        if enabled
            && response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(if member {
                    "Remove from this album and keep the clip on Medal"
                } else {
                    "Add this clip to the album"
                })
                .clicked()
        {
            let change = if member {
                AlbumChange::Remove(album.clone(), clip.id.clone())
            } else {
                AlbumChange::Add(album.clone(), vec![clip.id.clone()])
            };
            self.online.save_album(ui.ctx(), change);
        }
    }

    pub(super) fn medal_albums_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.auth.user.is_none() {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Sign in to save albums and manage your Medal clips.")
                        .color(MUTED),
                );
                if theme::primary(ui, "Sign in to Medal").clicked() {
                    self.navigate(Page::Account);
                }
            });
            self.previous_albums(ui);
            return;
        }
        if self.online_status(ui, ctx) {
            if self.online.connection_problem.is_some() {
                self.previous_albums(ui);
            }
            return;
        }
        if !self.online.albums_loaded
            && !self.online.albums_loading
            && self.online.albums_problem.is_none()
        {
            self.online.load_albums(ctx);
        }
        if let Some(problem) = &self.online.albums_problem
            && retry_error(ui, problem)
        {
            self.online.load_albums(ctx);
        }
        if self.online.album_draft.is_some() {
            self.medal_album_form(ui, ctx);
            return;
        }
        if let Some(album) = self
            .online
            .albums
            .iter()
            .find(|album| Some(&album.id) == self.online.album.as_ref())
            .cloned()
        {
            let adding = self.online.album_picker.is_some();
            let ready = self.online.can_change_album(&album);
            let mut back = false;
            ui.horizontal(|ui| {
                back = theme::icon_button(ui, Icon::Back, "All albums", 34.0, TEXT).clicked();
                let (title, _) = ui.allocate_exact_size(
                    vec2((ui.available_width() - 410.0).max(125.0), 34.0),
                    Sense::hover(),
                );
                theme::clipped_text(ui.painter(), title, &album.name, theme::bold(20.0), TEXT);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if adding {
                        if theme::action(ui, Icon::Check, "Done", true).clicked() {
                            self.online.album_picker = None;
                        }
                    } else {
                        ui.add_enabled_ui(ready, |ui| {
                            if theme::action(ui, Icon::Import, "Add clips", true).clicked() {
                                self.online.pick_album_clips(ctx, album.id.clone());
                            }
                            if theme::secondary(ui, "Remove album").clicked() {
                                self.online
                                    .edit_album(AlbumChange::Delete(album.clone()), None);
                            }
                            if theme::secondary(ui, "Rename").clicked() {
                                self.online.edit_album(
                                    AlbumChange::Rename(album.clone(), album.name.clone()),
                                    None,
                                );
                            }
                        });
                    }
                });
            });
            if back {
                self.online.album = None;
                self.online.album_picker = None;
                return;
            }
            if self.online.album_saving {
                loading_row(ui, "Saving changes to Medal…");
            }
            if album.shared {
                ui.colored_label(
                    theme::accent(),
                    "Shared album. People with access can see the clips you add.",
                );
            }
            if let Some(picker) = &self.online.album_picker {
                match &picker.members {
                    None => loading_row(ui, "Checking album clips…"),
                    Some(Err(error)) => {
                        if retry_error(ui, error) {
                            self.online.pick_album_clips(ctx, album.id);
                        }
                    }
                    Some(Ok(_)) => {
                        ui.label(RichText::new("Choose clips already saved on Medal. For a local video, review its upload in Share, then choose Add to album.").color(MUTED));
                        self.cloud_clips(ui, ctx, Source::Profile);
                    }
                }
            } else {
                self.cloud_clips(ui, ctx, Source::Album(album.id));
            }
            return;
        }
        ui.horizontal(|ui| {
            if self.online.albums_loading {
                loading_row(ui, "Refreshing albums…");
            } else {
                ui.label(RichText::new("Your albums on Medal").font(theme::bold(19.0)));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled_ui(self.online.can_edit_albums(), |ui| {
                        theme::action(ui, Icon::Import, "New album", true)
                    })
                    .inner
                    .clicked()
                {
                    self.online
                        .edit_album(AlbumChange::Create(String::new(), Vec::new()), None);
                }
                if refresh_button(
                    ui,
                    "Refresh albums",
                    self.online.albums_loading || self.online.album_saving,
                ) {
                    self.online.load_albums(ctx);
                }
            });
        });
        if self.online.albums.is_empty()
            && self.online.albums_loaded
            && self.online.albums_problem.is_none()
        {
            ui.label(
                RichText::new("Create an album to organize clips saved on your account.")
                    .color(MUTED),
            );
        }
        for album in &self.online.albums {
            let (rect, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), 60.0), Sense::click());
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let p = ui.painter();
            let active = response.hovered() || response.has_focus();
            p.rect_filled(rect, 14, if active { HOVER } else { PANEL });
            browser::card_outline(p, rect, active);
            theme::icon(
                p,
                Icon::Albums,
                Rect::from_center_size(rect.left_center() + vec2(29.0, 0.0), Vec2::splat(21.0)),
                theme::accent(),
            );
            theme::clipped_text(
                p,
                Rect::from_min_max(rect.min + vec2(55.0, 0.0), rect.max - vec2(195.0, 0.0)),
                &album.name,
                theme::bold(16.0),
                TEXT,
            );
            p.text(
                rect.right_center() - vec2(18.0, 0.0),
                Align2::RIGHT_CENTER,
                format!(
                    "{}{} {}",
                    if album.shared { "Shared  ·  " } else { "" },
                    album.count,
                    if album.count == 1 { "clip" } else { "clips" }
                ),
                FontId::proportional(13.0),
                MUTED,
            );
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(crate::emoji::display_text(&album.name))
                .clicked()
            {
                self.online.album = Some(album.id.clone());
            }
        }
        self.previous_albums(ui);
    }

    pub(super) fn feed_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.auth.user.is_none() {
            self.recorder_login(ui);
            return;
        }
        if self.online_status(ui, ctx) {
            return;
        }
        if self.online.social.visit.is_some() {
            self.visitor_page(ui, ctx);
            return;
        }
        if let Some(game) = self.online.community.selected_game.clone() {
            ui.horizontal(|ui| {
                if theme::icon_button(ui, Icon::Back, "Back to Community", 36.0, TEXT).clicked() {
                    self.online.community.selected_game = None;
                }
                ui.add(
                    egui::Label::new(
                        RichText::new(crate::emoji::display_text(&game.name))
                            .font(theme::bold(25.0)),
                    )
                    .truncate(),
                );
            });
            ui.add_space(6.0);
            self.cloud_clips(ui, ctx, Source::Game(game.id));
            return;
        }
        ui.horizontal(|ui| {
            ui.heading("Community");
            ui.add_space(16.0);
            ui.spacing_mut().item_spacing.x = 6.0;
            for (tab, label) in [
                (CommunityTab::ForYou, "For you"),
                (CommunityTab::Friends, "Friends"),
                (CommunityTab::Top, "Top 10s"),
                (CommunityTab::Featured, "Featured games"),
            ] {
                let active = self.online.community.tab == tab;
                let response = theme::tab(ui, label, active);
                if response.clicked() && !active {
                    self.online.stop_playback();
                    self.online.community.tab = tab;
                } else if response.hovered() && !active {
                    match tab {
                        CommunityTab::Friends if !self.online.social.tray.loaded => {
                            self.online.ensure_stories(ctx);
                        }
                        CommunityTab::Top
                            if !self.online.community.games_loaded
                                && self.online.community.games_problem.is_none() =>
                        {
                            self.online.load_followed_games(ctx);
                        }
                        CommunityTab::Featured
                            if !self.online.community.featured_loaded
                                && self.online.community.featured_problem.is_none() =>
                        {
                            self.online.load_featured_games(ctx);
                        }
                        _ => {}
                    }
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let source =
                    (self.online.community.tab == CommunityTab::ForYou).then_some(Source::Feed);
                let busy = match &source {
                    Some(source) => self
                        .online
                        .collections
                        .get(source)
                        .is_some_and(|c| c.loading),
                    None if self.online.community.tab == CommunityTab::Friends => {
                        self.online.social.refresh_busy()
                    }
                    None if self.online.community.tab == CommunityTab::Top => {
                        self.online.community.games_loading
                    }
                    None => self.online.community.featured_loading,
                };
                if refresh_button(ui, "Refresh this tab", busy) {
                    self.online
                        .images
                        .retain(|_, (texture, _)| texture.is_some());
                    if let Some(source) = source {
                        self.online.load(source, false, ctx);
                    } else if self.online.community.tab == CommunityTab::Friends {
                        self.online.refresh_social(ctx);
                    } else if self.online.community.tab == CommunityTab::Top {
                        self.online.load_followed_games(ctx);
                        for (source, collection) in &mut self.online.collections {
                            if matches!(source, Source::TopGame(_)) {
                                collection.loaded = false;
                                collection.problem = None;
                            }
                        }
                    } else {
                        self.online.load_featured_games(ctx);
                    }
                }
                if self.online.community.tab != CommunityTab::Friends
                    && theme::action(ui, Icon::Search, "Find friends", false).clicked()
                {
                    self.open_people(PeopleList::Search);
                }
            });
        });
        ui.add_space(7.0);
        match self.online.community.tab {
            CommunityTab::ForYou => self.clip_listing(
                ui,
                ctx,
                Source::Feed,
                "No recommendations from Medal right now.",
            ),
            CommunityTab::Friends => self.friends_page(ui, ctx),
            CommunityTab::Top => self.community_top(ui, ctx),
            CommunityTab::Featured => self.community_featured(ui, ctx),
        }
    }

    fn community_top(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let community = &self.online.community;
        if !community.games_loaded && !community.games_loading && community.games_problem.is_none()
        {
            self.online.load_followed_games(ctx);
        }
        if let Some(problem) = &self.online.community.games_problem
            && retry_error(ui, problem)
        {
            self.online.load_followed_games(ctx);
        }
        let community = &mut self.online.community;
        if community.games.is_empty() {
            if community.games_loaded && community.games_problem.is_none() {
                empty_row(
                    ui,
                    Icon::Game,
                    "Follow a game on Medal to see its top 10 clips.",
                );
            }
            return;
        }
        let mut selected = community
            .games
            .iter()
            .position(|game| Some(&game.id) == community.top_game.as_ref())
            .unwrap_or_default();
        let (icon, explore) = ui
            .horizontal(|ui| {
                let (icon, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
                let width = (ui.available_width() - 150.0).clamp(125.0, 330.0);
                ui.allocate_ui(vec2(width, 34.0), |ui| {
                    egui::ComboBox::from_id_salt("community-top-games")
                        .selected_text(crate::emoji::display_text(&community.games[selected].name))
                        .width(width)
                        .truncate()
                        .show_ui(ui, |ui| {
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                            ui.set_width(width);
                            for (index, game) in community.games.iter().enumerate() {
                                ui.selectable_value(
                                    &mut selected,
                                    index,
                                    crate::emoji::display_text(&game.name),
                                )
                                .on_hover_text(crate::emoji::display_text(&game.name));
                            }
                        });
                });
                (icon, theme::secondary(ui, "Explore game").clicked())
            })
            .inner;
        let game = community.games[selected].clone();
        community.top_game = Some(game.id.clone());
        if explore {
            community.selected_game = Some(game);
            return;
        }
        self.online
            .image(ui, game.icon_url.as_deref(), icon, Icon::Game);
        ui.add_space(4.0);
        self.clip_listing(
            ui,
            ctx,
            Source::TopGame(game.id),
            "No top 10 clips for this game right now.",
        );
    }

    fn community_featured(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let community = &self.online.community;
        if !community.featured_loaded
            && !community.featured_loading
            && community.featured_problem.is_none()
        {
            self.online.load_featured_games(ctx);
        }
        if let Some(problem) = &self.online.community.featured_problem
            && retry_error(ui, problem)
        {
            self.online.load_featured_games(ctx);
        }
        if self.online.community.featured_loaded
            && self.online.community.featured.is_empty()
            && self.online.community.featured_problem.is_none()
        {
            empty_row(ui, Icon::Game, "No featured games from Medal right now.");
        }
        if self.online.community.game_loading {
            loading_row(ui, "Opening game…");
        }
        for index in 0..self.online.community.featured.len() {
            let featured = self.online.community.featured[index].clone();
            ui.push_id(&featured.id, |ui| {
                let playable = featured
                    .clip
                    .as_ref()
                    .filter(|clip| !self.online.deleted.contains(&clip.id));
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 20.0;
                    let width = (ui.available_width() * 0.39).clamp(196.0, 360.0);
                    let (rect, response) = ui.allocate_exact_size(
                        vec2(width, width * 9.0 / 16.0),
                        if playable.is_some() {
                            Sense::click()
                        } else {
                            Sense::hover()
                        },
                    );
                    self.online
                        .image(ui, featured.thumbnail_url.as_deref(), rect, Icon::Game);
                    if let Some(clip) = playable {
                        ui.painter().circle_filled(
                            rect.center(),
                            22.0,
                            Color32::from_black_alpha(185),
                        );
                        theme::icon(
                            ui.painter(),
                            Icon::Play,
                            Rect::from_center_size(
                                rect.center() + vec2(1.0, 0.0),
                                Vec2::splat(18.0),
                            ),
                            TEXT,
                        );
                        if response
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text("Watch clip")
                            .clicked()
                        {
                            self.play_online(clip.clone(), ctx);
                        } else if ui.rect_contains_pointer(rect) {
                            self.online.hover_video(ctx, clip);
                        }
                    }
                    ui.vertical(|ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 6.0;
                        if !featured.header.is_empty() {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(crate::emoji::display_text(&featured.header))
                                        .color(MUTED)
                                        .size(12.5),
                                )
                                .truncate(),
                            );
                        }
                        ui.label(
                            RichText::new(crate::emoji::display_text(&featured.title))
                                .font(theme::bold(20.0)),
                        );
                        if !featured.description.is_empty() {
                            ui.label(
                                RichText::new(crate::emoji::display_text(&featured.description))
                                    .color(MUTED),
                            );
                        }
                        let label = if featured.cta_label.is_empty() {
                            "Explore game"
                        } else {
                            &featured.cta_label
                        };
                        if let Some(slug) = featured.category_slug {
                            if ui
                                .add_enabled(
                                    !self.online.community.game_loading
                                        && self.online.api.is_some(),
                                    egui::Button::new(label).truncate(),
                                )
                                .clicked()
                            {
                                let generation = self.online.playback_generation;
                                self.online.community.game_loading =
                                    self.online.job(ctx, move |api| {
                                        Event::Game(generation, api.game_by_slug(&slug))
                                    });
                            }
                        } else if let Some(url) = featured.cta_url {
                            ui.hyperlink_to(label, url);
                        }
                    });
                });
                ui.add_space(13.0);
            });
        }
    }
}

fn grid_size(available: f32) -> (usize, f32) {
    let columns = ((available + CARD_GAP) / (MIN_CARD_WIDTH + CARD_GAP))
        .floor()
        .clamp(1.0, 7.0) as usize;
    let width = ((available - (columns - 1) as f32 * CARD_GAP) / columns as f32).max(1.0);
    (columns, width)
}

fn compact_count(count: u64) -> String {
    match count {
        0..=999 => count.to_string(),
        1_000..=999_999 => format!("{:.1}k", count as f64 / 1_000.0),
        1_000_000..=999_999_999 => format!("{:.1}m", count as f64 / 1_000_000.0),
        _ => "999m+".into(),
    }
}

fn badge(p: &egui::Painter, preview: Rect, label: &str, ranked: bool) {
    let color = if ranked {
        theme::contrast(theme::accent())
    } else {
        TEXT
    };
    let galley = p.layout_no_wrap(label.to_owned(), theme::bold(12.0), color);
    let rect = Rect::from_min_size(
        preview.min + Vec2::splat(9.0),
        vec2(galley.size().x + 16.0, 22.0),
    );
    p.rect_filled(
        rect,
        6,
        if ranked {
            theme::accent()
        } else {
            Color32::from_black_alpha(192)
        },
    );
    p.galley(rect.center() - galley.size() / 2.0, galley, color);
}

fn refresh_button(ui: &mut egui::Ui, hint: &str, busy: bool) -> bool {
    if busy {
        ui.add_sized(Vec2::splat(34.0), egui::Spinner::new().size(17.0));
        false
    } else {
        theme::icon_button(ui, Icon::Refresh, hint, 34.0, MUTED).clicked()
    }
}

fn loading_row(ui: &mut egui::Ui, label: &str) {
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label(RichText::new(label).color(MUTED));
    });
}

fn empty_row(ui: &mut egui::Ui, icon: Icon, label: &str) {
    ui.add_space(54.0);
    ui.vertical_centered(|ui| {
        browser::empty_gallery_icon(ui, icon);
        ui.add_space(4.0);
        ui.label(RichText::new(label).color(MUTED));
    });
}

fn retry_error(ui: &mut egui::Ui, problem: &str) -> bool {
    ui.colored_label(RED, problem);
    theme::secondary(ui, "Try again").clicked()
}

fn update_like(clip: &mut RemoteClip, liked: bool) {
    if clip.liked != liked {
        clip.likes = if liked {
            clip.likes.saturating_add(1)
        } else {
            clip.likes.saturating_sub(1)
        };
        clip.liked = liked;
    }
}

fn decode_image(bytes: Vec<u8>) -> Option<egui::ColorImage> {
    decode_sized_image(bytes, 640, 360)
}

fn decode_sized_image(bytes: Vec<u8>, width: u32, height: u32) -> Option<egui::ColorImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader.decode().ok()?;
    let image = if decoded.width() > width || decoded.height() > height {
        decoded.thumbnail(width, height)
    } else {
        decoded
    };
    let size = [image.width() as usize, image.height() as usize];
    Some(match image {
        image::DynamicImage::ImageRgb8(rgb) => egui::ColorImage::from_rgb(size, rgb.as_raw()),
        other => egui::ColorImage::from_rgba_unmultiplied(size, other.into_rgba8().as_raw()),
    })
}
