mod games;

use super::*;
use crate::medal_api::{ApiClient, Privacy, UploadProgress};
use crate::{medal_links, platform};
use serde::{Deserialize, Serialize};
use std::path::Path;
use url::Url;

type Lookup = Result<Option<String>, String>;
type LibraryLinks = Result<HashMap<PathBuf, String>, String>;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct FileVersion {
    size: u64,
    modified_seconds: u64,
    modified_nanos: u32,
    #[serde(default)]
    mix_revision: Option<u64>,
}

impl FileVersion {
    fn read(path: &Path) -> Result<Self, String> {
        let metadata = path
            .metadata()
            .map_err(|_| "This clip is no longer available.".to_owned())?;
        if !metadata.is_file() || !library::available_locally(&metadata) {
            return Err("Download this clip to your PC before uploading it.".into());
        }
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .ok_or_else(|| "Could not identify this version of the clip.".to_owned())?;
        Ok(Self {
            size: metadata.len(),
            modified_seconds: modified.as_secs(),
            modified_nanos: modified.subsec_nanos(),
            mix_revision: crate::editor::saved_mix_revision(path)?,
        })
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct UploadRecord {
    account_id: String,
    path: PathBuf,
    version: FileVersion,
    content_id: String,
    url: Option<String>,
    title: String,
    category_id: String,
    private: bool,
}

struct PublishedClip {
    id: String,
    share_url: Option<String>,
    story_result: Option<Result<(), String>>,
}

enum UploadEvent {
    Progress(UploadProgress),
    Finished(Result<PublishedClip, String>),
}

struct UploadJob {
    record: UploadRecord,
    receiver: Receiver<UploadEvent>,
    progress: Option<UploadProgress>,
}

struct UploadOutcome {
    path: PathBuf,
    message: String,
    url: Option<String>,
    error: bool,
}

#[derive(Default)]
pub(super) struct Sharing {
    path: Option<PathBuf>,
    job: Option<Receiver<Lookup>>,
    url: String,
    problem: Option<String>,
    publish_problem: Option<String>,
    private: bool,
    links: HashMap<PathBuf, String>,
    local_links: HashMap<PathBuf, String>,
    deleted_ids: HashSet<String>,
    link_job: Option<Receiver<LibraryLinks>>,
    index_error: Option<String>,
    indexed: bool,
    search: String,
    title: String,
    category_id: String,
    suggested_game: String,
    games: games::GamePicker,
    show_links: bool,
    choosing_clip: bool,
    clip_search: String,
    story: bool,
    account_id: Option<String>,
    records: Vec<UploadRecord>,
    journal_loaded: bool,
    journal_error: Option<String>,
    upload: Option<UploadJob>,
    outcome: Option<UploadOutcome>,
    refresh_needed: bool,
}

impl Sharing {
    pub(super) fn is_uploading(&self) -> bool {
        self.upload.is_some()
    }

    pub(super) fn is_updating_clip(&self, id: &str) -> bool {
        self.upload
            .as_ref()
            .is_some_and(|job| job.record.content_id == id)
    }

    pub(super) fn take_refresh(&mut self) -> bool {
        std::mem::take(&mut self.refresh_needed)
    }

    pub(super) fn album_links_ready(&mut self, account: &str, clips: &[Clip]) -> bool {
        self.bind_account(Some(account.to_owned()));
        if !self.indexed {
            self.index(clips);
        }
        self.link_job.is_none()
    }

    pub(super) fn album_content_id(&self, path: &Path) -> Option<String> {
        let version = FileVersion::read(path).ok()?;
        let link = self.link_for_version(path, Some(&version))?;
        let url = Url::parse(&link).ok()?;
        let id = url.path_segments()?.rfind(|part| !part.is_empty())?;
        (!self.deleted_ids.contains(id)).then(|| id.to_owned())
    }

    pub(super) fn invalidate_index(&mut self) {
        self.indexed = false;
        self.link_job = None;
    }

    pub(super) fn refresh_mix_link(&mut self, path: &Path) {
        let version = FileVersion::read(path).ok();
        let url = self.link_for_version(path, version.as_ref());
        if self.path.as_deref() == Some(path) {
            self.url = url.clone().unwrap_or_default();
        }
        if let Some(url) = url {
            self.links.insert(path.to_owned(), url);
        } else {
            self.links.remove(path);
        }
    }

    pub(super) fn disconnect(&mut self) {
        if !self.is_uploading() {
            *self = Self::default();
        }
    }

    fn load_history(&mut self, journal: &Path) {
        if !self.journal_loaded {
            self.journal_loaded = true;
            match read_records(journal) {
                Ok(records) => self.records = records,
                Err(error) => self.journal_error = Some(error),
            }
        }
    }

    pub(super) fn forget_deleted_clip(&mut self, account: &str, id: &str) {
        self.remove_publication(account, id, &journal_path());
    }

    fn remove_publication(&mut self, account: &str, id: &str, journal: &Path) {
        self.load_history(journal);
        let count = self.records.len();
        self.records
            .retain(|record| record.account_id != account || record.content_id != id);
        if self.records.len() != count
            && let Err(error) = write_records(journal, &self.records)
        {
            self.journal_error = Some(error);
        }
        self.deleted_ids.insert(id.to_owned());
        let deleted = |link: &str| deleted_link(link, &self.deleted_ids);
        self.links.retain(|_, url| !deleted(url));
        self.local_links.retain(|_, url| !deleted(url));
        if deleted(&self.url) {
            self.url.clear();
        }
        if self
            .outcome
            .as_ref()
            .and_then(|outcome| outcome.url.as_deref())
            .is_some_and(deleted)
        {
            self.outcome = None;
        }
    }

    fn bind_account(&mut self, account_id: Option<String>) {
        let changed = self.account_id != account_id;
        if changed {
            self.account_id = account_id;
            self.outcome = None;
            self.publish_problem = None;
        }
        if self.account_id.is_some() && !self.journal_loaded {
            self.load_history(&journal_path());
        } else if !changed {
            return;
        }
        if changed {
            self.private = true;
            self.story = false;
            if let Some(record) = self
                .path
                .as_deref()
                .and_then(|path| self.selected_record(path))
                .cloned()
            {
                self.title = record.title;
                self.category_id = record.category_id;
                self.private = record.private;
            }
        }
        self.merge_published_links();
    }

    fn merge_published_links(&mut self) {
        self.merge_links_with_versions(|path| FileVersion::read(path).ok());
    }

    fn merge_links_with_versions(&mut self, mut version: impl FnMut(&Path) -> Option<FileVersion>) {
        let mut versions = HashMap::new();
        self.links.clear();
        for (path, url) in &self.local_links {
            let current = versions.entry(path).or_insert_with(|| version(path));
            if current
                .as_ref()
                .is_some_and(|version| version.mix_revision.is_none())
                && let Some(url) = clip_link(url)
            {
                self.links.insert(path.clone(), url);
            }
        }
        for record in &self.records {
            if self.account_id.as_deref() == Some(&record.account_id)
                && let Some(url) = record.url.as_deref().and_then(clip_link)
                && versions
                    .entry(&record.path)
                    .or_insert_with(|| version(&record.path))
                    .as_ref()
                    == Some(&record.version)
            {
                self.links.insert(record.path.clone(), url);
            }
        }
        self.url = self
            .path
            .as_ref()
            .and_then(|path| self.links.get(path))
            .cloned()
            .unwrap_or_default();
    }

    fn selected_record(&self, path: &Path) -> Option<&UploadRecord> {
        let version = FileVersion::read(path).ok()?;
        self.record_for_version(path, &version)
    }

    fn record_for_version(&self, path: &Path, version: &FileVersion) -> Option<&UploadRecord> {
        self.records.iter().rev().find(|record| {
            self.account_id.as_deref() == Some(&record.account_id)
                && record.path == path
                && &record.version == version
        })
    }

    fn link_for_version(&self, path: &Path, version: Option<&FileVersion>) -> Option<String> {
        let version = version?;
        if let Some(url) = self
            .record_for_version(path, version)
            .and_then(|record| record.url.as_deref())
            .and_then(clip_link)
        {
            return Some(url);
        }
        if version.mix_revision.is_none() {
            return self.local_links.get(path).and_then(|link| clip_link(link));
        }
        None
    }

    fn save_record(&mut self, record: UploadRecord) {
        if record.content_id.is_empty() {
            return;
        }
        if let Some(index) = self.records.iter().position(|old| {
            old.account_id == record.account_id
                && old.path == record.path
                && old.version == record.version
        }) {
            self.records[index] = record;
        } else {
            self.records.push(record);
        }
        if let Err(error) = write_records(&journal_path(), &self.records) {
            self.journal_error = Some(error);
        }
    }

    fn start_upload(
        &mut self,
        api: Arc<ApiClient>,
        account_id: String,
        path: PathBuf,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        if self.is_uploading() {
            return Err("Wait for the current upload to finish.".into());
        }
        if self.journal_error.is_some() {
            return Err("Resolve the upload history error before publishing again.".into());
        }
        let version = FileVersion::read(&path)?;
        let requested_version = version.clone();
        let title = self.title.trim().to_owned();
        if title.is_empty() || title.chars().count() > 500 || title.chars().any(char::is_control) {
            return Err("Use a clip title between 1 and 500 characters.".into());
        }
        let category_id = self.category_id.trim().to_owned();
        if category_id.is_empty()
            || category_id.len() > 256
            || !category_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err("Choose a game before publishing.".into());
        }
        let existing_id = self
            .record_for_version(&path, &version)
            .map(|record| record.content_id.clone());
        let private = self.private;
        let story = self.story;
        let (sender, receiver) = mpsc::channel();
        self.upload = Some(UploadJob {
            record: UploadRecord {
                account_id,
                path: path.clone(),
                version,
                content_id: existing_id.clone().unwrap_or_default(),
                url: None,
                title: title.clone(),
                category_id: category_id.clone(),
                private,
            },
            receiver,
            progress: None,
        });
        self.outcome = None;
        self.publish_problem = None;
        let worker_ctx = ctx.clone();
        std::thread::spawn(move || {
            let progress_sender = sender.clone();
            let progress_ctx = worker_ctx.clone();
            let result = prepare_current_version(
                &requested_version,
                || FileVersion::read(&path),
                || crate::prepared_clip::PreparedClip::prepare(&path),
            )
            .and_then(|prepared| {
                api.upload_clip(
                    prepared.path(),
                    &title,
                    &category_id,
                    if private {
                        Privacy::Unlisted
                    } else {
                        Privacy::Public
                    },
                    existing_id.as_deref(),
                    move |progress| {
                        let _ = progress_sender.send(UploadEvent::Progress(progress));
                        progress_ctx.request_repaint();
                    },
                )
                .map(|clip| {
                    let story_result =
                        story.then(|| api.add_to_story(std::slice::from_ref(&clip.id)));
                    PublishedClip {
                        id: clip.id,
                        share_url: clip.share_url,
                        story_result,
                    }
                })
            });
            let _ = sender.send(UploadEvent::Finished(result));
            worker_ctx.request_repaint();
        });
        Ok(())
    }

    fn poll_upload(&mut self, ctx: &egui::Context) {
        let Some(mut job) = self.upload.take() else {
            return;
        };
        loop {
            match job.receiver.try_recv() {
                Ok(UploadEvent::Progress(progress)) => {
                    if let Some(id) = &progress.content_id
                        && job.record.content_id != *id
                    {
                        job.record.content_id = id.clone();
                        self.save_record(job.record.clone());
                    }
                    job.progress = Some(progress);
                }
                Ok(UploadEvent::Finished(result)) => {
                    self.refresh_needed = true;
                    let (message, url, error) = match result {
                        Ok(clip) => {
                            job.record.content_id = clip.id;
                            job.record.url = clip.share_url.as_deref().and_then(clip_link);
                            let url = job.record.url.clone();
                            self.save_record(job.record.clone());
                            self.merge_published_links();
                            match clip.story_result {
                                Some(Err(error)) => (format!("Clip published. Medal could not add it to your story: {error}"), url, true),
                                Some(Ok(())) => ("Clip published and added to your Medal story.".into(), url, false),
                                None if url.is_some() => ("Clip published on Medal. Your share link is ready.".into(), url, false),
                                None => ("Medal accepted the clip but has not returned a share link. Retry to check the same clip.".into(), None, true),
                            }
                        }
                        Err(error) => (error, None, true),
                    };
                    self.outcome = Some(UploadOutcome {
                        path: job.record.path,
                        message,
                        url,
                        error,
                    });
                    return;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.outcome = Some(UploadOutcome { path: job.record.path, message: "The upload stopped unexpectedly. Retry to continue with the same Medal clip.".into(), url: None, error: true });
                    return;
                }
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        self.upload = Some(job);
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    pub(super) fn suggest_clip(&mut self, clip: &Clip) {
        self.title = browser::clip_name(clip);
        self.suggested_game.clone_from(&clip.game);
    }

    fn select(&mut self, path: PathBuf) {
        let (sender, receiver) = mpsc::channel();
        self.path = Some(path.clone());
        self.job = Some(receiver);
        self.url.clear();
        self.problem = None;
        self.publish_problem = None;
        self.title = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        self.category_id.clear();
        self.suggested_game.clear();
        self.games.reset();
        self.show_links = false;
        self.choosing_clip = false;
        self.clip_search.clear();
        self.private = true;
        self.story = false;
        if let Some(record) = self.selected_record(&path).cloned() {
            self.title = record.title;
            self.category_id = record.category_id;
            self.private = record.private;
        }
        self.refresh_mix_link(&path);
        std::thread::spawn(move || {
            let _ = sender.send(medal_links::lookup(&path));
        });
    }

    fn index(&mut self, clips: &[Clip]) {
        if self.link_job.is_some() {
            return;
        }
        let paths = clips.iter().map(|c| c.path.clone()).collect::<Vec<_>>();
        let (sender, receiver) = mpsc::channel();
        self.link_job = Some(receiver);
        self.index_error = None;
        self.indexed = true;
        std::thread::spawn(move || {
            let _ = sender.send(medal_links::lookup_many(&paths));
        });
    }

    pub(super) fn poll(&mut self, ctx: &egui::Context) {
        self.poll_upload(ctx);
        if let Some(job) = &self.link_job {
            match job.try_recv() {
                Ok(result) => {
                    self.link_job = None;
                    match result {
                        Ok(mut links) => {
                            links.retain(|_, url| !deleted_link(url, &self.deleted_ids));
                            self.local_links = links;
                            self.merge_published_links();
                        }
                        Err(message) => self.index_error = Some(message),
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.index_error = Some("Could not read the Medal link index.".into());
                    self.link_job = None;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(100))
                }
            }
        }
        let Some(job) = &self.job else { return };
        match job.try_recv() {
            Ok(Ok(link)) => {
                if let Some(path) = self.path.clone() {
                    if let Some(url) = link.as_deref().and_then(clip_link)
                        && !deleted_link(&url, &self.deleted_ids)
                    {
                        self.local_links.insert(path.clone(), url);
                    } else {
                        self.local_links.remove(&path);
                    }
                    self.refresh_mix_link(&path);
                }
            }
            Ok(Err(message)) => self.problem = Some(message),
            Err(mpsc::TryRecvError::Disconnected) => {
                self.problem = Some("The link lookup stopped. Try again.".into())
            }
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
        }
        self.job = None;
    }

    fn refresh_link(&mut self, path: PathBuf) {
        let (sender, receiver) = mpsc::channel();
        self.job = Some(receiver);
        self.problem = None;
        std::thread::spawn(move || {
            let _ = sender.send(medal_links::lookup(&path));
        });
    }
}

fn prepare_current_version<T>(
    expected: &FileVersion,
    mut read_version: impl FnMut() -> Result<FileVersion, String>,
    prepare: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    if read_version()? != *expected {
        return Err("The clip or its saved audio mix changed. Review it before publishing.".into());
    }
    let prepared = prepare()?;
    if read_version()? != *expected {
        return Err("The clip or its saved audio mix changed. Review it before publishing.".into());
    }
    Ok(prepared)
}

fn journal_path() -> PathBuf {
    library::app_data_dir().join("medal-uploads.json")
}

fn read_records(path: &Path) -> Result<Vec<UploadRecord>, String> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(
            "Could not read Kidal's Medal upload history. Check the settings folder permissions."
                .into(),
        ),
    };
    if !metadata.file_type().is_file() || metadata.len() > 8 * 1024 * 1024 {
        return Err("Kidal's Medal upload history is invalid or too large. Existing uploads remain on Medal.".into());
    }
    serde_json::from_slice(
        &std::fs::read(path).map_err(|_| "Could not read the Medal upload history.".to_owned())?,
    )
    .map_err(|_| {
        "Kidal's Medal upload history is invalid. Existing uploads remain on Medal.".into()
    })
}

fn write_records(path: &Path, records: &[UploadRecord]) -> Result<(), String> {
    let bytes = serde_json::to_vec(records)
        .map_err(|_| "Could not encode the Medal upload history.".to_owned())?;
    library::atomic_write(path, &bytes).map_err(|_| "Could not save your Medal upload history. Keep the Medal clip ID before restarting Kidal.".into())
}

fn deleted_link(raw: &str, deleted_ids: &HashSet<String>) -> bool {
    !deleted_ids.is_empty()
        && Url::parse(raw).is_ok_and(|url| {
            url.path_segments()
                .and_then(|mut segments| segments.rfind(|segment| !segment.is_empty()))
                .is_some_and(|id| deleted_ids.contains(id))
        })
}

fn clip_link(raw: &str) -> Option<String> {
    let url = Url::parse(raw.trim()).ok()?;
    if url.scheme() != "https"
        || url.host_str() != Some("medal.tv")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let parts: Vec<_> = url.path().trim_matches('/').split('/').collect();
    let id = match parts.as_slice() {
        ["games", game, "clips", id] if !game.is_empty() => id,
        ["clips", id] => id,
        _ => return None,
    };
    if id.is_empty()
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return None;
    }
    Some(url.into())
}

impl MedalApp {
    pub(super) fn choose_local_chat_clip(&mut self) {
        self.navigate(Page::Share);
        self.share.show_links = false;
        self.share.choosing_clip = true;
        self.share.clip_search.clear();
        self.notify(
            "Choose a clip and create its Medal link, then select Send in chat.",
            false,
        );
    }

    pub(super) fn open_share(&mut self, path: PathBuf) {
        self.navigate(Page::Share);
        self.fullscreen = false;
        self.share
            .bind_account(self.auth.user.as_ref().map(|user| user.id.clone()));
        self.share.select(path.clone());
        if self.share.selected_record(&path).is_none()
            && let Some(clip) = self.clips.iter().find(|clip| clip.path == path)
        {
            self.share.suggest_clip(clip);
        }
    }

    fn share_thumbnail(&mut self, ui: &mut egui::Ui, path: &Path) {
        let w = ui.available_width().min(560.0);
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(w, w * 9.0 / 16.0), Sense::click_and_drag());
        ui.painter().rect_filled(rect, 9, HOVER);
        if let Some((Some(texture), frame)) = self.textures.get_mut(path) {
            *frame = ui.ctx().cumulative_frame_nr();
            egui::Image::new(&*texture)
                .uv(browser::cover_uv(texture.size_vec2(), rect.size()))
                .corner_radius(9)
                .paint_at(ui, rect);
        } else if !self.textures.contains_key(path)
            && let Some(clip) = self.clips.iter().find(|clip| clip.path == path).cloned()
        {
            self.request_preview(&clip);
        }
        ui.painter()
            .circle_filled(rect.center(), 19.0, Color32::from_black_alpha(165));
        theme::icon(
            ui.painter(),
            Icon::Play,
            Rect::from_center_size(rect.center(), Vec2::splat(18.0)),
            TEXT,
        );
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Err(e) = platform::drag_clip(path)
        {
            self.notify(e, true);
        } else if response.clicked() {
            if let Some(clip) = self.clips.iter().find(|c| c.path == path).cloned() {
                self.open_clip(ui.ctx(), clip, false);
            } else if let Err(e) = platform::open_file(path) {
                self.notify(e, true);
            }
        }
        response
            .on_hover_cursor(egui::CursorIcon::Grab)
            .on_hover_text("Play or drag this video");
    }

    fn chat_link_button(&self, ui: &mut egui::Ui) -> bool {
        self.auth.user.is_some()
            && theme::secondary(ui, "Send in chat")
                .on_hover_text("Choose a conversation and review the link before sending")
                .clicked()
    }

    fn upload_status(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if let Some(job) = &self.share.upload {
            theme::surface().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Uploading to Medal").font(theme::bold(17.0)));
                    ui.add(
                        egui::Label::new(
                            RichText::new(crate::emoji::display_text(&job.record.title))
                                .color(MUTED),
                        )
                        .truncate(),
                    )
                    .on_hover_text(job.record.path.to_string_lossy());
                });
                if let Some(progress) = &job.progress {
                    ui.label(&progress.stage);
                    if progress.total > 0 {
                        ui.add(
                            egui::ProgressBar::new(
                                (progress.sent as f64 / progress.total as f64).clamp(0.0, 1.0)
                                    as f32,
                            )
                            .text(format!(
                                "{} / {}",
                                format_bytes(progress.sent),
                                format_bytes(progress.total)
                            )),
                        );
                    }
                }
                ui.label(
                    RichText::new(
                        "Keep Kidal open. You can browse other clips while this uploads.",
                    )
                    .size(13.0)
                    .color(MUTED),
                );
            });
            ui.add_space(12.0);
        }
        if let Some(outcome) = &self.share.outcome {
            let path = outcome.path.clone();
            let url = outcome.url.clone();
            let message = outcome.message.clone();
            let error = outcome.error;
            theme::surface().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(message).color(if error { RED } else { GREEN }));
                ui.add(
                    egui::Label::new(
                        RichText::new(path.file_name().unwrap_or_default().to_string_lossy())
                            .size(12.0)
                            .color(MUTED),
                    )
                    .truncate(),
                )
                .on_hover_text(path.to_string_lossy());
                ui.horizontal_wrapped(|ui| {
                    if let Some(url) = &url
                        && (self.share.show_links
                            || self.share.choosing_clip
                            || self.share.path.as_ref() != Some(&path)
                            || self.share.url != *url)
                    {
                        if theme::primary(ui, "Copy published link").clicked() {
                            ctx.copy_text(url.clone());
                            self.notify("Medal link copied.", false);
                        }
                        if theme::secondary(ui, "View published clip").clicked() {
                            self.view_medal_link(url, ctx);
                        }
                    }
                    if let Some(url) = &url
                        && self.chat_link_button(ui)
                    {
                        self.prepare_chat_link(url, ctx);
                    }
                    if self.share.path.as_ref() != Some(&path)
                        && theme::secondary(ui, "Select this clip").clicked()
                    {
                        self.open_share(path);
                    }
                    if theme::secondary(ui, "Dismiss").clicked() {
                        self.share.outcome = None;
                    }
                });
            });
            ui.add_space(12.0);
        }
        if let Some(error) = &self.share.journal_error {
            ui.label(RichText::new(error).color(RED));
        }
    }

    fn clip_browser(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let linked = self.share.show_links;
        if linked && !self.share.indexed && !self.loading {
            self.share.index(&self.clips);
            ctx.request_repaint();
        }
        let busy = self.loading || (linked && self.share.link_job.is_some());
        let search = if linked {
            &mut self.share.search
        } else {
            &mut self.share.clip_search
        };
        let changed = ui
            .horizontal(|ui| {
                ui.label(
                    RichText::new(if linked {
                        "Saved links"
                    } else {
                        "Choose a clip"
                    })
                    .font(theme::bold(20.0)),
                );
                if busy {
                    ui.spinner();
                }
                let width = (ui.available_width() - 172.0).clamp(150.0, 340.0);
                let changed = theme::search(ui, search, "Search by title or game", width);
                if !linked && self.share.path.is_some() && theme::secondary(ui, "Cancel").clicked()
                {
                    self.share.choosing_clip = false;
                    search.clear();
                }
                changed
            })
            .inner;
        let q = search.trim().to_lowercase();
        if linked {
            if let Some(message) = &self.share.index_error {
                ui.colored_label(RED, message);
            }
            if ui
                .add_enabled_ui(!busy, |ui| {
                    theme::action(ui, Icon::Refresh, "Refresh links", false)
                })
                .inner
                .clicked()
            {
                self.share.index(&self.clips);
                ctx.request_repaint();
            }
        }
        let indices: Vec<_> = self
            .clips
            .iter()
            .enumerate()
            .filter(|(_, clip)| {
                (!linked || self.share.links.contains_key(&clip.path))
                    && (q.is_empty()
                        || clip.title.to_lowercase().contains(&q)
                        || clip.game.to_lowercase().contains(&q))
            })
            .map(|(i, _)| i)
            .collect();
        if indices.is_empty() {
            ui.add_space(12.0);
            ui.label(
                RichText::new(if busy {
                    "Checking your library…"
                } else if !q.is_empty() {
                    "No clips match your search."
                } else if linked {
                    "Clips with a saved Medal link will appear here."
                } else {
                    "Record a clip or add a video to your library first."
                })
                .color(MUTED),
            );
            if !linked
                && !busy
                && self.clips.is_empty()
                && theme::secondary(ui, "Browse library").clicked()
            {
                self.online.select_cloud_library(false);
                self.navigate(Page::Library);
            }
            return;
        }
        ui.add_space(6.0);
        ui.separator();
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt(("share-clips", linked))
            .max_height((ctx.content_rect().height() - 320.0).max(200.0))
            .auto_shrink([false, true]);
        if changed {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        scroll.show_rows(ui, 58.0, indices.len(), |ui, range| {
            for i in range {
                let clip = self.clips[indices[i]].clone();
                ui.push_id(&clip.path, |ui| {
                    ui.horizontal(|ui| {
                        ui.set_height(58.0);
                        let (thumb, play) =
                            ui.allocate_exact_size(Vec2::new(88.0, 49.5), Sense::click());
                        ui.painter().rect_filled(thumb, 7, HOVER);
                        if let Some((Some(texture), frame)) = self.textures.get_mut(&clip.path) {
                            *frame = ctx.cumulative_frame_nr();
                            egui::Image::new(&*texture)
                                .uv(browser::cover_uv(texture.size_vec2(), thumb.size()))
                                .corner_radius(7)
                                .paint_at(ui, thumb);
                        } else {
                            self.request_preview(&clip);
                        }
                        ui.painter().circle_filled(
                            thumb.center(),
                            13.0,
                            Color32::from_black_alpha(155),
                        );
                        theme::icon(
                            ui.painter(),
                            Icon::Play,
                            Rect::from_center_size(thumb.center(), Vec2::splat(13.0)),
                            TEXT,
                        );
                        if play
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text("Play local video")
                            .clicked()
                        {
                            self.open_clip(ctx, clip.clone(), false);
                        }
                        let reserve = match (linked, self.auth.user.is_some()) {
                            (true, true) => 365.0,
                            (true, false) => 245.0,
                            (false, _) => 142.0,
                        };
                        let (name, response) = ui.allocate_exact_size(
                            Vec2::new((ui.available_width() - reserve).max(85.0), 46.0),
                            Sense::click(),
                        );
                        theme::clipped_text(
                            ui.painter(),
                            Rect::from_min_size(name.min, Vec2::new(name.width(), 23.0)),
                            &browser::clip_name(&clip),
                            theme::bold(15.0),
                            if response.hovered() {
                                theme::accent()
                            } else {
                                TEXT
                            },
                        );
                        let detail = if clip.duration_seconds > 0.0 {
                            format!(
                                "{} · {} · {}",
                                clip.game,
                                format_duration(clip.duration_seconds),
                                format_bytes(clip.size_bytes)
                            )
                        } else {
                            clip.game.clone()
                        };
                        theme::clipped_text(
                            ui.painter(),
                            Rect::from_min_max(name.min + Vec2::new(0.0, 23.0), name.max),
                            &detail,
                            FontId::proportional(13.0),
                            MUTED,
                        );
                        let choose = response
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text(clip.path.to_string_lossy())
                            .clicked();
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if !linked {
                                if theme::action(ui, Icon::Share, "Select", false).clicked()
                                    || choose
                                {
                                    self.open_share(clip.path.clone());
                                }
                            } else if choose {
                                self.open_share(clip.path.clone());
                            } else {
                                let copy = theme::secondary(ui, "Copy link").clicked();
                                let view = theme::secondary(ui, "View on Medal").clicked();
                                let chat = self.chat_link_button(ui);
                                if copy || view || chat {
                                    self.share.refresh_mix_link(&clip.path);
                                    if let Some(link) = self.share.links.get(&clip.path).cloned() {
                                        if copy {
                                            ctx.copy_text(link);
                                            self.notify("Medal link copied.", false);
                                        } else if chat {
                                            self.prepare_chat_link(&link, ctx);
                                        } else {
                                            self.view_medal_link(&link, ctx);
                                        }
                                    } else {
                                        self.notify(
                                            "This version of the clip has no saved Medal link.",
                                            true,
                                        );
                                    }
                                }
                            }
                        });
                    });
                });
            }
        });
    }

    fn share_selection(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        path: &Path,
        available: bool,
    ) {
        let clip = self.clips.iter().find(|c| c.path == path).cloned();
        let name = clip.as_ref().map(browser::clip_name).unwrap_or_else(|| {
            path.file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        });
        ui.add_enabled_ui(available, |ui| self.share_thumbnail(ui, path));
        ui.add_space(6.0);
        ui.add(
            egui::Label::new(
                RichText::new(crate::emoji::display_text(&name)).font(theme::bold(19.0)),
            )
            .truncate(),
        )
        .on_hover_text(path.to_string_lossy());
        if let Some(clip) = &clip {
            let time = if clip.duration_seconds > 0.0 {
                format!("  ·  {}", format_duration(clip.duration_seconds))
            } else {
                String::new()
            };
            let detail = format!("{}{time}  ·  {}", clip.game, format_bytes(clip.size_bytes));
            ui.add(egui::Label::new(RichText::new(&detail).color(MUTED)).truncate())
                .on_hover_text(detail);
        }
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled_ui(available && !self.copying_video, |ui| {
                    theme::action(
                        ui,
                        Icon::Copy,
                        if self.copying_video {
                            "Preparing…"
                        } else {
                            "Copy video"
                        },
                        false,
                    )
                })
                .inner
                .clicked()
            {
                self.copy_video(path.to_owned(), ctx);
            }
            if theme::secondary(ui, "Change clip").clicked() {
                self.share.choosing_clip = true;
            }
            if ui
                .add_enabled_ui(available, |ui| {
                    theme::icon_button(ui, Icon::Folder, "Show in folder", 32.0, MUTED)
                })
                .inner
                .clicked()
                && let Err(error) = platform::reveal_file(path)
            {
                self.notify(error, true);
            }
        });
    }

    fn publish_form(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        path: &Path,
        available: bool,
        record: Option<&UploadRecord>,
    ) {
        ui.spacing_mut().item_spacing.y = 7.0;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Share on Medal").font(theme::bold(21.0)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.share.job.is_some() {
                    ui.spinner().on_hover_text("Checking for a saved link…");
                } else if theme::icon_button(
                    ui,
                    Icon::Refresh,
                    "Check for a saved Medal link",
                    28.0,
                    MUTED,
                )
                .clicked()
                {
                    self.share.refresh_link(path.to_owned());
                }
            });
        });
        if let Some(message) = &self.share.problem {
            ui.colored_label(RED, message);
        }
        let link = clip_link(&self.share.url);
        if let Some(url) = &link {
            ui.add_space(6.0);
            ui.label(
                RichText::new("Your link is ready")
                    .font(theme::bold(16.0))
                    .color(GREEN),
            );
            ui.add(egui::Label::new(RichText::new(url).color(MUTED)).truncate())
                .on_hover_text(url);
            ui.horizontal_wrapped(|ui| {
                if theme::action(ui, Icon::Copy, "Copy link", true).clicked() {
                    ctx.copy_text(url.clone());
                    self.notify("Medal link copied.", false);
                }
                if theme::secondary(ui, "View clip").clicked() {
                    self.view_medal_link(url, ctx);
                }
                let in_status = self
                    .share
                    .outcome
                    .as_ref()
                    .and_then(|outcome| outcome.url.as_ref())
                    == Some(url);
                if !in_status && self.chat_link_button(ui) {
                    self.prepare_chat_link(url, ctx);
                }
                if self.auth.user.is_some() {
                    self.album_menu(ui, path);
                }
            });
            ui.add_space(6.0);
            ui.separator();
        }
        let (Some(api), Some(account_id)) = (
            self.online.api(),
            self.auth.user.as_ref().map(|user| user.id.clone()),
        ) else {
            ui.add_space(8.0);
            ui.label(
                RichText::new(if link.is_some() {
                    "Sign in to manage your Medal clips."
                } else {
                    "Sign in to create a link. You can also copy the video directly."
                })
                .color(MUTED),
            );
            if theme::primary(ui, "Sign in to Medal").clicked() {
                self.navigate(Page::Account);
            }
            return;
        };
        let mut fields = |ui: &mut egui::Ui| {
            ui.add_enabled_ui(!self.share.is_uploading(), |ui| {
                ui.label(RichText::new("Title").font(theme::bold(14.0)));
                ui.add(
                    egui::TextEdit::singleline(&mut self.share.title)
                        .hint_text("Give your clip a title")
                        .char_limit(500)
                        .desired_width(f32::INFINITY)
                        .margin(Vec2::splat(9.0)),
                );
                ui.add_space(2.0);
                ui.label(RichText::new("Game").font(theme::bold(14.0)));
                self.share.games.show(
                    ui,
                    &mut self.share.category_id,
                    &self.share.suggested_game,
                    record.is_some(),
                );
                ui.add_space(3.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Visibility").font(theme::bold(14.0)));
                    ui.selectable_value(&mut self.share.private, true, "Unlisted");
                    ui.selectable_value(&mut self.share.private, false, "Public");
                });
                ui.label(
                    RichText::new(if self.share.private {
                        "Anyone with the link can watch."
                    } else {
                        "Anyone can find this clip on your Medal profile."
                    })
                    .size(13.0)
                    .color(MUTED),
                );
                ui.checkbox(&mut self.share.story, "Add to my Medal story");
                ui.add_space(6.0);
                let can_upload = available
                    && self.share.job.is_none()
                    && self.share.journal_error.is_none()
                    && !self.share.title.trim().is_empty()
                    && !self.share.category_id.is_empty();
                let label = match record {
                    Some(record) if record.url.is_some() => "Save changes",
                    Some(_) => "Retry upload",
                    None if link.is_some() => "Upload a new copy",
                    None if !self.share.private => "Publish publicly",
                    None => "Create link",
                };
                if ui
                    .add_enabled_ui(can_upload, |ui| theme::action(ui, Icon::Share, label, true))
                    .inner
                    .on_disabled_hover_text(
                        "Choose a title and a game, then wait for the link check to finish.",
                    )
                    .clicked()
                    && let Err(error) = self.share.start_upload(
                        api.clone(),
                        account_id.clone(),
                        path.to_owned(),
                        ctx,
                    )
                {
                    self.share.publish_problem = Some(error);
                }
                if let Some(error) = &self.share.publish_problem {
                    ui.colored_label(RED, error);
                }
            });
        };
        if link.is_some() {
            let label = if record.is_some() {
                "Edit Medal details"
            } else {
                "Upload a separate copy"
            };
            ui.push_id(path, |ui| ui.collapsing(label, fields));
        } else {
            fields(ui);
        }
    }

    pub(super) fn share_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.share
            .bind_account(self.auth.user.as_ref().map(|user| user.id.clone()));
        theme::tabs(
            ui,
            "Sharing",
            &mut self.share.show_links,
            &[(false, "Share a clip"), (true, "Linked clips")],
        );
        self.upload_status(ui, ctx);
        if self.share.show_links || self.share.choosing_clip || self.share.path.is_none() {
            theme::surface().show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.clip_browser(ui, ctx);
            });
            return;
        }
        let Some(path) = self.share.path.clone() else {
            return;
        };
        let version = FileVersion::read(&path);
        self.share.url = self
            .share
            .link_for_version(&path, version.as_ref().ok())
            .unwrap_or_default();
        let record = version
            .as_ref()
            .ok()
            .and_then(|current| self.share.record_for_version(&path, current))
            .cloned();
        theme::surface().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.x = 28.0;
            ui.columns(2, |cols| {
                for col in &mut *cols {
                    col.spacing_mut().item_spacing.x = 8.0;
                }
                self.share_selection(&mut cols[0], ctx, &path, path.is_file());
                if let Err(message) = &version {
                    cols[0].colored_label(RED, message);
                }
                self.publish_form(&mut cols[1], ctx, &path, version.is_ok(), record.as_ref());
            });
        });
    }
}
