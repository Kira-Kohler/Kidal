mod albums;
mod audio_settings;
mod browser;
mod deletion;
mod key_picker;
mod mixer;
mod oauth;
mod onboarding;
mod online;
mod selection;
mod settings;
mod share;
mod shell;
mod sign_in;
mod viewer;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, FontId, Layout, Rect, RichText, Sense, Stroke, Vec2};

use crate::auth::{AuthClient, AuthEvent};
use crate::library::{self, Clip, Config};
use crate::medal_bridge::{BridgeEvent, BridgeUser, MedalBridge};
use crate::recorder::{CaptureDisplay, CaptureSettings, Recorder, RecorderEvent};
use crate::theme::{self, BG, GREEN, HOVER, Icon, LINE, MUTED, PANEL, RED, SIDEBAR, TEXT};

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Library,
    Favorites,
    Albums,
    Share,
    Capture,
    Account,
    Feed,
    Chat,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
enum CaptureSection {
    #[default]
    Recording,
    Quality,
    Shortcuts,
}

#[derive(Clone, Copy)]
struct ReplayBuffer {
    seconds: u32,
    capacity: u32,
}

impl ReplayBuffer {
    fn rolling(self) -> bool {
        self.capacity > 0 && self.seconds >= self.capacity
    }

    fn title(self) -> String {
        if self.rolling() {
            format!("Live · Last {} s", self.capacity)
        } else {
            format!("Recording · {} / {} s", self.seconds, self.capacity)
        }
    }

    fn description(self) -> String {
        if self.rolling() {
            format!(
                "Live buffer · Last {} seconds, continuously updated",
                self.capacity
            )
        } else {
            format!("Buffer · {} / {} s", self.seconds, self.capacity)
        }
    }

    fn hint(self) -> String {
        if self.rolling() {
            format!(
                "Each new second replaces the oldest. Save the last {} seconds without stopping capture.",
                self.capacity
            )
        } else if self.seconds == 0 {
            "Recording the first seconds of your clip…".into()
        } else {
            format!(
                "Save the last {} s now, or wait for the full {} s.",
                self.seconds, self.capacity
            )
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
enum SettingsSection {
    #[default]
    General,
    Library,
    About,
}

struct PreviewRequest {
    path: PathBuf,
    version: Option<crate::platform::LocalClipVersion>,
    needs_duration: bool,
}

impl PreviewRequest {
    fn matches(&self, clip: &Clip) -> bool {
        self.path == clip.path && self.version == clip.version
    }
}

enum BackgroundEvent {
    Library {
        account: Option<String>,
        catalog: Result<Option<library::favorites::Catalog>, String>,
        clips: Result<Vec<Clip>, String>,
    },
    Preview(PreviewRequest, Option<egui::ColorImage>, Option<f64>),
    Imported(Option<PathBuf>),
    OutputFolder(Option<PathBuf>),
    Exported(Result<PathBuf, String>),
    EditedForSharing(PathBuf, Result<PathBuf, String>),
    Registered(Result<(), String>),
    Copied(Result<crate::prepared_clip::PreparedClip, String>),
}

pub struct MedalApp {
    config: Config,
    tray: Option<crate::platform::tray::Tray>,
    startup_enabled: bool,
    startup_checked: bool,
    albums: albums::Albums,
    share: share::Sharing,
    online: online::Online,
    setup: onboarding::Setup,
    oauth: oauth::OAuth,
    deletion: deletion::Deletion,
    selection: Option<selection::Selection>,
    page: Page,
    capture_section: CaptureSection,
    track_picker: audio_settings::TrackPicker,
    clip_key: key_picker::Picker,
    settings_section: SettingsSection,
    window_scale: f32,
    recorder: Recorder,
    medal_bridge: MedalBridge,
    engine_mode: Arc<AtomicBool>,
    clip_sound: Arc<AtomicBool>,
    clip_cue: crate::platform::ClipSound,
    auth: AuthClient,
    clips: Vec<Clip>,
    search: String,
    game_filter: String,
    sort: browser::Sort,
    games: Vec<String>,
    large_cards: bool,
    visible: Vec<usize>,
    filter_dirty: bool,
    loading: bool,
    refresh_pending: bool,
    last_scan: Option<Instant>,
    encoder: String,
    notice: Option<(String, bool, Instant)>,
    saved_clip: Option<PathBuf>,
    tx: Sender<BackgroundEvent>,
    rx: Receiver<BackgroundEvent>,
    preview_tx: mpsc::SyncSender<PreviewRequest>,
    preview_pending: HashSet<PathBuf>,
    textures: HashMap<PathBuf, (Option<egui::TextureHandle>, u64)>,
    viewer: Option<viewer::Viewer>,
    fullscreen: bool,
    volume: f32,
    unmuted_volume: f32,
    identifier: String,
    password: String,
    password_visible: bool,
    mfa_code: String,
    mfa_recovery: bool,
    mfa_supported: bool,
    exporting: bool,
    registrations: usize,
    copying_video: bool,
    folder_dialog: bool,
    hotkey_available: bool,
    last_hotkey_attempt: Instant,
    capture_starting: bool,
    capture_stopping: bool,
    resume_after_quality: Arc<AtomicBool>,
    startup_capture_pending: bool,
    hotkeys: Option<crate::platform::HotkeyManager>,
}

impl MedalApp {
    pub fn new(cc: &eframe::CreationContext<'_>, background: bool) -> Self {
        let config_result = Config::load();
        let (config, config_error) = match config_result {
            Ok(config) => (config, None),
            Err(error) => (Config::default(), Some(error)),
        };
        let mut app = Self::with_config(&cc.egui_ctx, config);
        match crate::platform::tray::Tray::install(cc, background && config_error.is_none()) {
            Ok(tray) => app.tray = Some(tray),
            Err(error) => app.notify(error, true),
        }
        if config_error.is_none() {
            let first_run = !app.config.startup_initialized;
            match crate::platform::startup::initialize(first_run) {
                Ok(enabled) => {
                    app.startup_enabled = enabled;
                    if first_run {
                        app.config.startup_initialized = true;
                        app.persist();
                    }
                }
                Err(error) => app.notify(error, true),
            }
        }
        if let Some(error) = config_error {
            app.notify(error, true);
        } else if !app.setup.is_active() && app.config.follow_medal_microphone {
            let previous = app.config.capture.microphone.clone();
            app.sync_microphone(false);
            if previous != app.config.capture.microphone {
                app.persist();
            }
        }
        app
    }

    fn with_config(ctx: &egui::Context, config: Config) -> Self {
        theme::setup(ctx);
        let (tx, rx) = mpsc::channel();
        let (preview_tx, preview_rx) = mpsc::sync_channel::<PreviewRequest>(2);
        let preview_rx = Arc::new(std::sync::Mutex::new(preview_rx));
        for _ in 0..2 {
            let requests = preview_rx.clone();
            let worker_tx = tx.clone();
            let worker_ctx = ctx.clone();
            std::thread::spawn(move || {
                loop {
                    let request = {
                        let Ok(receiver) = requests.lock() else { break };
                        let Ok(request) = receiver.recv() else { break };
                        request
                    };
                    let path = &request.path;
                    let duration = if request.needs_duration {
                        path.metadata()
                            .ok()
                            .filter(library::available_locally)
                            .and_then(|_| library::probe_clip(path).ok())
                            .map(|probe| probe.duration_seconds)
                    } else {
                        None
                    };
                    let thumbnail = library::thumbnail(path).ok();
                    let image = thumbnail
                        .and_then(|path| image::open(path).ok())
                        .map(|image| {
                            let image = if image.width() > 640 || image.height() > 640 {
                                image.thumbnail(640, 640)
                            } else {
                                image
                            };
                            let rgba = image.into_rgba8();
                            egui::ColorImage::from_rgba_unmultiplied(
                                [rgba.width() as usize, rgba.height() as usize],
                                rgba.as_raw(),
                            )
                        });
                    if worker_tx
                        .send(BackgroundEvent::Preview(request, image, duration))
                        .is_err()
                    {
                        break;
                    }
                    worker_ctx.request_repaint();
                }
            });
        }
        let recorder = Recorder::new();
        let medal_bridge = MedalBridge::new();
        let engine_mode = Arc::new(AtomicBool::new(config.use_medal_engine));
        let clip_sound = Arc::new(AtomicBool::new(config.clip_sound));
        let clip_cue = crate::platform::ClipSound::new(config.clip_sound_volume);
        let resume_after_quality = Arc::new(AtomicBool::new(false));
        let hotkeys = {
            let cue = clip_cue.clone();
            let trigger = routed_save_trigger(
                recorder.save_trigger(),
                medal_bridge.save_trigger(),
                engine_mode.clone(),
                resume_after_quality.clone(),
                clip_sound.clone(),
                move || cue.play(),
            );
            crate::platform::HotkeyManager::new(trigger).ok()
        };
        let setup = onboarding::Setup::for_launch(&config);
        let hotkey_available = !setup.is_active()
            && hotkeys
                .as_ref()
                .is_some_and(|manager| manager.set_hotkey(&config.hotkey).is_ok());
        theme::set_accent(ctx, config.accent_rgb);
        ctx.set_zoom_factor(config.ui_scale);
        let mut app = Self {
            tray: None,
            startup_enabled: false,
            startup_checked: false,
            startup_capture_pending: !setup.is_active(),
            deletion: deletion::Deletion::default(),
            selection: None,
            setup,
            oauth: oauth::OAuth::default(),
            auth: AuthClient::new(library::app_data_dir()),
            config,
            albums: albums::Albums::load(),
            online: online::Online::default(),
            share: share::Sharing::default(),
            page: Page::Library,
            capture_section: CaptureSection::default(),
            track_picker: audio_settings::TrackPicker::default(),
            clip_key: key_picker::Picker::default(),
            settings_section: SettingsSection::default(),
            window_scale: 0.0,
            recorder,
            medal_bridge,
            engine_mode,
            clip_sound,
            clip_cue,
            clips: Vec::new(),
            search: String::new(),
            game_filter: String::new(),
            sort: browser::Sort::default(),
            games: Vec::new(),
            large_cards: false,
            visible: Vec::new(),
            filter_dirty: true,
            loading: false,
            refresh_pending: false,
            last_scan: None,
            encoder: String::new(),
            notice: None,
            saved_clip: None,
            tx,
            rx,
            preview_tx,
            preview_pending: HashSet::new(),
            textures: HashMap::new(),
            viewer: None,
            fullscreen: false,
            volume: 0.8,
            unmuted_volume: 0.8,
            identifier: String::new(),
            password: String::new(),
            password_visible: false,
            mfa_code: String::new(),
            mfa_recovery: false,
            mfa_supported: true,
            exporting: false,
            registrations: 0,
            copying_video: false,
            folder_dialog: false,
            hotkey_available,
            last_hotkey_attempt: Instant::now(),
            capture_starting: false,
            capture_stopping: false,
            resume_after_quality,
            hotkeys,
        };
        if !app.setup.is_active() {
            app.refresh(ctx);
        }
        app
    }

    fn notify(&mut self, message: impl Into<String>, error: bool) {
        let message = message.into();
        if let Some((previous, true, shown)) = &self.notice
            && (previous == &message || !error && shown.elapsed() < Duration::from_secs(2))
        {
            return;
        }
        self.saved_clip = None;
        self.notice = Some((message, error, Instant::now()));
    }

    fn register_recording(&mut self, ctx: &egui::Context, path: &std::path::Path) {
        if !self.config.register_medal_clips
            || !library::medal_clip_directory()
                .is_some_and(|clips| path.parent() == Some(clips.as_path()))
        {
            return;
        }
        let account = self.auth.user.as_ref().map(|user| user.id.clone());
        let path = path.to_owned();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let result = std::thread::Builder::new()
            .name("kidal-medal-library".into())
            .spawn(move || {
                let result = crate::medal_registration::register(&path, account.as_deref());
                let _ = tx.send(BackgroundEvent::Registered(result));
                ctx.request_repaint();
            });
        if result.is_ok() {
            self.registrations += 1;
        } else {
            self.notify("Clip saved. Couldn’t start the Medal library update.", true);
        }
    }

    fn clip_saved(&mut self, ctx: &egui::Context, path: PathBuf) {
        self.register_recording(ctx, &path);
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        self.notify(format!("Clip saved · {name}"), false);
        if matches!(self.notice, Some((_, false, _))) {
            self.saved_clip = Some(path);
        }
        self.refresh(ctx);
    }

    fn persist(&mut self) {
        if let Err(error) = self.config.save() {
            self.notify(error, true);
        }
    }

    fn refresh(&mut self, ctx: &egui::Context) {
        if self.loading {
            self.refresh_pending = true;
            return;
        }
        self.loading = true;
        self.last_scan = Some(Instant::now());
        let config = self.config.clone();
        let account = self.auth.user.as_ref().map(|u| u.id.clone());
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let catalog = account
                .as_deref()
                .map_or(Ok(None), |id| library::favorites::read(&config, id));
            let clips =
                library::scan_library(&config, catalog.as_ref().ok().and_then(Option::as_ref));
            let _ = tx.send(BackgroundEvent::Library {
                account,
                catalog,
                clips,
            });
            ctx.request_repaint();
        });
    }

    fn choose_folder(&mut self, ctx: &egui::Context, output: bool) {
        if self.folder_dialog {
            return;
        }
        self.folder_dialog = true;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let path = rfd::FileDialog::new()
                .set_title(if output {
                    "Save clips to…"
                } else {
                    "Add a video folder"
                })
                .pick_folder();
            let _ = tx.send(if output {
                BackgroundEvent::OutputFolder(path)
            } else {
                BackgroundEvent::Imported(path)
            });
            ctx.request_repaint();
        });
    }

    fn request_preview(&mut self, clip: &Clip) {
        if self.preview_pending.contains(&clip.path) || self.textures.contains_key(&clip.path) {
            return;
        }
        let request = PreviewRequest {
            path: clip.path.clone(),
            version: clip.version.clone(),
            needs_duration: clip.duration_seconds <= 0.0,
        };
        if self.preview_tx.try_send(request).is_ok() {
            self.preview_pending.insert(clip.path.clone());
        }
    }

    fn update_library(&mut self, mut clips: Vec<Clip>) {
        let previous: HashMap<_, _> = self.clips.iter().map(|clip| (&clip.path, clip)).collect();
        let mut unchanged = HashSet::new();
        for clip in &mut clips {
            if let Some(old) = previous.get(&clip.path)
                && old.version.is_some()
                && old.version == clip.version
            {
                unchanged.insert(&clip.path);
                if clip.duration_seconds <= 0.0 {
                    clip.duration_seconds = old.duration_seconds;
                }
            }
        }
        self.textures
            .retain(|path, (texture, _)| texture.is_some() && unchanged.contains(path));
        if let Some(selection) = &mut self.selection {
            selection.retain_unchanged(&unchanged);
        }
        self.games = clips.iter().map(|c| c.game.clone()).collect();
        self.games.sort();
        self.games.dedup();
        if !self.games.contains(&self.game_filter)
            && !self
                .online
                .favorite_clips()
                .iter()
                .any(|clip| clip.game == self.game_filter)
        {
            self.game_filter.clear();
        }
        self.clips = clips;
        self.update_favorite_flags();
        self.share.invalidate_index();
        self.visible = self.filtered_indices();
        self.filter_dirty = false;
    }

    fn poll(&mut self, ctx: &egui::Context) {
        self.poll_local_deletions(ctx);
        if self.clip_cue.take_error() {
            self.notify(
                "Could not play the clip sound. Check your Windows audio output.",
                true,
            );
        }
        if !self.hotkey_available
            && !self.setup.is_active()
            && !self.clip_key.listening()
            && !self.track_picker.talk_key.listening()
            && self.last_hotkey_attempt.elapsed() >= Duration::from_secs(8)
            && let Some(manager) = &self.hotkeys
        {
            self.last_hotkey_attempt = Instant::now();
            self.hotkey_available = manager.set_hotkey(&self.config.hotkey).is_ok();
        }
        if self
            .last_scan
            .is_some_and(|t| t.elapsed() >= Duration::from_secs(20))
            && !self.loading
            && self.viewer.is_none()
            && (self.page == Page::Favorites
                || self.page == Page::Library && !self.online.cloud_library)
            && !self.setup.is_active()
            && ctx.input(|i| i.focused)
        {
            self.refresh(ctx);
        }
        while let Ok(event) = self.rx.try_recv() {
            match event {
                BackgroundEvent::Library {
                    account,
                    catalog,
                    clips,
                } => {
                    self.loading = false;
                    if account.as_deref() == self.auth.user.as_ref().map(|u| u.id.as_str()) {
                        self.online.accept_favorite_catalog(catalog);
                    }
                    match clips {
                        Ok(clips) => self.update_library(clips),
                        Err(error) => self.notify(error, true),
                    }
                    if std::mem::take(&mut self.refresh_pending) {
                        self.refresh(ctx);
                    }
                }
                BackgroundEvent::Preview(request, image, duration) => {
                    self.preview_pending.remove(&request.path);
                    let Some(clip) = self.clips.iter_mut().find(|c| request.matches(c)) else {
                        continue;
                    };
                    let path = request.path;
                    if let Some(duration) = duration {
                        clip.duration_seconds = duration;
                    }
                    if self.textures.len() >= 96
                        && let Some(oldest) = self
                            .textures
                            .iter()
                            .min_by_key(|(_, (_, frame))| *frame)
                            .map(|(key, _)| key.clone())
                    {
                        self.textures.remove(&oldest);
                    }
                    let texture = image.map(|image| {
                        ctx.load_texture(
                            path.to_string_lossy(),
                            image,
                            egui::TextureOptions::LINEAR,
                        )
                    });
                    self.textures
                        .insert(path, (texture, ctx.cumulative_frame_nr()));
                }
                BackgroundEvent::Imported(path) => {
                    self.folder_dialog = false;
                    if let Some(path) = path
                        && !self.config.import_directories.contains(&path)
                    {
                        self.config.import_directories.push(path);
                        if self.setup.is_active() {
                            continue;
                        }
                        self.online.select_cloud_library(false);
                        self.navigate(Page::Library);
                        self.search.clear();
                        self.game_filter.clear();
                        self.persist();
                        self.refresh(ctx);
                    }
                }
                BackgroundEvent::OutputFolder(path) => {
                    self.folder_dialog = false;
                    if let Some(path) = path {
                        if let Err(error) = library::validate_output_directory(&path) {
                            self.notify(error, true);
                            continue;
                        }
                        self.config.set_capture_directory(path);
                        if self.setup.is_active() {
                            continue;
                        }
                        self.persist();
                        self.refresh(ctx);
                    }
                }
                BackgroundEvent::Registered(result) => {
                    self.registrations = self.registrations.saturating_sub(1);
                    if let Err(error) = result {
                        self.notify(format!("Clip saved locally. {error}"), true);
                    }
                }
                BackgroundEvent::Exported(result) => {
                    self.exporting = false;
                    match result {
                        Ok(path) => {
                            self.register_recording(ctx, &path);
                            self.notify(
                                format!(
                                    "Copy saved · {}",
                                    path.file_name().unwrap_or_default().to_string_lossy()
                                ),
                                false,
                            );
                            self.refresh(ctx);
                        }
                        Err(error) => self.notify(error, true),
                    }
                }
                BackgroundEvent::EditedForSharing(original, result) => {
                    self.exporting = false;
                    match result {
                        Ok(path) => {
                            self.register_recording(ctx, &path);
                            if self
                                .viewer
                                .as_ref()
                                .is_some_and(|viewer| viewer.path() == original)
                            {
                                let original_clip = self
                                    .clips
                                    .iter()
                                    .find(|clip| clip.path == original)
                                    .cloned();
                                self.open_share(path);
                                if let Some(clip) = original_clip {
                                    self.share.suggest_clip(&clip);
                                }
                            } else {
                                self.notify("Edited copy saved to your library.", false);
                            }
                            self.refresh(ctx);
                        }
                        Err(error) => self.notify(error, true),
                    }
                }
                BackgroundEvent::Copied(result) => {
                    self.copying_video = false;
                    match result {
                        Ok(prepared) => match crate::platform::copy_clip_file(prepared.path()) {
                            Ok(()) => {
                                self.notify("Video copied. Paste it into a chat or folder.", false)
                            }
                            Err(error) => self.notify(error, true),
                        },
                        Err(error) => self.notify(error, true),
                    }
                }
            }
        }
        self.share.poll(ctx);
        if self.share.take_refresh() {
            self.refresh_online(ctx);
        }
        self.poll_online(ctx);
        for event in self.recorder.poll_events() {
            if self.config.use_medal_engine && !matches!(&event, RecorderEvent::Saved(_)) {
                continue;
            }
            match event {
                RecorderEvent::Starting => self.capture_starting = true,
                RecorderEvent::Recovering {
                    delay_seconds,
                    encoder_error,
                } => {
                    self.capture_starting = true;
                    if !self.capture_stopping {
                        let message = if let Some(error) = encoder_error {
                            format!("{error} Switching to the fallback recorder…")
                        } else if delay_seconds == 0 {
                            "Capture stalled. Restarting the replay buffer…".to_owned()
                        } else {
                            format!("Capture stalled. Retrying in {delay_seconds} s…")
                        };
                        self.notify(message, false);
                    }
                }
                RecorderEvent::Started { encoder } => {
                    self.capture_starting = false;
                    self.encoder = encoder;
                    if !self.capture_stopping {
                        self.notify("Capture started. Use your shortcut to save a clip.", false);
                    }
                }
                RecorderEvent::Stopped => self.capture_stopped("Capture stopped."),
                RecorderEvent::Saved(path) => self.clip_saved(ctx, path),
                RecorderEvent::Error(error) => {
                    self.capture_starting = false;
                    self.notify(error, true);
                }
            }
        }
        for event in self.medal_bridge.poll_events() {
            if !self.config.use_medal_engine && !matches!(&event, BridgeEvent::Saved { .. }) {
                continue;
            }
            match event {
                BridgeEvent::Starting => self.capture_starting = true,
                BridgeEvent::Ready => {
                    self.capture_starting = false;
                    self.encoder = "Medal engine connected".into();
                    if !self.capture_stopping {
                        self.notify("Recorder ready. Start a supported game to capture.", false);
                    }
                }
                BridgeEvent::GameStarted { category_id, name } => {
                    self.encoder = format!("Medal · {name}");
                    self.notify(format!("Game detected · {name} ({category_id})"), false);
                }
                BridgeEvent::GameEnded => self.encoder = "Medal engine connected".into(),
                BridgeEvent::Saved { path } => self.clip_saved(ctx, path),
                BridgeEvent::Error(error) => self.notify(error, true),
                BridgeEvent::Disconnected(error) => {
                    self.capture_starting = false;
                    self.notify(error, true);
                }
                BridgeEvent::Stopped => self.capture_stopped("Medal engine stopped."),
            }
        }
        for event in self.auth.poll_events() {
            match event {
                AuthEvent::LoggedIn(user, fresh_login) => {
                    self.oauth.close();
                    self.connect_online(ctx);
                    self.online.creator_follow_pending = fresh_login;
                    self.setup_account_connected();
                    self.notify(format!("Signed in as {}", user.username), false)
                }
                AuthEvent::LoggedOut => {
                    self.oauth.close();
                    self.online = online::Online::default();
                    self.update_favorite_flags();
                    self.share.disconnect();
                    self.medal_bridge.stop();
                    self.notify("Signed out of Kidal on this PC.", false)
                }
                AuthEvent::MfaRequired(factors) => {
                    self.oauth.close();
                    let supports_code = factors.is_empty()
                        || factors.iter().any(|factor| {
                            factor.to_lowercase().contains("totp")
                                || factor.to_lowercase().contains("recovery")
                        });
                    self.mfa_supported = supports_code;
                    self.notify(if supports_code { "Enter your verification code." } else { "This account needs another verification method. Check your sign-in options on Medal." }, !supports_code)
                }
                AuthEvent::ExternalAuthorization { provider, url } => {
                    if let Err(error) = self.oauth.open(&provider, &url) {
                        self.auth.cancel_external_login();
                        self.notify(error, true);
                    }
                }
                AuthEvent::Error(error) => {
                    if !self.auth.is_external_login() {
                        self.oauth.close();
                    }
                    self.notify(error, true);
                }
            }
        }
        self.review_previous_setup();
        self.start_capture_if_requested();
        if self.notice.as_ref().is_some_and(|(_, error, instant)| {
            instant.elapsed()
                > Duration::from_secs(if *error {
                    10
                } else if self.saved_clip.is_some() {
                    8
                } else {
                    4
                })
        }) {
            self.notice = None;
            self.saved_clip = None;
        }
    }

    fn editing_capture_settings(&self) -> bool {
        self.page == Page::Capture
            && self.capture_section == CaptureSection::Quality
            && self.viewer.is_none()
            && !self.online.has_playback()
    }

    fn settings_paused(&self) -> bool {
        self.resume_after_quality.load(Ordering::SeqCst)
    }

    fn sync_capture_settings(&mut self, ctx: &egui::Context) {
        if self.capture_stopping {
            return;
        }
        if self.editing_capture_settings() {
            if self.recording_active() || self.capture_starting {
                self.resume_after_quality.store(true, Ordering::SeqCst);
                self.stop_capture();
                ctx.request_repaint();
            }
        } else if self.resume_after_quality.swap(false, Ordering::SeqCst) {
            if !self.recording_active() && !self.capture_starting {
                self.toggle_capture();
            }
            ctx.request_repaint();
        }
    }

    fn stop_capture(&mut self) {
        self.capture_stopping = true;
        if self.config.use_medal_engine {
            self.medal_bridge.stop();
        } else {
            self.recorder.stop();
        }
    }

    fn capture_stopped(&mut self, message: &str) {
        self.capture_starting = false;
        self.capture_stopping = false;
        self.encoder.clear();
        if !self.settings_paused() {
            self.notify(message, false);
        }
    }

    fn toggle_capture(&mut self) {
        if self.capture_stopping || self.editing_capture_settings() || self.settings_paused() {
            return;
        }
        self.startup_capture_pending = false;
        if self.recording_active() || self.capture_starting {
            self.stop_capture();
        } else {
            let bitrate = if self.config.use_medal_engine {
                self.config.capture.bitrate_mbps
            } else {
                self.config.capture.peak_bitrate()
            };
            let minimum =
                u64::from(bitrate) * 125_000 * u64::from(self.config.capture.duration_seconds) * 3
                    + 512 * 1024 * 1024;
            if let Err(error) = library::require_free_space(&std::env::temp_dir(), minimum)
                .and_then(|_| {
                    library::require_free_space(&self.config.capture.output_directory, minimum)
                })
            {
                self.notify(error, true);
                return;
            }
            self.persist();
            self.capture_starting = true;
            if self.config.use_medal_engine {
                let user = self.auth.recorder_session().map(BridgeUser::from);
                self.medal_bridge.start(
                    self.config.capture.clone(),
                    self.config.hotkey.label(),
                    user,
                );
            } else {
                self.recorder.start(self.config.capture.clone());
            }
        }
    }

    fn recording_active(&self) -> bool {
        self.capture_stopping || self.recorder.is_active() || self.medal_bridge.is_active()
    }

    pub(super) fn copy_video(&mut self, path: PathBuf, ctx: &egui::Context) {
        if self.copying_video {
            return;
        }
        self.copying_video = true;
        self.notify("Preparing the video with its saved audio mix…", false);
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = crate::prepared_clip::PreparedClip::prepare_clipboard(&path);
            let _ = tx.send(BackgroundEvent::Copied(result));
            ctx.request_repaint();
        });
    }

    fn start_capture_if_requested(&mut self) {
        if !self.startup_capture_pending
            || self.editing_capture_settings()
            || self.setup.is_active()
            || self.config.use_medal_engine && self.auth.is_busy()
        {
            return;
        }
        self.startup_capture_pending = false;
        if !self.recording_active() && !self.capture_starting {
            self.toggle_capture();
        }
    }

    fn capture_in_progress(&self) -> bool {
        if self.capture_stopping || self.settings_paused() {
            return false;
        }
        if self.config.use_medal_engine {
            self.medal_bridge.is_capturing()
        } else {
            self.recorder.is_active()
        }
    }

    fn capture_status(&self) -> &str {
        if self.capture_stopping {
            if self.settings_paused() {
                "Pausing capture…"
            } else {
                "Stopping capture…"
            }
        } else if self.settings_paused() {
            "Capture paused"
        } else if self.capture_in_progress() {
            "Recording"
        } else if self.capture_starting {
            "Starting capture…"
        } else if self.recording_active() {
            "Recorder ready"
        } else {
            "Capture off"
        }
    }

    fn replay_buffer(&self) -> Option<ReplayBuffer> {
        (!self.config.use_medal_engine && self.capture_in_progress()).then(|| ReplayBuffer {
            seconds: self.recorder.buffered_seconds(),
            capacity: self.config.capture.duration_seconds,
        })
    }

    fn save_clip(&self) {
        let queued = if self.config.use_medal_engine {
            self.medal_bridge.save_clip()
        } else {
            self.recorder.save_clip()
        };
        if queued && self.config.clip_sound {
            self.clip_cue.play();
        }
    }

    fn can_save(&self) -> bool {
        self.capture_in_progress()
            && self.recorder.can_queue_save()
            && (self.config.use_medal_engine || self.recorder.buffered_seconds() > 0)
    }

    fn capture_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let sections = [
            (CaptureSection::Recording, "Recording"),
            (CaptureSection::Quality, "Video & audio"),
            (CaptureSection::Shortcuts, "Shortcut"),
        ];
        theme::tabs(ui, "Capture", &mut self.capture_section, &sections);
        self.sync_capture_settings(ctx);
        match self.capture_section {
            CaptureSection::Recording => {}
            CaptureSection::Quality => return self.quality_settings(ui),
            CaptureSection::Shortcuts => return self.hotkey_settings(ui),
        }
        let active = self.recording_active() || self.capture_starting;
        let replay = self.replay_buffer();
        theme::surface().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                ui.painter().circle_filled(
                    dot.center(),
                    5.0,
                    if self.capture_in_progress() {
                        RED
                    } else if active {
                        theme::accent()
                    } else {
                        MUTED
                    },
                );
                ui.label(RichText::new(self.capture_status()).font(theme::bold(19.0)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.capture_stopping {
                        ui.spinner();
                        return;
                    }
                    if theme::action(
                        ui,
                        if active { Icon::Stop } else { Icon::Record },
                        if active {
                            "Stop capture"
                        } else {
                            "Start capture"
                        },
                        !active,
                    )
                    .clicked()
                    {
                        self.toggle_capture();
                    }
                    if active {
                        ui.add_enabled_ui(self.can_save(), |ui| {
                            let save = theme::primary(
                                ui,
                                if self.recorder.is_saving() {
                                    "Save again"
                                } else {
                                    "Save clip"
                                },
                            );
                            if save.clicked() {
                                self.save_clip();
                            }
                            if let Some(buffer) = replay {
                                save.on_hover_text(buffer.hint());
                            }
                        });
                    }
                });
            });
            if self.hotkey_available {
                let key = self.config.hotkey.label();
                let length = self.config.capture.duration_seconds;
                let instruction = match replay {
                    Some(buffer) if buffer.seconds == 0 => {
                        format!("Press {key} to save up to {length} s once footage is ready.")
                    }
                    Some(buffer) if !buffer.rolling() => {
                        format!("Press {key} to save the last {} s.", buffer.seconds)
                    }
                    _ => format!("Press {key} to save the last {length} seconds while recording."),
                };
                ui.label(RichText::new(instruction).color(MUTED));
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(
                        RED,
                        format!("{} is unavailable.", self.config.hotkey.label()),
                    );
                    if theme::secondary(ui, "Change shortcut").clicked() {
                        self.capture_section = CaptureSection::Shortcuts;
                    }
                });
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .checkbox(&mut self.config.clip_sound, "Clip sound")
                    .on_hover_text("Play a sound as soon as I clip")
                    .changed()
                {
                    self.clip_sound
                        .store(self.config.clip_sound, Ordering::SeqCst);
                    self.persist();
                }
                ui.add_space(8.0);
                ui.label(RichText::new("Volume").color(MUTED));
                ui.spacing_mut().slider_width = 128.0;
                let volume = ui.add(
                    egui::Slider::new(&mut self.config.clip_sound_volume, 1..=100).suffix("%"),
                );
                if volume.changed() {
                    self.clip_cue.set_volume(self.config.clip_sound_volume);
                }
                if volume.drag_stopped() || (volume.changed() && !volume.dragged()) {
                    self.persist();
                }
                if theme::action(ui, Icon::Speaker, "Preview", false).clicked() {
                    self.clip_cue.play();
                }
            });
            let mic = &self.config.capture.microphone;
            if mic.enabled() {
                let recording = self.capture_in_progress();
                let talking = recording && mic.volume > 0 && mic.held();
                let label = if mic.volume == 0 {
                    "Microphone muted · Volume 0%".to_owned()
                } else if mic.mode == crate::microphone::MicMode::PushToTalk {
                    let key = mic.hotkey.label();
                    if recording {
                        ui.ctx().request_repaint_after(Duration::from_millis(60));
                    }
                    if talking {
                        format!("Microphone on · {key} held")
                    } else {
                        format!("Push to talk · Hold {key} to record your voice")
                    }
                } else {
                    "Microphone · Always on during capture".to_owned()
                };
                ui.label(RichText::new(label).color(if talking { GREEN } else { MUTED }))
                    .on_hover_text(mic.device.as_deref().unwrap_or("Windows default input"));
            }
            ui.horizontal_wrapped(|ui| {
                if let Some(buffer) = replay {
                    ui.label(RichText::new(buffer.description()).color(MUTED))
                        .on_hover_text(buffer.hint());
                } else if self.config.use_medal_engine {
                    ui.label(RichText::new("Medal game recorder").color(MUTED));
                } else {
                    ui.label(
                        RichText::new(format!(
                            "Clip length · {} s",
                            self.config.capture.duration_seconds
                        ))
                        .color(MUTED),
                    );
                }
                if !self.encoder.is_empty() && active {
                    ui.label(RichText::new(&self.encoder).color(GREEN));
                }
            });
            if let Some(buffer) = replay
                && buffer.seconds > 0
                && !buffer.rolling()
            {
                ui.add(
                    egui::ProgressBar::new(buffer.seconds as f32 / buffer.capacity.max(1) as f32)
                        .fill(theme::accent())
                        .desired_height(5.0),
                )
                .on_hover_text(buffer.hint());
            }
        });
        ui.add_space(6.0);
        self.engine_settings(ui);
    }

    fn sync_microphone(&mut self, explicit: bool) {
        let account = self.auth.user.as_ref().map(|user| user.id.as_str());
        match crate::medal_settings::import_microphone(account) {
            Ok(Some(mic)) => self.config.capture.microphone = mic,
            Ok(None) => {
                if explicit {
                    self.config.follow_medal_microphone = false;
                    self.notify(
                        "No microphone settings found in Medal. Choose a microphone here.",
                        true,
                    );
                } else if self.config.capture.microphone.enabled() {
                    self.config.capture.microphone.mode = crate::microphone::MicMode::Off;
                    self.notify(
                        "Microphone off. No local Medal microphone settings were found.",
                        true,
                    );
                }
            }
            Err(error) => {
                self.config.capture.microphone.mode = crate::microphone::MicMode::Off;
                self.notify(format!("Microphone off. {error}"), true);
            }
        }
    }

    fn microphone_panel(&mut self, ui: &mut egui::Ui, active: bool) {
        let previous = self.config.capture.microphone.clone();
        let followed = self.config.follow_medal_microphone;
        ui.add_space(6.0);
        self.microphone_options(ui, active);
        if !followed && self.config.follow_medal_microphone {
            self.sync_microphone(true);
        } else if previous != self.config.capture.microphone {
            self.config.follow_medal_microphone = false;
        }
    }

    fn quality_settings(&mut self, ui: &mut egui::Ui) {
        let active = self.recording_active() || self.capture_starting;
        let before = self.config.capture.clone();
        let followed = self.config.follow_medal_microphone;
        if self.settings_paused() {
            ui.horizontal_wrapped(|ui| {
                if self.capture_stopping {
                    ui.spinner();
                    ui.label(RichText::new("Pausing capture…").color(MUTED));
                } else {
                    ui.label(
                        RichText::new("Capture paused")
                            .font(theme::bold(14.0))
                            .color(theme::accent()),
                    );
                    ui.label(
                        RichText::new(
                            "Leaving this tab starts a fresh replay buffer with your changes.",
                        )
                        .color(MUTED),
                    );
                }
            });
            ui.add_space(6.0);
        }
        if !self.config.use_medal_engine && ui.available_width() >= 980.0 {
            ui.columns(2, |columns| {
                self.video_options(&mut columns[0], active);
                self.microphone_panel(&mut columns[0], active);
                self.audio_options(&mut columns[1], active);
            });
        } else {
            self.video_options(ui, active);
            self.microphone_panel(ui, active);
            if !self.config.use_medal_engine {
                self.audio_options(ui, active);
            }
        }
        if before != self.config.capture || followed != self.config.follow_medal_microphone {
            self.persist();
        }
    }

    fn video_options(&mut self, ui: &mut egui::Ui, active: bool) {
        theme::surface().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let title = if self.config.use_medal_engine {
                "Video & audio"
            } else {
                "Video"
            };
            ui.label(RichText::new(title).font(theme::bold(19.0)));
            ui.add_space(4.0);
            let displays = crate::recorder::capture_displays();
            ui.add_enabled_ui(!active, |ui| {
                egui::Grid::new("capture_quality")
                    .num_columns(2)
                    .spacing(Vec2::new(32.0, 12.0))
                    .show(ui, |ui| {
                        ui.label("Clip length");
                        duration_picker(ui, &mut self.config.capture.duration_seconds);
                        ui.end_row();
                        ui.label("Resolution");
                        egui::ComboBox::from_id_salt("resolution")
                            .selected_text(resolution_label(self.config.capture.height))
                            .width(200.0)
                            .show_ui(ui, |ui| {
                                for height in [0, 720, 1080, 1440, 2160] {
                                    ui.selectable_value(
                                        &mut self.config.capture.height,
                                        height,
                                        resolution_label(height),
                                    );
                                }
                            });
                        ui.end_row();
                        ui.label("Frame rate");
                        frame_rate_picker(ui, &mut self.config.capture.fps);
                        ui.end_row();
                        ui.label(if self.config.use_medal_engine {
                            "Bitrate"
                        } else {
                            "Target bitrate"
                        });
                        ui.add(
                            egui::Slider::new(&mut self.config.capture.bitrate_mbps, 2..=80)
                                .suffix(" Mbps"),
                        );
                        ui.end_row();
                        if !self.config.use_medal_engine {
                            ui.label("Display");
                            display_picker(
                                ui,
                                &mut self.config.capture.display_index,
                                &displays,
                                275.0,
                            );
                            ui.end_row();
                        } else {
                            ui.label("System audio");
                            ui.add_enabled(
                                crate::recorder::AUDIO_SUPPORTED,
                                egui::Checkbox::new(
                                    &mut self.config.capture.capture_audio,
                                    "Record computer audio",
                                ),
                            );
                            ui.end_row();
                        }
                    });
            });
            ui.add_space(12.0);
            if !self.config.use_medal_engine {
                let capture = &mut self.config.capture;
                bitrate_summary(ui, capture, &displays, active);
            }
        });
    }

    fn engine_settings(&mut self, ui: &mut egui::Ui) {
        theme::surface().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Recorder").font(theme::bold(19.0)));
            let active = self.recording_active() || self.capture_starting;
            let previous = self.config.use_medal_engine;
            ui.add_enabled_ui(!active, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(&mut self.config.use_medal_engine, false, "Desktop");
                    ui.selectable_value(&mut self.config.use_medal_engine, true, "Medal games (experimental)");
                });
            });
            if previous != self.config.use_medal_engine {
                self.engine_mode.store(self.config.use_medal_engine, Ordering::SeqCst);
                self.persist();
            }
            ui.add_space(8.0);
            if !self.config.use_medal_engine {
                if self.config.capture.capture_audio && self.config.capture.separate_audio {
                    audio_settings::track_list(ui, &self.config.capture);
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("{}    •    {} fps    •    {} Mbps    •    {}",
                        resolution_label(self.config.capture.height), self.config.capture.fps, self.config.capture.bitrate_mbps,
                        audio_settings::summary(&self.config.capture)
                    )).font(theme::bold(14.0)));
                    if theme::secondary(ui, "Video & audio").clicked() {
                        self.capture_section = CaptureSection::Quality;
                    }
                });
                return;
            }
            ui.add(egui::Label::new(RichText::new("Uses the installed Medal recorder and game plugins. Close Medal Desktop before starting this mode. Game and audio support depend on Medal. Use native capture for separate tracks.").size(12.0).color(MUTED)).wrap());
            if self.auth.user.is_none() {
                ui.label(RichText::new("Sign in from Profile to check your account permissions.").size(12.0).color(theme::accent()));
            }
        });
    }

    fn clip_shortcut_hint(&self) -> String {
        if self.clip_key.listening() {
            "Press a key or combination. Esc cancels.".into()
        } else if self.config.capture.microphone.mode == crate::microphone::MicMode::PushToTalk
            && self.config.capture.microphone.hotkey == self.config.hotkey
        {
            "This key also turns on your microphone. Choose a different shortcut.".into()
        } else if !self.setup.is_active() && !self.hotkey_available {
            "Shortcut unavailable. Choose a different key or retry.".into()
        } else {
            format!(
                "Press {} to save the last {} seconds.",
                self.config.hotkey.label(),
                self.config.capture.duration_seconds
            )
        }
    }

    fn clip_shortcut_control(&mut self, ui: &mut egui::Ui) {
        let previous = self.config.hotkey.clone();
        self.clip_key
            .show(ui, &mut self.config.hotkey, self.hotkeys.as_ref());
        if self.setup.is_active() {
            return;
        }
        let retry = !self.hotkey_available && theme::secondary(ui, "Retry").clicked();
        if self.config.hotkey != crate::platform::Hotkey::default()
            && theme::secondary(ui, "Reset to F3").clicked()
        {
            self.config.hotkey = crate::platform::Hotkey::default();
        }
        if !retry && previous == self.config.hotkey {
            return;
        }
        let result = self
            .hotkeys
            .as_ref()
            .ok_or_else(|| "Could not start the shortcut service.".into())
            .and_then(|manager| manager.set_hotkey(&self.config.hotkey));
        match result {
            Ok(()) => {
                self.hotkey_available = true;
                self.persist();
                self.notify(
                    format!("Shortcut updated · {}", self.config.hotkey.label()),
                    false,
                );
            }
            Err(error) => {
                self.config.hotkey = previous;
                self.notify(error, true);
            }
        }
    }

    fn hotkey_settings(&mut self, ui: &mut egui::Ui) {
        theme::surface().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Clip shortcut").font(theme::bold(19.0)));
            ui.label(
                RichText::new("Click the shortcut and press a new key. It works even when Kidal is minimized.").color(MUTED),
            );
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| self.clip_shortcut_control(ui));
            let color = if self.clip_key.listening() {
                theme::accent()
            } else if self.hotkey_available {
                MUTED
            } else {
                RED
            };
            ui.label(RichText::new(self.clip_shortcut_hint()).color(color));
        });
    }
}

impl eframe::App for MedalApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let scale = ctx.pixels_per_point();
        if self.window_scale != scale {
            self.window_scale = scale;
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(Vec2::new(
                1000.0, 680.0,
            )));
        }
        self.oauth.begin_frame();
        self.render(ctx);
        self.clip_key.finish_pass(ctx);
        self.track_picker.talk_key.finish_pass(ctx);
        if let Err(error) = self.oauth.sync(frame, ctx, self.auth.is_external_login()) {
            self.notify(error, true);
        }
    }
}

fn format_duration(seconds: f64) -> String {
    let seconds = seconds.max(0.0).round() as u64;
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

fn routed_save_trigger(
    native: Box<dyn Fn() -> bool + Send>,
    compatible: Box<dyn Fn() -> bool + Send>,
    mode: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    sound: Arc<AtomicBool>,
    play: impl Fn() + Send + 'static,
) -> Box<dyn Fn() + Send> {
    Box::new(move || {
        if paused.load(Ordering::SeqCst) {
            return;
        }
        let queued = if mode.load(Ordering::SeqCst) {
            compatible()
        } else {
            native()
        };
        if queued && sound.load(Ordering::SeqCst) {
            play();
        }
    })
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1_073_741_824 {
        format!("{:.1} GB", bytes as f64 / 1_073_741_824.0)
    } else {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    }
}

fn duration_picker(ui: &mut egui::Ui, duration: &mut u32) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        for seconds in CaptureSettings::DURATIONS {
            ui.selectable_value(duration, seconds, format!("{seconds} s"));
        }
    });
}

fn frame_rate_picker(ui: &mut egui::Ui, fps: &mut u32) {
    ui.horizontal(|ui| {
        ui.selectable_value(fps, 30, "30 FPS");
        ui.selectable_value(fps, 60, "60 FPS");
    });
}

fn display_picker(ui: &mut egui::Ui, selected: &mut u32, displays: &[CaptureDisplay], width: f32) {
    let label = |index: usize| {
        let name = if index == 0 {
            "Display 1 (primary)".to_owned()
        } else {
            format!("Display {}", index + 1)
        };
        match displays.get(index) {
            Some(display) => format!("{name} · {} × {}", display.width, display.height),
            None => format!("{name} · unavailable"),
        }
    };
    egui::ComboBox::from_id_salt("display")
        .width(width)
        .selected_text(label(*selected as usize))
        .show_ui(ui, |ui| {
            for index in 0..displays.len() {
                ui.selectable_value(selected, index as u32, label(index));
            }
        });
}

fn bitrate_summary(
    ui: &mut egui::Ui,
    capture: &mut CaptureSettings,
    displays: &[CaptureDisplay],
    locked: bool,
) {
    let display_height = displays
        .get(capture.display_index as usize)
        .map_or(1080, |display| display.height);
    let height = if capture.height == 0 {
        display_height
    } else {
        capture.height.min(display_height)
    };
    let recommended = CaptureSettings::recommended_bitrate(height, capture.fps);
    let size = (capture.bitrate_mbps * capture.duration_seconds).div_ceil(8);
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!("About {size} MB per clip"))
                .size(13.0)
                .color(MUTED),
        )
        .on_hover_text(format!(
            "Video can peak at {} Mbps during fast action. Audio adds a little extra.",
            capture.peak_bitrate()
        ));
        if capture.bitrate_mbps == recommended {
            ui.label(
                RichText::new("·  Recommended quality")
                    .size(13.0)
                    .color(MUTED),
            );
        } else if ui
            .add_enabled(
                !locked,
                egui::Button::new(format!("Use recommended · {recommended} Mbps")),
            )
            .clicked()
        {
            capture.bitrate_mbps = recommended;
        }
    });
}

fn resolution_label(height: u32) -> String {
    if height == 0 {
        "Native resolution".into()
    } else {
        format!("{height}p")
    }
}
