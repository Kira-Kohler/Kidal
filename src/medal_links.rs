use rusqlite::{Connection, OpenFlags, types::ValueRef};
use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

const PREFIX: &[u8] = b"https://medal.tv/games/";
const DATABASE_ERROR: &str = "Could not read the local Medal database.";

fn database_directories(path: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    path.ancestors().skip(1).filter_map(|directory| {
        let name = directory.file_name()?;
        let parent = directory.parent()?;
        if ["Clips", "Imports", "Edits"]
            .iter()
            .any(|folder| name.eq_ignore_ascii_case(folder))
        {
            Some(parent.join("Databases"))
        } else if name.eq_ignore_ascii_case("exports")
            && parent.file_name()?.eq_ignore_ascii_case("Video-Editor")
        {
            Some(parent.parent()?.join("Databases"))
        } else {
            None
        }
    })
}

fn open_database(path: &Path) -> Result<Connection, String> {
    let mut uri = url::Url::from_file_path(path).map_err(|_| DATABASE_ERROR)?;
    uri.set_query(Some("mode=ro"));
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_URI
        | OpenFlags::SQLITE_OPEN_NOFOLLOW
        | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE;
    let connection =
        Connection::open_with_flags(uri.as_str(), flags).map_err(|_| DATABASE_ERROR)?;
    connection
        .busy_timeout(std::time::Duration::from_millis(350))
        .map_err(|_| DATABASE_ERROR)?;
    connection
        .execute_batch(
            "PRAGMA query_only = ON; PRAGMA trusted_schema = OFF; PRAGMA temp_store = MEMORY;",
        )
        .map_err(|_| DATABASE_ERROR)?;
    Ok(connection)
}

fn token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
}

fn boundary(byte: u8) -> bool {
    !byte.is_ascii_graphic() || matches!(byte, b'"' | b'\'')
}

fn stored_url<'a>(blob: &'a [u8], start: usize, id: &[u8]) -> Option<&'a str> {
    let after_prefix = &blob[start + PREFIX.len()..];
    let slug_len = after_prefix
        .iter()
        .take_while(|&&byte| token_byte(byte))
        .count();
    if slug_len == 0 || slug_len > 256 {
        return None;
    }
    let tail = after_prefix[slug_len..]
        .strip_prefix(b"/clips/")?
        .strip_prefix(id)?;
    if tail.first().is_some_and(|&byte| !boundary(byte)) {
        return None;
    }
    let end = blob.len() - tail.len();
    let length_prefixed =
        start >= 2 && blob[start - 2] == 0xc7 && usize::from(blob[start - 1]) == end - start;
    if start > 0 && !boundary(blob[start - 1]) && !length_prefixed {
        return None;
    }
    std::str::from_utf8(&blob[start..end]).ok()
}

fn find_links(
    connection: &Connection,
    requested: &str,
    found: &mut HashMap<String, Option<String>>,
) -> rusqlite::Result<()> {
    let has_contents: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'contents')",
        [],
        |row| row.get(0),
    )?;
    if !has_contents {
        return Ok(());
    }
    let mut query = connection.prepare(
        "SELECT lower(replace(video_path, char(92), '/')), remote_content_id, metadata
         FROM contents
         WHERE lower(replace(video_path, char(92), '/')) IN (SELECT value FROM json_each(?1))
           AND length(remote_content_id) BETWEEN 1 AND 128
           AND length(metadata) BETWEEN 1 AND 4194304",
    )?;
    let mut rows = query.query([requested])?;
    while let Some(row) = rows.next()? {
        let video = row.get_ref(0)?.as_str()?;
        if matches!(found.get(video), Some(None)) {
            continue;
        }
        let (ValueRef::Text(id), ValueRef::Blob(blob)) = (row.get_ref(1)?, row.get_ref(2)?) else {
            continue;
        };
        if !id.iter().copied().all(token_byte) {
            continue;
        }
        for (start, bytes) in blob.windows(PREFIX.len()).enumerate() {
            if bytes == PREFIX
                && let Some(url) = stored_url(blob, start, id)
            {
                if let Some(previous) = found.get_mut(video) {
                    *previous = None;
                    break;
                }
                found.insert(video.to_owned(), Some(url.to_owned()));
            }
        }
    }
    Ok(())
}

fn normalized_path(path: &Path) -> Option<String> {
    if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return None;
    }
    let raw = path.to_str()?;
    let normalized = raw
        .strip_prefix(r"\\?\")
        .unwrap_or(raw)
        .replace('\\', "/")
        .to_ascii_lowercase();
    if normalized.starts_with("//") || normalized.starts_with("unc/") {
        return None;
    }
    Some(normalized)
}

pub fn lookup(path: &Path) -> Result<Option<String>, String> {
    Ok(lookup_many(&[path.to_owned()])?.remove(path))
}

pub fn lookup_many(paths: &[PathBuf]) -> Result<HashMap<PathBuf, String>, String> {
    let mut originals = HashMap::<String, Vec<&PathBuf>>::new();
    let mut libraries = HashMap::<String, (PathBuf, Vec<String>)>::new();
    for path in paths {
        let mut directories = database_directories(path).peekable();
        if directories.peek().is_none() {
            continue;
        }
        let Some(video) = normalized_path(path) else {
            continue;
        };
        let aliases = originals.entry(video.clone()).or_default();
        aliases.push(path);
        if aliases.len() > 1 {
            continue;
        }
        for directory in directories {
            let Some(key) = normalized_path(&directory) else {
                continue;
            };
            let (_, videos) = libraries
                .entry(key)
                .or_insert_with(|| (directory, Vec::new()));
            videos.push(video.clone());
        }
    }
    let mut found = HashMap::new();
    for (directory, videos) in libraries.into_values() {
        match directory.symlink_metadata() {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => continue,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(DATABASE_ERROR.to_owned()),
        }
        let requested = serde_json::to_string(&videos).map_err(|_| DATABASE_ERROR)?;
        for entry in fs::read_dir(directory).map_err(|_| DATABASE_ERROR)? {
            let entry = entry.map_err(|_| DATABASE_ERROR)?;
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if !name.starts_with("medal-")
                || !name.ends_with(".db")
                || !entry.file_type().map_err(|_| DATABASE_ERROR)?.is_file()
                || !crate::library::available_locally(
                    &entry.metadata().map_err(|_| DATABASE_ERROR)?,
                )
            {
                continue;
            }
            let connection = open_database(&entry.path())?;
            find_links(&connection, &requested, &mut found).map_err(|_| DATABASE_ERROR)?;
        }
    }
    let mut links = HashMap::new();
    for (video, link) in found {
        if let (Some(link), Some(paths)) = (link, originals.get(&video)) {
            for path in paths {
                links.insert((*path).clone(), link.clone());
            }
        }
    }
    Ok(links)
}
