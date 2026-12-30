use rusqlite::{Connection, OpenFlags, types::ValueRef};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

const READ_ERROR: &str = "Could not read the Medal favorites catalog.";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Catalog {
    pub local: HashSet<PathBuf>,
    pub remote: BTreeSet<String>,
    pub links: HashMap<String, PathBuf>,
}

pub fn read(settings: &super::Config, user: &str) -> Result<Option<Catalog>, String> {
    let filename = catalog_name(user)?;
    let configured = super::medal_clip_directory()
        .as_deref()
        .and_then(database_folder);
    let use_selected = configured.is_none();
    let selected = std::iter::once(&settings.capture.output_directory)
        .chain(&settings.import_directories)
        .take_while(|_| use_selected)
        .filter_map(|path| database_folder(path));
    let fallback = std::env::var_os("APPDATA").map(|path| PathBuf::from(path).join("Medal"));
    read_first(
        configured.into_iter().chain(selected).chain(fallback),
        &filename,
    )
}

fn catalog_name(user: &str) -> Result<String, String> {
    if user.is_empty() || user.len() > 32 || !user.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Invalid Medal account for favorites.".into());
    }
    Ok(format!("medal-{user}.db"))
}

fn local_path(path: &Path) -> bool {
    #[cfg(windows)]
    if !matches!(
        path.components().next(),
        Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_))
    ) {
        return false;
    }
    path.is_absolute()
        && !path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
}

fn database_folder(path: &Path) -> Option<PathBuf> {
    if !local_path(path) {
        return None;
    }
    for folder in path.ancestors() {
        let name = folder.file_name()?;
        if ["Clips", "Imports", "Edits", "Reels", "Screenshots"]
            .iter()
            .any(|candidate| name.eq_ignore_ascii_case(candidate))
        {
            return Some(folder.parent()?.join("Databases"));
        }
        if name.eq_ignore_ascii_case("exports")
            && let Some(editor) = folder.parent()
            && editor
                .file_name()
                .is_some_and(|s| s.eq_ignore_ascii_case("Video-Editor"))
        {
            return Some(editor.parent()?.join("Databases"));
        }
    }
    None
}

fn metadata(path: &Path) -> Result<Option<fs::Metadata>, String> {
    match fs::symlink_metadata(path) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(READ_ERROR.into()),
    }
}

fn read_first(
    folders: impl IntoIterator<Item = PathBuf>,
    filename: &str,
) -> Result<Option<Catalog>, String> {
    let mut seen = HashSet::new();
    for folder in folders {
        if !local_path(&folder) || !seen.insert(super::comparable_path(&folder)) {
            continue;
        }
        let Some(directory) = metadata(&folder)? else {
            continue;
        };
        if !directory.is_dir() {
            return Err(READ_ERROR.into());
        }
        let path = folder.join(filename);
        let Some(file) = metadata(&path)? else {
            continue;
        };
        if !file.is_file() || !super::available_locally(&file) {
            return Err(READ_ERROR.into());
        }
        return open_catalog(&path).map(Some).map_err(|_| READ_ERROR.into());
    }
    Ok(None)
}

fn open_catalog(path: &Path) -> rusqlite::Result<Catalog> {
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE,
    )?;
    connection.busy_timeout(Duration::from_millis(350))?;
    connection.execute_batch(
        "PRAGMA query_only=ON; PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY;",
    )?;
    query_catalog(&connection)
}

fn content_id(value: ValueRef<'_>) -> Option<String> {
    let id = match value {
        ValueRef::Integer(number) if number > 0 => return Some(number.to_string()),
        ValueRef::Text(bytes) if (1..=128).contains(&bytes.len()) => {
            std::str::from_utf8(bytes).ok()?
        }
        _ => return None,
    };
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        || !id.bytes().any(|b| b.is_ascii_alphanumeric())
        || matches!(
            id.to_ascii_lowercase().as_str(),
            "0" | "-1" | "null" | "undefined" | "placeholder"
        )
    {
        return None;
    }
    Some(id.to_owned())
}

fn video_path(value: ValueRef<'_>) -> Option<PathBuf> {
    let raw = value.as_str().ok()?;
    if raw.len() > 32_767 || raw.chars().any(char::is_control) {
        return None;
    }
    let path = Path::new(raw);
    (local_path(path) && super::is_video(path)).then(|| super::comparable_path(path))
}

fn query_catalog(connection: &Connection) -> rusqlite::Result<Catalog> {
    let mut query = connection.prepare(
        "SELECT video_path, remote_content_id,
                CASE WHEN json_type(metadata, '$.remoteContent.contentId') IN ('text', 'integer')
                     THEN json_extract(metadata, '$.remoteContent.contentId') END,
                coalesce(json_extract(metadata, '$.isFavorited'),
                         json_extract(metadata, '$.remoteContent.userSaved'), 0) IN (1, '1', 'true')
         FROM contents
         WHERE CASE WHEN length(metadata) BETWEEN 1 AND 4194304 AND json_valid(metadata, 9)
               THEN json_type(metadata) = 'object'
                AND coalesce(json_extract(metadata, '$.isPlaceholder'), 0) IN (0, '0', 'false')
                AND coalesce(json_extract(metadata, '$.isDeleted'), 0) IN (0, '0', 'false')
                AND coalesce(json_extract(metadata, '$.deletedAt'), 0) IN (0, '0', '')
                AND coalesce(json_extract(metadata, '$.remoteContent.isPlaceholder'), 0) IN (0, '0', 'false')
                AND coalesce(json_extract(metadata, '$.remoteContent.isDeleted'), 0) IN (0, '0', 'false')
                AND coalesce(json_extract(metadata, '$.remoteContent.deletedAt'), 0) IN (0, '0', '')
                AND coalesce(json_extract(metadata, '$.remoteContent.policyRemoved'), 0) IN (0, '0', 'false')
               ELSE 0 END",
    )?;
    let mut catalog = Catalog::default();
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let path = video_path(row.get_ref(0)?);
        let fallback = row.get_ref(2)?;
        let id = content_id(row.get_ref(1)?).or_else(|| content_id(fallback));
        if row.get::<_, bool>(3)? {
            if let Some(path) = &path {
                catalog.local.insert(path.clone());
            }
            if let Some(id) = &id {
                catalog.remote.insert(id.clone());
            }
        }
        if let (Some(id), Some(path)) = (id, path) {
            let existing = catalog.links.entry(id).or_insert_with(|| path.clone());
            if (catalog.local.contains(&path), &path)
                > (catalog.local.contains(existing), &*existing)
            {
                *existing = path;
            }
        }
    }
    Ok(catalog)
}
