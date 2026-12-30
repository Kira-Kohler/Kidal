use crate::{library, medal_settings};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

const IMPORTED: &str = "bvOYu0GmuA";
const SCHEMA_VERSION: i64 = 6;
const UNAVAILABLE: &str = "Open Medal once with the same account to set up its local library.";
const INCOMPATIBLE: &str =
    "This version of the Medal library is not supported. The clip is still on this PC.";

fn database_error(error: rusqlite::Error) -> String {
    format!("Medal library update failed. {error}")
}

fn local_id() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| "Could not create a local video ID.")?;
    bytes[6] = (bytes[6] & 15) | 64;
    bytes[8] = (bytes[8] & 63) | 128;
    let id = format!("{:032x}", u128::from_be_bytes(bytes));
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &id[..8],
        &id[8..12],
        &id[12..16],
        &id[16..20],
        &id[20..]
    ))
}

fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
}

fn rate(value: &Value) -> Option<f64> {
    let (n, d) = value.as_str()?.split_once('/')?;
    let fps = n.parse::<f64>().ok()? / d.parse::<f64>().ok()?;
    (fps.is_finite() && fps > 0.0).then_some(fps)
}

fn video_metadata(clip: &Path) -> Result<Value, String> {
    let mut command = library::hidden_command(library::ffprobe_program());
    command.args(["-v","error","-protocol_whitelist","file","-show_entries",
        "format=duration,format_name,bit_rate:stream=index,codec_type,width,height,codec_name,pix_fmt,bit_rate,avg_frame_rate,r_frame_rate,sample_rate:stream_tags=title,handler_name",
        "-of","json","-i"]).arg(clip);
    let output = library::run_media_command(command, Duration::from_secs(12))?;
    let problem = "The saved video could not be inspected for Medal.";
    if !output.status.success() {
        return Err(problem.into());
    }
    let info: Value = serde_json::from_slice(&output.stdout).map_err(|_| problem)?;
    let streams = info["streams"].as_array().ok_or(problem)?;
    let video = streams
        .iter()
        .find(|s| s["codec_type"] == "video")
        .ok_or(problem)?;
    let format = &info["format"];
    let mut tracks = Vec::new();
    for stream in streams.iter().filter(|s| s["codec_type"] == "audio") {
        let mut track = json!({
            "index":stream["index"],
            "codecName":stream["codec_name"],
            "sampleRate":number(&stream["sample_rate"]).unwrap_or(48000.0) as u64,
            "bitRate":number(&stream["bit_rate"]).unwrap_or_default() as u64
        });
        if let Some(title) = stream["tags"]["title"]
            .as_str()
            .or_else(|| stream["tags"]["handler_name"].as_str())
            && !matches!(title, "" | "SoundHandler")
        {
            track["title"] = json!(title);
        }
        tracks.push(track);
    }
    Ok(json!({
        "isImport":true,
        "title":clip.file_stem().and_then(|s|s.to_str()).ok_or(problem)?,
        "clipDuration":number(&format["duration"]).ok_or(problem)?,
        "formatName":format["format_name"],
        "width":video["width"].as_u64().ok_or(problem)?,
        "height":video["height"].as_u64().ok_or(problem)?,
        "codecName":video["codec_name"].as_str().ok_or(problem)?,
        "colorSpace":video["pix_fmt"],
        "bitRate":number(&format["bit_rate"]).unwrap_or_default() as u64,
        "frameRate":rate(&video["avg_frame_rate"]).or_else(||rate(&video["r_frame_rate"])).ok_or(problem)?,
        "audioStreams":tracks,
        "tags":[],"userTags":[],"playerTags":[],"collections":[],
        "isFavorited":false,"isPlaceholder":false
    }))
}

#[cfg(windows)]
fn file_identity(file: &File) -> Result<(String, String), String> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(|e| e.to_string())?;
    let index = ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64;
    Ok((
        format!("win32:{:x}", info.dwVolumeSerialNumber),
        index.to_string(),
    ))
}

#[cfg(not(windows))]
fn file_identity(_file: &File) -> Result<(String, String), String> {
    Err("Registering clips requires Medal for Windows.".into())
}

fn regular(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.is_file() && library::available_locally(&m))
}

fn checked_folder(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
        && path
            .canonicalize()
            .is_ok_and(|p| library::comparable_path(&p) == library::comparable_path(path))
}

fn catalog(root: &Path, profile: &str, signed_in: Option<&str>) -> Result<PathBuf, String> {
    if profile.is_empty() || profile.len() > 32 || !profile.bytes().all(|c| c.is_ascii_digit()) {
        return Err(UNAVAILABLE.into());
    }
    if signed_in.is_some_and(|id| id != profile) {
        return Err(
            "Kidal and Medal are signed in to different accounts. Skipped this clip.".into(),
        );
    }
    let folder = root.join("Databases");
    let db = folder.join(format!("medal-{profile}.db"));
    if !checked_folder(&folder) || !regular(&db) {
        return Err(UNAVAILABLE.into());
    }
    Ok(db)
}

fn open_catalog(db: &Path) -> Result<Connection, String> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_NOFOLLOW
        | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE;
    let connection = Connection::open_with_flags(db, flags).map_err(database_error)?;
    connection
        .busy_timeout(Duration::from_secs(4))
        .map_err(database_error)?;
    connection
        .execute_batch(
            "PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;",
        )
        .map_err(database_error)?;
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(database_error)?;
    if version!=SCHEMA_VERSION || connection.prepare("SELECT local_content_id, remote_content_id, video_path, category_id, created_at, thumbnail_path, metadata FROM contents LIMIT 0").is_err() {
        return Err(INCOMPATIBLE.into());
    }
    Ok(connection)
}

fn contains(connection: &Connection, clip: &Path) -> Result<bool, String> {
    connection.query_row("SELECT EXISTS(SELECT 1 FROM contents WHERE replace(video_path, '/', char(92))=?1 COLLATE NOCASE)",[clip.to_string_lossy().replace('/',"\\")],|row|row.get(0)).map_err(database_error)
}

pub(crate) fn register(clip: &Path, signed_in: Option<&str>) -> Result<(), String> {
    let clips = library::medal_clip_directory().ok_or(UNAVAILABLE)?;
    let root = clips.parent().ok_or(UNAVAILABLE)?;
    if clip.parent() != Some(&clips)
        || !library::is_video(clip)
        || !regular(clip)
        || !checked_folder(&clips)
    {
        return Err(
            "Only completed recordings in the Medal clips folder can be registered.".into(),
        );
    }
    let profile = medal_settings::active_user_id().ok_or(UNAVAILABLE)?;
    let db = catalog(root, &profile, signed_in)?;
    let mut connection = open_catalog(&db)?;
    if contains(&connection, clip)? {
        return Ok(());
    }
    let mut meta = video_metadata(clip)?;
    let preview = library::thumbnail(clip)?;
    let image = fs::read(preview).map_err(|e| e.to_string())?;
    let thumbnails = root.join("Thumbnails");
    if !checked_folder(&thumbnails) {
        return Err("Medal’s thumbnail folder is unavailable.".into());
    }
    let id = local_id()?;
    let thumbnail = thumbnails.join(format!("Kidal-{id}.jpg"));
    let file = File::open(clip).map_err(|e| e.to_string())?;
    let attr = file.metadata().map_err(|e| e.to_string())?;
    let (volume, inode) = file_identity(&file)?;
    let created = attr
        .created()
        .or_else(|_| attr.modified())
        .map_err(|e| e.to_string())?
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs() as i64;
    meta["contentSize"] = json!(attr.len());
    meta["contentInode"] = json!(inode);
    meta["volumeId"] = json!(volume);
    let mut output = File::create_new(&thumbnail).map_err(|e| e.to_string())?;
    let result = (|| {
        output
            .write_all(&image)
            .and_then(|_| output.sync_all())
            .map_err(|e| e.to_string())?;
        meta["thumbnailSize"] = json!(image.len());
        meta["thumbnailInode"] = json!(file_identity(&output)?.1);
        drop(output);
        if medal_settings::active_user_id().as_deref() != Some(&profile)
            || !regular(clip)
            || file_identity(&File::open(clip).map_err(|e| e.to_string())?)? != (volume, inode)
        {
            return Err("The active Medal account or clip changed during registration.".into());
        }
        insert_clip(&mut connection, clip, &thumbnail, &id, created, &meta)
    })();
    if !matches!(result, Ok(true)) {
        let _ = fs::remove_file(&thumbnail);
    }
    result.map(|_| ())
}

fn insert_clip(
    connection: &mut Connection,
    clip: &Path,
    thumbnail: &Path,
    id: &str,
    created: i64,
    meta: &Value,
) -> Result<bool, String> {
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(database_error)?;
    if contains(&tx, clip)? {
        return Ok(false);
    }
    let rows=tx.execute("INSERT INTO contents (created_at,category_id,video_path,thumbnail_path,metadata,local_content_id) VALUES (?1,?2,?3,?4,jsonb(?5),?6)",
        params![created,IMPORTED,clip.to_string_lossy(),thumbnail.to_string_lossy(),meta.to_string(),id]).map_err(database_error)?;
    if rows != 1 {
        return Err(INCOMPATIBLE.into());
    }
    tx.commit().map_err(database_error)?;
    Ok(true)
}
