pub mod favorites;

use crate::platform::Hotkey;
use crate::recorder::CaptureSettings;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, hash_map::DefaultHasher};
use std::fs::{self, File, OpenOptions};
use std::hash::{Hash, Hasher};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{LazyLock, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_SCAN_DEPTH: usize = 4;
const MAX_CLIPS: usize = 2_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub startup_initialized: bool,
    pub setup_completed: bool,
    pub capture_setup_version: u32,
    pub clip_sound: bool,
    pub clip_sound_volume: u8,
    pub follow_medal_microphone: bool,
    pub register_medal_clips: bool,
    pub capture: CaptureSettings,
    #[serde(default)]
    pub(crate) follow_medal_folder: Option<bool>,
    pub import_directories: Vec<PathBuf>,
    #[serde(default)]
    pub(crate) known_medal_directories: Vec<PathBuf>,
    pub favorites: Vec<PathBuf>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub hidden_medal_favorites: BTreeMap<String, HashSet<PathBuf>>,
    pub pinned_profile: Option<String>,
    pub hotkey: Hotkey,
    pub game_profiles: Vec<GameProfile>,
    pub accent_rgb: [u8; 3],
    pub ui_scale: f32,
    pub use_medal_engine: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GameProfile {
    pub name: String,
    pub process_name: String,
    pub capture: CaptureSettings,
}

impl Default for Config {
    fn default() -> Self {
        let medal_directories = discover_medal_directories();
        let capture = CaptureSettings::default();
        Self {
            startup_initialized: false,
            setup_completed: false,
            capture_setup_version: 0,
            clip_sound: true,
            clip_sound_volume: 25,
            follow_medal_microphone: true,
            register_medal_clips: true,
            capture: capture.clone(),
            follow_medal_folder: Some(true),
            import_directories: medal_directories.clone(),
            known_medal_directories: medal_directories,
            favorites: Vec::new(),
            hidden_medal_favorites: BTreeMap::new(),
            pinned_profile: None,
            hotkey: Hotkey::default(),
            game_profiles: vec![
                GameProfile {
                    name: "Fortnite".to_owned(),
                    process_name: "FortniteClient-Win64-Shipping.exe".to_owned(),
                    capture: capture.clone(),
                },
                GameProfile {
                    name: "VALORANT".to_owned(),
                    process_name: "VALORANT-Win64-Shipping.exe".to_owned(),
                    capture,
                },
            ],
            accent_rgb: [255, 204, 61],
            ui_scale: 1.0,
            use_medal_engine: false,
        }
    }
}

impl Config {
    pub const CAPTURE_SETUP_VERSION: u32 = 1;

    pub fn needs_capture_setup(&self) -> bool {
        !self.setup_completed || self.capture_setup_version < Self::CAPTURE_SETUP_VERSION
    }

    pub fn load() -> Result<Self, String> {
        let path = app_data_dir().join("settings.json");
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(format!("Could not read settings. {error}")),
        };
        let mut settings: Self = serde_json::from_slice(&bytes)
            .map_err(|error| format!("The settings file is invalid. {error}"))?;
        settings.clip_sound_volume = settings.clip_sound_volume.clamp(1, 100);
        if !CaptureSettings::DURATIONS.contains(&settings.capture.duration_seconds) {
            settings.capture.duration_seconds = CaptureSettings::DEFAULT_DURATION;
        }
        if ![0, 720, 1080, 1440, 2160].contains(&settings.capture.height) {
            settings.capture.height = CaptureSettings::DEFAULT_HEIGHT;
        }
        if ![30, 60].contains(&settings.capture.fps) {
            settings.capture.fps = CaptureSettings::DEFAULT_FPS;
        }
        if !(2..=80).contains(&settings.capture.bitrate_mbps) {
            settings.capture.bitrate_mbps = CaptureSettings::DEFAULT_BITRATE;
        }
        settings.reconcile_directories(discover_medal_directories());
        settings.favorites.sort();
        settings.favorites.dedup();
        settings.ui_scale = if settings.ui_scale.is_finite() {
            settings.ui_scale.clamp(0.8, 1.5)
        } else {
            1.0
        };
        if settings.hotkey.validate().is_err() {
            settings.hotkey = Hotkey::default();
        }
        Ok(settings)
    }

    fn reconcile_directories(&mut self, discovered: Vec<PathBuf>) {
        for path in discovered {
            if !self.known_medal_directories.contains(&path) {
                self.known_medal_directories.push(path.clone());
                self.import_directories.push(path);
            }
        }
        self.reconcile_output(&videos_directory(), &default_clip_directory());
        self.import_directories.sort();
        self.import_directories.dedup();
    }

    fn reconcile_output(&mut self, videos: &Path, default: &Path) {
        let legacy = [videos.join("MedalRust"), videos.join("Kidal")].map(|p| comparable_path(&p));
        let previous = comparable_path(&self.capture.output_directory);
        let target = comparable_path(default);
        let automatic = self
            .follow_medal_folder
            .unwrap_or_else(|| legacy.contains(&previous) || previous == target);
        let migrate =
            automatic || validate_output_directory(&self.capture.output_directory).is_err();
        self.follow_medal_folder = Some(migrate);
        let captures = std::iter::once(&mut self.capture).chain(
            self.game_profiles
                .iter_mut()
                .map(|profile| &mut profile.capture),
        );
        for capture in captures {
            let directory = &mut capture.output_directory;
            let current = comparable_path(directory);
            let use_default = if current == previous {
                migrate
            } else {
                legacy.contains(&current) || validate_output_directory(directory).is_err()
            };
            if current == target {
                *directory = default.to_owned();
            } else if use_default {
                if directory.is_absolute()
                    && directory.is_dir()
                    && !self.import_directories.contains(directory)
                {
                    self.import_directories.push(directory.clone());
                }
                *directory = default.to_owned();
            }
        }
    }

    pub fn set_capture_directory(&mut self, path: PathBuf) {
        let medal =
            medal_clip_directory().filter(|clips| comparable_path(&path) == comparable_path(clips));
        self.follow_medal_folder = Some(medal.is_some());
        let previous = std::mem::replace(&mut self.capture.output_directory, medal.unwrap_or(path));
        if comparable_path(&previous) != comparable_path(&self.capture.output_directory)
            && previous.is_dir()
            && !self.import_directories.contains(&previous)
        {
            self.import_directories.push(previous);
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|error| format!("Could not save settings. {error}"))?;
        atomic_write(&app_data_dir().join("settings.json"), &bytes)
    }

    pub fn remove_favorites(&mut self, keys: &HashSet<PathBuf>) {
        self.favorites
            .retain(|path| !keys.contains(&comparable_path(path)));
    }
}

#[derive(Clone, Debug)]
pub struct Clip {
    pub path: PathBuf,
    pub version: Option<crate::platform::LocalClipVersion>,
    pub title: String,
    pub duration_seconds: f64,
    pub size_bytes: u64,
    pub created: i64,
    pub game: String,
    pub favorite: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ClipProbe {
    pub duration_seconds: f64,
    #[serde(default)]
    pub frame_rate: f64,
    pub width: u32,
    pub height: u32,
    pub has_audio: bool,
    pub audio_tracks: Vec<String>,
    #[serde(default)]
    pub audio_stream_indices: Vec<u32>,
}

#[derive(Clone, Debug, Default)]
struct MedalClipMetadata {
    title: Option<String>,
    audio_streams: HashMap<u32, String>,
}

static SCANNED_METADATA: LazyLock<RwLock<HashMap<String, MedalClipMetadata>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

pub fn app_data_dir() -> PathBuf {
    if let Some(directory) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(directory).join("MedalRust");
    }
    directories::BaseDirs::new()
        .map(|directories| directories.data_local_dir().join("MedalRust"))
        .unwrap_or_else(|| std::env::temp_dir().join("MedalRust"))
}

pub fn default_clip_directory() -> PathBuf {
    medal_clip_directory().unwrap_or_else(|| videos_directory().join("Kidal"))
}

pub fn require_free_space(directory: &Path, minimum: u64) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let existing = directory
            .ancestors()
            .find(|path| path.is_dir())
            .ok_or_else(|| "Could not locate the recording drive.".to_owned())?;
        let path: Vec<u16> = existing.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut available = 0;
        unsafe {
            GetDiskFreeSpaceExW(
                windows::core::PCWSTR(path.as_ptr()),
                Some(&mut available),
                None,
                None,
            )
        }
        .map_err(|_| "Could not check the free disk space.".to_owned())?;
        if available < minimum {
            return Err(format!(
                "Not enough free disk space. This operation needs at least {} MB available.",
                minimum.div_ceil(1024 * 1024)
            ));
        }
    }
    #[cfg(not(windows))]
    let _ = (directory, minimum);
    Ok(())
}

fn videos_directory() -> PathBuf {
    directories::UserDirs::new()
        .and_then(|directories| directories.video_dir().map(Path::to_path_buf))
        .unwrap_or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir)
                .join("Videos")
        })
}

fn medal_application_directories() -> impl Iterator<Item = PathBuf> {
    [
        "APPDATA",
        "LOCALAPPDATA",
        "ProgramFiles",
        "ProgramFiles(x86)",
    ]
    .into_iter()
    .filter_map(std::env::var_os)
    .map(|base| PathBuf::from(base).join("Medal"))
}

pub(crate) fn medal_clips_in(folder: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    if !matches!(
        folder.components().next(),
        Some(std::path::Component::Prefix(prefix))
            if matches!(prefix.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_))
    ) {
        return None;
    }
    let root = if folder
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("Clips"))
    {
        folder.parent()?
    } else {
        folder
    };
    if !root.is_absolute()
        || root.parent().is_none()
        || root
            .components()
            .any(|part| part == std::path::Component::ParentDir)
        || !root.is_dir()
    {
        return None;
    }
    let clips = root.join("Clips");
    let normalized = comparable_path(&clips);
    if normalized != comparable_path(&resolve_directory(&clips).ok()?)
        || medal_application_directories()
            .any(|base| normalized.starts_with(comparable_path(&base)))
    {
        return None;
    }
    Some(clips)
}

pub fn medal_clip_directory() -> Option<PathBuf> {
    static CLIPS: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
        if let Some(folder) = crate::medal_settings::configured_capture_folder() {
            return medal_clips_in(&folder);
        }
        let drive = std::env::var_os("SystemDrive")?;
        let root = PathBuf::from(format!("{}\\Medal", drive.to_string_lossy()));
        if !root.join("Clips").is_dir() || !root.join("Databases").is_dir() {
            return None;
        }
        medal_clips_in(&root)
    });
    CLIPS.clone()
}

pub(crate) fn medal_media_directories(root: &Path) -> [PathBuf; 4] {
    [
        root.join("Clips"),
        root.join("Imports"),
        root.join("Edits"),
        root.join("Video-Editor").join("exports"),
    ]
}

fn medal_media_roots() -> Vec<PathBuf> {
    let mut directories = Vec::new();
    if let Some(user_directories) = directories::UserDirs::new() {
        if let Some(videos) = user_directories.video_dir() {
            directories.extend([videos.join("Medal"), videos.join("Medal.tv")]);
        }
        if let Some(documents) = user_directories.document_dir() {
            directories.push(documents.join("Medal"));
        }
    }
    if let Some(drive) = std::env::var_os("SystemDrive") {
        let medal_directory = PathBuf::from(format!("{}\\Medal", drive.to_string_lossy()));
        directories.extend(medal_media_directories(&medal_directory));
    }
    directories
}

pub fn discover_medal_directories() -> Vec<PathBuf> {
    let mut directories = medal_media_roots();
    if let Some(clips) = medal_clip_directory()
        && let Some(root) = clips.parent()
    {
        directories.extend(medal_media_directories(root));
    }
    directories.push(videos_directory().join("MedalRust"));
    directories.retain(|path| path.is_dir());
    directories.sort();
    directories.dedup();
    directories
}

pub fn validate_output_directory(path: &Path) -> Result<(), String> {
    validate_output(path, medal_clip_directory().as_deref())
}

fn validate_output(path: &Path, medal_clips: Option<&Path>) -> Result<(), String> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| part == std::path::Component::ParentDir)
    {
        return Err("Choose an absolute folder path for your clips.".into());
    }
    let resolved = resolve_directory(path)?;
    let mut roots = medal_media_roots();
    roots.extend(medal_application_directories());
    if let Some(clips) = medal_clips {
        let target = comparable_path(clips);
        if comparable_path(path) == target && comparable_path(&resolved) == target {
            return Ok(());
        }
        if let Some(root) = clips.parent() {
            roots.push(root.to_owned());
        }
    }
    let normalized_roots: HashSet<_> = roots
        .into_iter()
        .flat_map(|root| {
            root.canonicalize()
                .ok()
                .into_iter()
                .chain(std::iter::once(root))
        })
        .map(|root| comparable_path(&root))
        .collect();
    let protected = |candidate: &Path| {
        let candidate = comparable_path(candidate);
        candidate.ancestors().any(|root| {
            if normalized_roots.contains(root) {
                return true;
            }
            is_medal_library(root, &candidate)
        })
    };
    if protected(path) || protected(&resolved) {
        return Err(
            "Choose Medal’s detected Clips folder or a separate folder for your recordings.".into(),
        );
    }
    Ok(())
}

fn is_medal_library(root: &Path, candidate: &Path) -> bool {
    let named_medal = root.file_name().is_some_and(|name| {
        name.eq_ignore_ascii_case("Medal") || name.eq_ignore_ascii_case("Medal.tv")
    });
    if named_medal {
        let child = candidate
            .strip_prefix(root)
            .ok()
            .and_then(|path| path.iter().next());
        return root
            .parent()
            .is_some_and(|parent| parent.parent().is_none())
            || child.is_some_and(|name| {
                [
                    "Clips",
                    "Imports",
                    "Edits",
                    "Thumbnails",
                    "Video-Editor",
                    "Reels",
                    "Screenshots",
                    "Databases",
                    "Temp",
                ]
                .iter()
                .any(|folder| name.eq_ignore_ascii_case(folder))
            })
            || root.join("Clips").is_dir();
    }
    ["Thumbnails", "Databases", "Clips", "Video-Editor"]
        .iter()
        .all(|directory| root.join(directory).is_dir())
}

fn resolve_directory(path: &Path) -> Result<PathBuf, String> {
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(_) => {
                let resolved = ancestor
                    .canonicalize()
                    .map_err(|error| format!("Could not check the clips folder. {error}"))?;
                if !resolved.is_dir() {
                    return Err("Choose a folder to save your clips.".into());
                }
                return Ok(resolved.join(path.strip_prefix(ancestor).expect("ancestor of path")));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!("Could not check the clips folder. {error}"));
            }
        }
    }
    Err("The drive selected for your clips is unavailable.".into())
}

#[cfg(windows)]
pub(crate) fn comparable_path(path: &Path) -> PathBuf {
    let value = path.to_string_lossy().to_lowercase().replace('/', "\\");
    if let Some(unc) = value.strip_prefix(r"\\?\unc\") {
        return PathBuf::from(format!(r"\\{unc}"));
    }
    PathBuf::from(value.strip_prefix(r"\\?\").unwrap_or(&value))
}

#[cfg(not(windows))]
pub(crate) fn comparable_path(path: &Path) -> PathBuf {
    path.to_owned()
}

pub fn scan_library(
    settings: &Config,
    catalog: Option<&favorites::Catalog>,
) -> Result<Vec<Clip>, String> {
    let mut roots = vec![settings.capture.output_directory.clone()];
    roots.extend(settings.import_directories.iter().cloned());
    let mut priority: HashSet<_> = settings
        .favorites
        .iter()
        .map(|p| comparable_path(p))
        .collect();
    if let Some(catalog) = catalog {
        priority.extend(catalog.local.iter().cloned());
    }
    let mut retained = BTreeMap::new();
    let mut visited = HashSet::new();
    let mut paths = BTreeMap::new();
    let mut first_error = None;
    for root in &roots {
        if !root.exists() {
            continue;
        }
        if let Err(error) =
            collect_clips(root, 0, &mut visited, &mut paths, &priority, &mut retained)
        {
            first_error.get_or_insert(error);
        }
    }
    paths.append(&mut retained);
    if paths.is_empty()
        && let Some(error) = first_error
    {
        return Err(error);
    }
    let files = paths
        .keys()
        .map(|(_, path)| path.clone())
        .collect::<Vec<_>>();
    let mut medal = medal_clip_metadata(&files);
    let mut snapshot = HashMap::with_capacity(paths.len());
    let clips: Vec<Clip> = paths
        .into_iter()
        .rev()
        .map(|((_, path), metadata)| {
            let favorite = priority.contains(&comparable_path(&path));
            let entry = medal.remove(&path).unwrap_or_default();
            let key = clip_cache_key(&path, &metadata);
            let mut clip = clip_from_metadata(path, &roots, favorite, &metadata);
            if let Some(title) = &entry.title {
                clip.title.clone_from(title);
            }
            snapshot.insert(key, entry);
            clip
        })
        .collect();
    if let Ok(mut cache) = SCANNED_METADATA.write() {
        *cache = snapshot;
    }
    Ok(clips)
}

pub fn clip_from_path(path: &Path, roots: &[PathBuf], favorite: bool) -> Option<Clip> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() == 0 || !is_video(path) {
        return None;
    }
    let mut clip = clip_from_metadata(path.to_owned(), roots, favorite, &metadata);
    if let Some(title) = medal_clip_metadata(&[path.to_owned()])
        .remove(path)
        .and_then(|metadata| metadata.title)
    {
        clip.title = title;
    }
    Some(clip)
}

fn normalized_medal_path(path: &Path) -> Option<String> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| part == std::path::Component::ParentDir)
    {
        return None;
    }
    let value = path.to_str()?;
    Some(
        value
            .strip_prefix(r"\\?\")
            .unwrap_or(value)
            .replace('\\', "/")
            .to_ascii_lowercase(),
    )
}

fn medal_metadata_databases(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut directories = HashSet::new();
    if let Some(roaming) = std::env::var_os("APPDATA") {
        directories.insert(PathBuf::from(roaming).join("Medal"));
    }
    for path in paths {
        for directory in path.ancestors().skip(1) {
            let Some(name) = directory.file_name() else {
                continue;
            };
            if ["Clips", "Imports", "Edits", "Reels", "Screenshots"]
                .iter()
                .any(|folder| name.eq_ignore_ascii_case(folder))
            {
                if let Some(parent) = directory.parent() {
                    directories.insert(parent.join("Databases"));
                }
            } else if name.eq_ignore_ascii_case("exports")
                && let Some(parent) = directory.parent()
                && parent
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("Video-Editor"))
                && let Some(root) = parent.parent()
            {
                directories.insert(root.join("Databases"));
            }
        }
    }
    let mut databases = Vec::new();
    for directory in directories {
        if !directory
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.is_dir())
        {
            continue;
        }
        let Ok(entries) = fs::read_dir(directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if name.starts_with("medal-")
                && name.ends_with(".db")
                && entry.file_type().is_ok_and(|kind| kind.is_file())
                && entry
                    .metadata()
                    .is_ok_and(|metadata| available_locally(&metadata))
            {
                databases.push(entry.path());
            }
        }
    }
    databases.sort_by_cached_key(|path| {
        std::cmp::Reverse(
            path.metadata()
                .and_then(|metadata| metadata.modified())
                .unwrap_or(UNIX_EPOCH),
        )
    });
    databases.truncate(64);
    databases
}

fn medal_clip_metadata(paths: &[PathBuf]) -> HashMap<PathBuf, MedalClipMetadata> {
    medal_metadata_from_databases(paths, &medal_metadata_databases(paths))
}

fn medal_metadata_from_databases(
    paths: &[PathBuf],
    databases: &[PathBuf],
) -> HashMap<PathBuf, MedalClipMetadata> {
    use rusqlite::{Connection, OpenFlags};
    let mut originals = HashMap::<String, Vec<&PathBuf>>::new();
    for path in paths {
        if let Some(normalized) = normalized_medal_path(path) {
            originals.entry(normalized).or_default().push(path);
        }
    }
    if originals.is_empty() {
        return HashMap::new();
    }
    let Ok(requested) = serde_json::to_string(&originals.keys().collect::<Vec<_>>()) else {
        return HashMap::new();
    };
    let mut found = HashMap::<String, MedalClipMetadata>::new();
    for database in databases {
        let Ok(mut uri) = url::Url::from_file_path(database) else {
            continue;
        };
        uri.set_query(Some("mode=ro"));
        let Ok(connection) = Connection::open_with_flags(
            uri.as_str(),
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_URI
                | OpenFlags::SQLITE_OPEN_NOFOLLOW
                | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE,
        ) else {
            continue;
        };
        let _ = connection.busy_timeout(Duration::from_millis(250));
        if connection
            .execute_batch(
                "PRAGMA query_only=ON; PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY;",
            )
            .is_err()
        {
            continue;
        }
        let Ok(mut query) = connection.prepare(
            "SELECT lower(replace(video_path, char(92), '/')), json(metadata)
             FROM contents
             WHERE lower(replace(video_path, char(92), '/')) IN (SELECT value FROM json_each(?1))
             AND length(metadata) BETWEEN 1 AND 4194304
             AND json_valid(metadata, 9)
             LIMIT 4096",
        ) else {
            continue;
        };
        let Ok(rows) = query.query_map([&requested], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        }) else {
            continue;
        };
        for row in rows.flatten() {
            if found.contains_key(&row.0) {
                continue;
            }
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&row.1) else {
                continue;
            };
            let title = [
                value.get("title"),
                value.pointer("/remoteContent/contentTitle"),
            ]
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str)
            .find_map(|title| cleaned_metadata_name(title, 512));
            let audio_streams = value
                .get("audioStreams")
                .and_then(serde_json::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|stream| {
                    let index = u32::try_from(stream.get("index")?.as_u64()?).ok()?;
                    let title = cleaned_metadata_name(stream.get("title")?.as_str()?, 100)?;
                    Some((index, friendly_audio_name(&title)))
                })
                .collect();
            found.insert(
                row.0,
                MedalClipMetadata {
                    title,
                    audio_streams,
                },
            );
        }
    }
    let mut result = HashMap::new();
    for (normalized, metadata) in found {
        if let Some(paths) = originals.get(&normalized) {
            for path in paths {
                result.insert((*path).clone(), metadata.clone());
            }
        }
    }
    result
}

fn cleaned_metadata_name(value: &str, limit: usize) -> Option<String> {
    let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
    (!value.is_empty() && !value.chars().any(char::is_control))
        .then(|| value.chars().take(limit).collect())
}

fn friendly_audio_name(value: &str) -> String {
    use crate::audio_sources::AudioSource;
    if let Ok(source) = AudioSource::from_executable(value)
        && !matches!(source, AudioSource::Custom(_))
    {
        return source.label().to_owned();
    }
    let name = value.strip_suffix(".exe").unwrap_or(value);
    match name {
        "FortniteClient-Win64-Shipping" => "Fortnite".into(),
        "VALORANT-Win64-Shipping" => "VALORANT".into(),
        "game-audio" => "Game".into(),
        "Discord" | "DiscordCanary" | "DiscordPTB" => "Discord".into(),
        "Spotify" => "Spotify".into(),
        "desktop-audio" | "Desktop Audio" => "Desktop".into(),
        _ => name.to_owned(),
    }
}

fn apply_medal_audio_metadata(probe: &mut ClipProbe, metadata: &MedalClipMetadata) {
    for (position, name) in probe.audio_tracks.iter_mut().enumerate() {
        if let Some(index) = probe.audio_stream_indices.get(position)
            && let Some(title) = metadata.audio_streams.get(index)
        {
            name.clone_from(title);
        }
    }
}

fn creation_time(metadata: &fs::Metadata) -> SystemTime {
    metadata
        .created()
        .or_else(|_| metadata.modified())
        .unwrap_or(UNIX_EPOCH)
}

fn clip_from_metadata(
    path: PathBuf,
    roots: &[PathBuf],
    favorite: bool,
    metadata: &fs::Metadata,
) -> Clip {
    let created = creation_time(metadata)
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs().min(i64::MAX as u64) as i64)
        .unwrap_or_default();
    let title = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .replace('_', " ");
    let game = infer_game(&path, roots);
    let duration_seconds = cached_probe(&probe_cache_path(&path, metadata))
        .map(|probe| probe.duration_seconds)
        .unwrap_or_default();
    Clip {
        path,
        version: crate::platform::LocalClipVersion::from_metadata(metadata),
        title,
        duration_seconds,
        size_bytes: metadata.len(),
        created,
        game,
        favorite,
    }
}

fn collect_clips(
    directory: &Path,
    depth: usize,
    visited: &mut HashSet<PathBuf>,
    clips: &mut BTreeMap<(SystemTime, PathBuf), fs::Metadata>,
    priority: &HashSet<PathBuf>,
    retained: &mut BTreeMap<(SystemTime, PathBuf), fs::Metadata>,
) -> Result<(), String> {
    if depth > MAX_SCAN_DEPTH {
        return Ok(());
    }
    let canonical = fs::canonicalize(directory)
        .map_err(|error| format!("Could not access {}. {error}", directory.display()))?;
    if !visited.insert(canonical) {
        return Ok(());
    }
    let entries = fs::read_dir(directory)
        .map_err(|error| format!("Could not read {}. {error}", directory.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let _ = collect_clips(&path, depth + 1, visited, clips, priority, retained);
        } else if kind.is_file()
            && is_video(&path)
            && let Ok(metadata) = entry.metadata()
            && metadata.len() > 0
        {
            clips.insert((creation_time(&metadata), path), metadata);
            if clips.len() > MAX_CLIPS
                && let Some((key, metadata)) = clips.pop_first()
                && !priority.is_empty()
                && priority.contains(&comparable_path(&key.1))
            {
                retained.insert(key, metadata);
            }
        }
    }
    Ok(())
}

fn requires_download(attributes: u32) -> bool {
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    };
    let remote = FILE_ATTRIBUTE_OFFLINE
        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
        | FILE_ATTRIBUTE_RECALL_ON_OPEN;
    attributes & remote.0 != 0
}

pub(crate) fn available_locally(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    !requires_download(metadata.file_attributes())
}

pub fn is_video(path: &Path) -> bool {
    if path.file_stem().is_some_and(|stem| {
        let stem = stem.to_string_lossy().to_ascii_lowercase();
        [".partial", ".part", ".tmp"]
            .iter()
            .any(|suffix| stem.ends_with(suffix))
    }) {
        return false;
    }
    path.extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "mp4"
                    | "mkv"
                    | "mov"
                    | "webm"
                    | "m4v"
                    | "avi"
                    | "wmv"
                    | "flv"
                    | "m2ts"
                    | "mts"
                    | "mpg"
                    | "mpeg"
                    | "3gp"
                    | "ogv"
            )
        })
        .unwrap_or(false)
}

fn infer_game(path: &Path, roots: &[PathBuf]) -> String {
    for root in roots {
        if let Ok(relative) = path.strip_prefix(root) {
            let components: Vec<_> = relative.components().collect();
            for component in components.iter().take(components.len().saturating_sub(1)) {
                let name = component.as_os_str().to_string_lossy();
                if !matches!(name.to_ascii_lowercase().as_str(), "clips" | "sessions") {
                    return name.into_owned();
                }
            }
        }
    }
    "Screen recording".to_owned()
}

fn clip_cache_key(path: &Path, metadata: &fs::Metadata) -> String {
    let mut hasher = DefaultHasher::new();
    3_u8.hash(&mut hasher);
    path.hash(&mut hasher);
    metadata.len().hash(&mut hasher);
    metadata.modified().ok().hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn thumbnail_cache_path(path: &Path, metadata: &fs::Metadata) -> PathBuf {
    app_data_dir()
        .join("thumbnails")
        .join(format!("{}.jpg", clip_cache_key(path, metadata)))
}

fn probe_cache_path(path: &Path, metadata: &fs::Metadata) -> PathBuf {
    app_data_dir()
        .join("metadata")
        .join(format!("{}.json", clip_cache_key(path, metadata)))
}

fn cached_probe(cache_path: &Path) -> Option<ClipProbe> {
    let metadata = cache_path.symlink_metadata().ok()?;
    if !metadata.is_file() || !available_locally(&metadata) || metadata.len() > 1024 * 1024 {
        return None;
    }
    let bytes = fs::read(cache_path).ok()?;
    let probe: ClipProbe = serde_json::from_slice(&bytes).ok()?;
    (probe.width > 0
        && probe.height > 0
        && probe.has_audio != probe.audio_tracks.is_empty()
        && probe.duration_seconds.is_finite()
        && probe.duration_seconds > 0.0)
        .then_some(probe)
}

fn apply_clip_metadata(probe: &mut ClipProbe, path: &Path, file: &fs::Metadata) {
    if let Ok(cache) = SCANNED_METADATA.read()
        && let Some(entry) = cache.get(&clip_cache_key(path, file))
    {
        apply_medal_audio_metadata(probe, entry);
        return;
    }
    if let Some(entry) = medal_clip_metadata(&[path.to_owned()]).remove(path) {
        apply_medal_audio_metadata(probe, &entry);
    }
}

fn cached_playback_probe(path: &Path, file: &fs::Metadata) -> Option<ClipProbe> {
    let mut probe = cached_probe(&probe_cache_path(path, file))?;
    if !probe.frame_rate.is_finite() || probe.frame_rate <= 0.0 {
        return None;
    }
    apply_clip_metadata(&mut probe, path, file);
    Some(probe)
}

pub fn probe_clip(path: &Path) -> Result<ClipProbe, String> {
    let metadata =
        fs::metadata(path).map_err(|error| format!("Could not read the clip. {error}"))?;
    if let Some(probe) = cached_playback_probe(path, &metadata) {
        return Ok(probe);
    }
    let mut probe = read_video_source(path.as_os_str())?;
    apply_clip_metadata(&mut probe, path, &metadata);
    let cache_path = probe_cache_path(path, &metadata);
    if let Ok(bytes) = serde_json::to_vec(&probe) {
        let _ = atomic_write(&cache_path, &bytes);
    }
    Ok(probe)
}

pub(crate) fn read_video_info(path: &Path) -> Result<ClipProbe, String> {
    let mut probe = read_video_source(path.as_os_str())?;
    if let Ok(metadata) = path.metadata() {
        apply_clip_metadata(&mut probe, path, &metadata);
    }
    Ok(probe)
}

pub(crate) fn validated_remote_media_url(value: &str) -> Result<url::Url, String> {
    let url =
        url::Url::parse(value).map_err(|_| "Medal returned an invalid video URL.".to_owned())?;
    let path = url.path().to_ascii_lowercase();
    let cdn_mp4 = url
        .host_str()
        .is_some_and(|host| host == "cdn.medal.tv" || host.ends_with(".cdn.medal.tv"))
        && path.ends_with(".mp4");
    let api_hls = url.host_str() == Some("api-v2.medal.tv")
        && path.starts_with("/hls/")
        && path.ends_with(".m3u8")
        && !path.contains("%2f")
        && !path.contains("%5c");
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
        || !(cdn_mp4 || api_hls)
    {
        return Err("This video does not have a supported Medal video URL.".into());
    }
    Ok(url)
}

pub(crate) fn remote_media_input_arguments(value: &str) -> Result<Vec<&'static str>, String> {
    let url = validated_remote_media_url(value)?;
    let hls = url.host_str() == Some("api-v2.medal.tv");
    let (protocols, formats) = if hls {
        ("https,tls,tcp,crypto", "hls,mov,mp4,m4a,3gp,3g2,mj2,mpegts")
    } else {
        ("https,tls,tcp", "mov,mp4,m4a,3gp,3g2,mj2")
    };
    Ok(vec![
        "-protocol_whitelist",
        protocols,
        "-rw_timeout",
        "10000000",
        "-probesize",
        if hls { "4194304" } else { "524288" },
        "-analyzeduration",
        if hls { "5000000" } else { "500000" },
        "-fpsprobesize",
        if hls { "-1" } else { "3" },
        "-format_whitelist",
        formats,
        "-tls_verify",
        "1",
    ])
}

const PROBE_TTL: Duration = Duration::from_secs(180);
static REMOTE_PROBES: LazyLock<RwLock<HashMap<u64, (Instant, ClipProbe)>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

fn remote_probe_key(url: &url::Url) -> u64 {
    let mut hasher = DefaultHasher::new();
    url.as_str().hash(&mut hasher);
    hasher.finish()
}

pub(crate) fn cached_remote_probe(url: &url::Url) -> Option<ClipProbe> {
    let cache = REMOTE_PROBES.read().ok()?;
    let (created, info) = cache.get(&remote_probe_key(url))?;
    (created.elapsed() < PROBE_TTL).then(|| info.clone())
}

fn cache_remote_probe(url: &url::Url, info: ClipProbe) {
    if let Ok(mut cache) = REMOTE_PROBES.write() {
        cache.retain(|_, (created, _)| created.elapsed() < PROBE_TTL);
        if cache.len() >= 48
            && let Some(oldest) = cache
                .iter()
                .min_by_key(|(_, entry)| entry.0)
                .map(|(key, _)| *key)
        {
            cache.remove(&oldest);
        }
        cache.insert(remote_probe_key(url), (Instant::now(), info));
    }
}

pub(crate) fn probe_remote_clip(
    value: &str,
    stopped: &std::sync::mpsc::Receiver<()>,
) -> Result<ClipProbe, String> {
    let url = validated_remote_media_url(value)?;
    if let Some(info) = cached_remote_probe(&url) {
        return Ok(info);
    }
    let mut command = hidden_command(ffprobe_program());
    command.args(remote_media_input_arguments(value)?);
    let hls = url.host_str() == Some("api-v2.medal.tv");
    if hls {
        command.arg("-show_programs");
    }
    let info = probe_input(command, url.as_str().as_ref(), None, Some(stopped))?;
    if !hls {
        cache_remote_probe(&url, info.clone());
    }
    Ok(info)
}

pub(crate) fn preload_video_header(url: &url::Url, bytes: Vec<u8>) {
    if cached_remote_probe(url).is_some() || !has_movie_header(&bytes) {
        return;
    }
    let mut command = hidden_command(ffprobe_program());
    command.args(["-protocol_whitelist", "pipe", "-f", "mov"]);
    if let Ok(info) = probe_input(command, "pipe:0".as_ref(), Some(bytes), None) {
        cache_remote_probe(url, info);
    }
}

fn has_movie_header(mut bytes: &[u8]) -> bool {
    while bytes.len() >= 8 {
        let length = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
        if length < 8 || length > bytes.len() {
            return false;
        }
        if &bytes[4..8] == b"moov" {
            return true;
        }
        bytes = &bytes[length..];
    }
    false
}

fn read_video_source(source: &std::ffi::OsStr) -> Result<ClipProbe, String> {
    probe_input(hidden_command(ffprobe_program()), source, None, None)
}

fn probe_input(
    mut command: Command,
    source: &std::ffi::OsStr,
    header: Option<Vec<u8>>,
    stopped: Option<&std::sync::mpsc::Receiver<()>>,
) -> Result<ClipProbe, String> {
    command
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration:stream=index,codec_type,width,height,sample_aspect_ratio,duration,avg_frame_rate,r_frame_rate:stream_tags=title,handler_name:stream_disposition=attached_pic,timed_thumbnails,still_image:stream_side_data=rotation",
            "-of",
            "json",
        ])
        .arg(source)
        .stdin(Stdio::null());
    let timeout = Duration::from_secs(if header.is_some() { 2 } else { 20 });
    let result = run_media_process(command, timeout, header, stopped)?;
    if !result.status.success() {
        return Err("Could not read this video’s metadata.".to_owned());
    }
    let value: serde_json::Value = serde_json::from_slice(&result.stdout)
        .map_err(|_| "FFprobe returned invalid video metadata.".to_owned())?;
    parse_probe(&value)
}

fn parse_probe(value: &serde_json::Value) -> Result<ClipProbe, String> {
    let streams = value["streams"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let video = streams
        .iter()
        .find(|stream| {
            stream["codec_type"] == "video"
                && ["attached_pic", "timed_thumbnails", "still_image"]
                    .iter()
                    .all(|flag| stream["disposition"][flag] != 1)
        })
        .ok_or_else(|| "This file has no supported video track.".to_owned())?;
    let mut width = video["width"].as_u64().unwrap_or_default() as u32;
    let mut height = video["height"].as_u64().unwrap_or_default() as u32;
    if width == 0 || height == 0 {
        return Err("This file has no supported video track.".to_owned());
    }
    if let Some((x, y)) = video["sample_aspect_ratio"]
        .as_str()
        .and_then(|v| v.split_once(':'))
        && let (Ok(x), Ok(y)) = (x.parse::<u32>(), y.parse::<u32>())
        && x > 0
        && y > 0
        && x != y
    {
        let aspect = f64::from(x) / f64::from(y);
        width = (f64::from(width) * aspect.min(1.0)).round().max(1.0) as u32;
        height = (f64::from(height) / aspect.max(1.0)).round().max(1.0) as u32;
    }
    if let Some(rotation) = video["side_data_list"]
        .as_array()
        .and_then(|entries| entries.iter().find_map(|data| data["rotation"].as_i64()))
        && rotation.rem_euclid(180) == 90
    {
        std::mem::swap(&mut width, &mut height);
    }
    let frame_rate = [&video["avg_frame_rate"], &video["r_frame_rate"]]
        .into_iter()
        .filter_map(|rate| {
            let (n, d) = rate.as_str()?.split_once('/')?;
            Some(f64::from(n.parse::<u32>().ok()?) / f64::from(d.parse::<u32>().ok()?))
        })
        .find(|rate| rate.is_finite() && *rate > 0.0)
        .unwrap_or(60.0);
    let duration_seconds = [&video["duration"], &value["format"]["duration"]]
        .into_iter()
        .filter_map(|duration| duration.as_str()?.parse::<f64>().ok())
        .find(|duration| duration.is_finite() && *duration > 0.0)
        .ok_or_else(|| "Could not determine this video’s duration.".to_owned())?;
    let program_streams: Option<HashSet<u64>> = value["programs"].as_array().and_then(|programs| {
        let video_index = video["index"].as_u64()?;
        programs.iter().find_map(|program| {
            let streams = program["streams"].as_array()?;
            streams
                .iter()
                .any(|stream| stream["index"].as_u64() == Some(video_index))
                .then(|| {
                    streams
                        .iter()
                        .filter_map(|stream| stream["index"].as_u64())
                        .collect()
                })
        })
    });
    let audio_streams = streams
        .iter()
        .filter(|stream| stream["codec_type"] == "audio")
        .filter(|stream| {
            program_streams.as_ref().is_none_or(|indices| {
                stream["index"]
                    .as_u64()
                    .is_some_and(|index| indices.contains(&index))
            })
        })
        .collect::<Vec<_>>();
    let audio_tracks = audio_streams
        .iter()
        .enumerate()
        .map(|(index, stream)| audio_track_name(&stream["tags"], index))
        .collect::<Vec<_>>();
    let audio_stream_indices = audio_streams
        .iter()
        .map(|stream| {
            stream["index"]
                .as_u64()
                .and_then(|index| u32::try_from(index).ok())
                .unwrap_or(u32::MAX)
        })
        .collect();
    Ok(ClipProbe {
        width,
        height,
        frame_rate,
        duration_seconds,
        has_audio: !audio_tracks.is_empty(),
        audio_tracks,
        audio_stream_indices,
    })
}

fn audio_track_name(tags: &serde_json::Value, index: usize) -> String {
    if let Some(tags) = tags.as_object() {
        for key in ["title", "handler_name"] {
            if let Some(name) = tags
                .iter()
                .find(|(tag, _)| tag.eq_ignore_ascii_case(key))
                .and_then(|(_, value)| value.as_str())
                .map(str::trim)
                .filter(|name| {
                    !name.is_empty()
                        && ![
                            "SoundHandler",
                            "AudioHandler",
                            "Core Media Audio",
                            "Sound Media Handler",
                            "Audio",
                            "Unknown",
                        ]
                        .iter()
                        .any(|generic| name.eq_ignore_ascii_case(generic))
                })
            {
                return name
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .take(80)
                    .collect();
            }
        }
    }
    format!("Track {}", index + 1)
}

pub fn thumbnail(path: &Path) -> Result<PathBuf, String> {
    let metadata =
        fs::metadata(path).map_err(|error| format!("Could not read the clip. {error}"))?;
    if let Some(native) = medal_thumbnail(path) {
        return Ok(native);
    }
    let output_path = thumbnail_cache_path(path, &metadata);
    if valid_thumbnail(&output_path) {
        return Ok(output_path);
    }
    if !available_locally(&metadata) {
        return Err("The clip is only available online.".into());
    }
    let position = cached_probe(&probe_cache_path(path, &metadata))
        .filter(|probe| probe.duration_seconds >= 0.5)
        .map_or(0.0, |probe| (probe.duration_seconds * 0.25).min(15.0));
    generate_thumbnail(path, &output_path, position)?;
    Ok(output_path)
}

fn medal_thumbnail(path: &Path) -> Option<PathBuf> {
    let filename = path.file_name()?;
    if !filename.to_string_lossy().starts_with("MedalTV") {
        return None;
    }
    let root = path
        .parent()?
        .ancestors()
        .take(MAX_SCAN_DEPTH + 2)
        .find(|directory| {
            directory.file_name().is_some_and(|name| {
                name.eq_ignore_ascii_case("Medal") || name.eq_ignore_ascii_case("Medal.tv")
            })
        })?;
    let directory = root.join("Thumbnails");
    if !directory.symlink_metadata().ok()?.is_dir() {
        return None;
    }
    let thumbnail = directory.join(filename).with_extension("jpg");
    valid_thumbnail(&thumbnail).then_some(thumbnail)
}

fn valid_thumbnail(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|metadata| {
        metadata.is_file() && available_locally(&metadata) && metadata.len() < 4 * 1024 * 1024
    }) && image::image_dimensions(path)
        .is_ok_and(|(width, height)| (1..=640).contains(&width) && (1..=640).contains(&height))
}

fn generate_thumbnail(path: &Path, output_path: &Path, position: f64) -> Result<(), String> {
    let directory = output_path
        .parent()
        .ok_or_else(|| "The thumbnail path is invalid.".to_owned())?;
    fs::create_dir_all(directory)
        .map_err(|error| format!("Could not create the thumbnail cache. {error}"))?;
    let temporary_path = directory.join(format!("{}.tmp.jpg", unique_suffix()));
    let mut result = extract_frame(path, &temporary_path, position);
    if position > 0.0 && matches!(result, Ok(false)) {
        result = extract_frame(path, &temporary_path, 0.0);
    }
    let result = result.and_then(|success| {
        if !success {
            return Err("Could not create a thumbnail for this video.".to_owned());
        }
        replace_file(&temporary_path, output_path)
            .map_err(|error| format!("Could not save the thumbnail. {error}"))
    });
    if result.is_err() {
        let _ = fs::remove_file(&temporary_path);
    }
    result
}

fn extract_frame(path: &Path, temporary_path: &Path, position: f64) -> Result<bool, String> {
    let mut command = hidden_command(ffmpeg_program());
    command
        .args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-ss",
            &format!("{position:.3}"),
            "-threads",
            "2",
            "-i",
        ])
        .arg(path)
        .args([
            "-map",
            "0:V:0",
            "-frames:v",
            "1",
            "-vf",
            "scale=640:640:force_original_aspect_ratio=decrease:force_divisible_by=2",
            "-q:v",
            "3",
            "-update",
            "1",
            "-y",
        ])
        .arg(temporary_path)
        .stdin(Stdio::null());
    let result = run_media_command(command, Duration::from_secs(30))?;
    Ok(result.status.success() && valid_thumbnail(temporary_path))
}

pub fn ffmpeg_program() -> PathBuf {
    media_program("MEDAL_FFMPEG", "ffmpeg")
}

pub(crate) fn ffprobe_program() -> PathBuf {
    media_program("MEDAL_FFPROBE", "ffprobe")
}

fn media_program(variable: &str, name: &str) -> PathBuf {
    if let Some(path) = std::env::var_os(variable).filter(|path| !path.is_empty()) {
        return path.into();
    }
    let executable = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let ffmpeg_path = std::env::var_os("MEDAL_FFMPEG").map(PathBuf::from);
    let app_path = std::env::current_exe().ok();
    [ffmpeg_path, app_path]
        .into_iter()
        .flatten()
        .filter_map(|path| {
            path.parent()
                .filter(|dir| !dir.as_os_str().is_empty())
                .map(|dir| dir.join(&executable))
        })
        .find(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from(executable))
}

pub(crate) fn hidden_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command
}

pub(crate) fn run_media_command(command: Command, timeout: Duration) -> Result<Output, String> {
    run_media_process(command, timeout, None, None)
}

fn run_media_process(
    mut command: Command,
    timeout: Duration,
    input: Option<Vec<u8>>,
    stopped: Option<&std::sync::mpsc::Receiver<()>>,
) -> Result<Output, String> {
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    let program = Path::new(command.get_program())
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("Could not start {program}. {error}"))?;
    let _job = match crate::recorder::CaptureJob::attach(&child) {
        Ok(job) => job,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("Could not monitor the video process. {error}"));
        }
    };
    if let Some(bytes) = input
        && let Some(mut stdin) = child.stdin.take()
    {
        std::thread::spawn(move || {
            let _ = stdin.write_all(&bytes);
        });
    }
    let stdout = child
        .stdout
        .take()
        .map(|stream| std::thread::spawn(move || read_command_output(stream)));
    let stderr = child
        .stderr
        .take()
        .map(|stream| std::thread::spawn(move || read_command_output(stream)));
    let started = Instant::now();
    let status = loop {
        if stopped.is_some_and(|rx| {
            matches!(
                rx.try_recv(),
                Err(std::sync::mpsc::TryRecvError::Disconnected)
            )
        }) {
            let _ = child.kill();
            let _ = child.wait();
            break Err("Video playback cancelled.".to_owned());
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if started.elapsed() < timeout => {
                #[cfg(windows)]
                {
                    use std::os::windows::io::AsRawHandle;
                    use windows::Win32::Foundation::{HANDLE, WAIT_FAILED};
                    use windows::Win32::System::Threading::WaitForSingleObject;
                    let remaining = timeout.saturating_sub(started.elapsed()).as_millis().clamp(
                        1,
                        if stopped.is_some() {
                            40
                        } else {
                            u32::MAX as u128 - 1
                        },
                    ) as u32;
                    if unsafe { WaitForSingleObject(HANDLE(child.as_raw_handle()), remaining) }
                        != WAIT_FAILED
                    {
                        continue;
                    }
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err("Video processing timed out.".to_owned());
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(format!("Could not check the video process. {error}"));
            }
        }
    };
    let stdout = stdout
        .and_then(|worker| worker.join().ok())
        .unwrap_or_default();
    let stderr = stderr
        .and_then(|worker| worker.join().ok())
        .unwrap_or_default();
    Ok(Output {
        status: status?,
        stdout,
        stderr,
    })
}

fn read_command_output(mut stream: impl Read) -> Vec<u8> {
    let mut bytes = Vec::new();
    let _ = (&mut stream).take(4 * 1024 * 1024).read_to_end(&mut bytes);
    let _ = std::io::copy(&mut stream, &mut std::io::sink());
    bytes
}

pub(crate) fn unique_suffix() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_ID: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{}-{now}-{}",
        std::process::id(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    )
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "The settings path is invalid.".to_owned())?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("Could not create the settings folder. {error}"))?;
    let temporary_path = parent.join(format!(".settings-{}.tmp", unique_suffix()));
    let result = (|| {
        let mut file: File = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        replace_file(&temporary_path, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary_path);
    }
    result.map_err(|error| format!("Could not save {}. {error}", path.display()))
}

#[cfg(windows)]
fn replace_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    move_file(source, destination, 0x1 | 0x8)
}

pub(crate) fn publish_clip(source: &Path, destination: &Path) -> std::io::Result<()> {
    let parent = destination
        .parent()
        .ok_or_else(|| std::io::Error::other("Choose a destination folder for the clip."))?;
    validate_output_directory(parent).map_err(std::io::Error::other)?;
    #[cfg(windows)]
    {
        move_file(source, destination, 0x8)
    }
    #[cfg(not(windows))]
    {
        fs::hard_link(source, destination)?;
        fs::remove_file(source)
    }
}

#[cfg(windows)]
fn move_file(source: &Path, destination: &Path, flags: u32) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(existing: *const u16, replacement: *const u16, flags: u32) -> i32;
    }
    let source: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination: Vec<u16> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    if unsafe { MoveFileExW(source.as_ptr(), destination.as_ptr(), flags) } == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn replace_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    fs::rename(source, destination)
}
