pub mod chat;
pub mod favorites;
pub mod people;
pub mod stories;

use reqwest::blocking::{Body, Client, Response};
use reqwest::header::{HeaderMap, HeaderValue};
use serde_json::{Value, json};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use url::Url;
use zeroize::Zeroizing;

const API_BASE: &str = "https://api-v2.medal.tv/";
const CONTENT_INCLUDE: &str =
    "content_poster,content_category,content_state,user_stats,user_follow_status";
const MAX_JSON_BYTES: u64 = 8 * 1024 * 1024;
const MAX_THUMBNAIL_BYTES: u64 = 8 * 1024 * 1024;
const FEED_INCLUDE: &str = "content_poster,content_state";
pub const CREATOR_MEDAL_ID: &str = "205776924";

#[derive(Clone, Debug)]
pub enum UserBadge {
    KidalCreator,
    Medal {
        name: String,
        description: String,
        icon: Option<String>,
    },
}

#[derive(Clone, Debug, Default)]
pub struct Profile {
    pub id: String,
    pub username: String,
    pub description: String,
    pub avatar_url: Option<String>,
    pub banner_url: Option<String>,
    pub badges: Arc<[UserBadge]>,
    pub is_following: Option<bool>,
    pub follows_you: bool,
    pub has_story: bool,
    pub followers: Option<u64>,
    pub following: Option<u64>,
    pub clips: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct RemoteClip {
    pub id: String,
    pub game: String,
    pub created: i64,
    pub size_bytes: u64,
    pub title: String,
    pub description: String,
    pub username: String,
    pub author_id: String,
    pub author_badges: Arc<[UserBadge]>,
    pub share_url: Option<String>,
    pub video_url: Option<String>,
    pub thumbnail_url: Option<String>,
    pub likes: u64,
    pub liked: bool,
    pub privacy: u8,
    pub rank: Option<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct RemoteGame {
    pub id: String,
    pub name: String,
    pub icon_url: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct FeaturedGame {
    pub id: String,
    pub title: String,
    pub description: String,
    pub header: String,
    pub thumbnail_url: Option<String>,
    pub cta_label: String,
    pub cta_url: Option<String>,
    pub category_slug: Option<String>,
    pub clip: Option<RemoteClip>,
}

#[derive(Clone, Debug, Default)]
pub struct ClipPage {
    pub clips: Vec<RemoteClip>,
    pub next: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct RemoteAlbum {
    pub id: String,
    pub name: String,
    pub count: u64,
    pub shared: bool,
    pub writable: bool,
}

#[derive(Clone, Debug)]
pub enum AlbumChange {
    Create(String, Vec<String>),
    Rename(RemoteAlbum, String),
    Delete(RemoteAlbum),
    Add(RemoteAlbum, Vec<String>),
    Remove(RemoteAlbum, String),
}

impl AlbumChange {
    pub fn target(&self) -> Option<&RemoteAlbum> {
        match self {
            Self::Create(_, _) => None,
            Self::Rename(album, _)
            | Self::Delete(album)
            | Self::Add(album, _)
            | Self::Remove(album, _) => Some(album),
        }
    }

    fn endpoint(&self) -> Result<String, String> {
        let endpoint = if let Some(album) = self.target() {
            validate_id(&album.id)?;
            if !album.writable {
                return Err("You do not have permission to change this album.".into());
            }
            format!("collections/{}", album.id)
        } else {
            "collections".to_owned()
        };
        if let Self::Create(name, _) | Self::Rename(_, name) = self
            && (name.trim().is_empty()
                || name.trim().chars().count() > 64
                || name.chars().any(char::is_control))
        {
            return Err("Use an album name between 1 and 64 characters.".into());
        }
        if let Self::Create(_, ids) | Self::Add(_, ids) = self {
            for id in ids {
                validate_id(id)?;
            }
        }
        if let Self::Remove(_, id) = self {
            validate_id(id)?;
        }
        Ok(endpoint)
    }

    fn check_current(&self, albums: &[RemoteAlbum]) -> Result<(), String> {
        if let Some(expected) = self.target() {
            let current = albums
                .iter()
                .find(|album| album.id == expected.id)
                .ok_or_else(|| {
                    "This album is no longer available. Refresh your albums.".to_owned()
                })?;
            if !current.writable
                || current.shared != expected.shared
                || current.name != expected.name
            {
                return Err("This album changed on Medal. Refresh it before saving.".into());
            }
        }
        if let AlbumChange::Create(name, _) | AlbumChange::Rename(_, name) = self
            && albums.iter().any(|album| {
                album.name.trim().to_lowercase() == name.trim().to_lowercase()
                    && self.target().is_none_or(|target| target.id != album.id)
            })
        {
            return Err(
                "An album with that name already exists on Medal. Refresh to see it.".into(),
            );
        }
        Ok(())
    }

    fn request(&self) -> Result<(reqwest::Method, String, Option<Value>), String> {
        use reqwest::Method;
        let endpoint = self.endpoint()?;
        let (method, body) = match self {
            Self::Create(name, ids) => (
                Method::POST,
                Some(json!({"name": name.trim(), "addContentIds": ids})),
            ),
            Self::Rename(_, name) => (Method::PATCH, Some(json!({"name": name.trim()}))),
            Self::Delete(_) => (Method::DELETE, None),
            Self::Add(_, ids) => (Method::PUT, Some(json!({"addContentIds": ids}))),
            Self::Remove(_, id) => (Method::PUT, Some(json!({"removeContentIds": [id]}))),
        };
        Ok((method, endpoint, body))
    }
}

fn parse_album_members(
    value: &Value,
    members: &mut std::collections::HashSet<String>,
) -> Result<(), String> {
    let entries = match value.get("content") {
        Some(Value::Array(entries)) => entries,
        Some(Value::Null) => return Ok(()),
        _ => return Err("Medal returned an unsupported album membership list.".into()),
    };
    for entry in entries {
        let id = entry
            .get(0)
            .or_else(|| entry.get("contentId"))
            .unwrap_or(entry);
        let id = identifier(Some(id))
            .ok_or_else(|| "Medal returned an invalid album clip.".to_owned())?;
        validate_id(&id)?;
        members.insert(id);
    }
    Ok(())
}

fn parse_album(value: &Value, user_id: &str) -> Result<RemoteAlbum, String> {
    let id = identifier(value.get("collectionId"))
        .ok_or_else(|| "Medal returned an album without an ID.".to_owned())?;
    validate_id(&id)?;
    let owner = identifier(
        value
            .pointer("/user/userId")
            .or_else(|| value.get("userId")),
    );
    Ok(RemoteAlbum {
        id,
        name: string(value, "name"),
        count: number(value, "numContents"),
        shared: value
            .get("sharedAt")
            .is_some_and(|v| !v.is_null() && v.as_u64() != Some(0))
            || json_flag(value.get("isShared")) == Some(true),
        writable: json_flag(value.get("canContribute")) != Some(false)
            && owner.as_deref().is_none_or(|id| id == user_id),
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Privacy {
    Public,
    #[default]
    Unlisted,
}

impl Privacy {
    pub fn value(self) -> u8 {
        match self {
            Self::Public => 0,
            Self::Unlisted => 1,
        }
    }
}

#[derive(Clone, Debug)]
pub struct UploadProgress {
    pub sent: u64,
    pub total: u64,
    pub stage: String,
    pub content_id: Option<String>,
}

pub struct ApiClient {
    user_id: String,
    client_id: String,
    client: Client,
    media_client: Client,
}

impl ApiClient {
    pub fn new(user_id: String, key: Zeroizing<String>) -> Result<Self, String> {
        validate_id(&user_id)?;
        if key.is_empty() {
            return Err("Sign in to your Medal account first.".into());
        }
        let authentication = Zeroizing::new(format!("{},{}", user_id, key.as_str()));
        let mut authentication_header = HeaderValue::from_str(&authentication)
            .map_err(|_| "The Medal session is invalid. Sign in again.".to_owned())?;
        authentication_header.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert("X-Authentication", authentication_header);
        headers.insert("Accept", HeaderValue::from_static("application/json"));
        headers.insert(
            "Medal-User-Agent",
            HeaderValue::from_static("Kidal/0.2.0 (Windows; string_id_v2)"),
        );
        let client = client_builder(Duration::from_secs(30))
            .default_headers(headers)
            .build()
            .map_err(|_| "Could not initialize the Medal connection.".to_owned())?;
        let media_client = client_builder(Duration::from_secs(30 * 60))
            .build()
            .map_err(|_| "Could not initialize the media connection.".to_owned())?;
        Ok(Self {
            user_id,
            client_id: client_identifier()?,
            client,
            media_client,
        })
    }

    fn get(&self, endpoint: &str) -> Result<Value, String> {
        response_json(
            self.client
                .get(api_url(endpoint)?)
                .send()
                .map_err(network_error)?,
        )
    }

    fn write(&self, endpoint: &str, body: &Value) -> Result<Value, String> {
        response_json(
            self.client
                .post(api_url(endpoint)?)
                .json(body)
                .send()
                .map_err(network_error)?,
        )
    }

    pub fn profile(&self) -> Result<Profile, String> {
        let profile =
            parse_profile(&self.get("users/@me?include=user_stats,user_icon,user_story")?)?;
        if profile.id != self.user_id {
            return Err("Medal returned a profile for a different account. Sign in again.".into());
        }
        Ok(profile)
    }

    pub fn update_profile(&self, username: &str, description: &str) -> Result<Profile, String> {
        let username = username.trim();
        if !(3..=100).contains(&username.chars().count()) || username.chars().any(char::is_control)
        {
            return Err("Use a Medal username between 3 and 100 characters.".into());
        }
        if description.chars().count() > 1000 {
            return Err("Keep your profile description below 1,000 characters.".into());
        }
        self.write(
            &format!("users/{}", self.user_id),
            &json!({"userName": username, "slogan": description}),
        )?;
        self.profile()
    }

    pub fn user_clips(&self, cursor: Option<&str>) -> Result<ClipPage, String> {
        self.clips_by_author(&self.user_id, cursor)
    }

    pub fn clips_by_author(&self, user_id: &str, cursor: Option<&str>) -> Result<ClipPage, String> {
        validate_id(user_id)?;
        let endpoint = format!(
            "content?userId={user_id}&limit=24&offset=0&sortBy=publishedAt&sortDirection=DESC&include={CONTENT_INCLUDE}"
        );
        let address = cursor.unwrap_or(&endpoint);
        let mut page = parse_page(self.get(address)?)?;
        if page.clips.len() == 24 && page.next.is_none() {
            let mut next = api_url(address)?;
            let offset = next
                .query_pairs()
                .find(|(key, _)| key == "offset")
                .and_then(|(_, value)| value.parse::<u64>().ok())
                .unwrap_or_default();
            let parameters = next
                .query_pairs()
                .filter(|(key, _)| key != "offset")
                .map(|(key, value)| (key.into_owned(), value.into_owned()))
                .collect::<Vec<_>>();
            next.set_query(None);
            next.query_pairs_mut()
                .extend_pairs(parameters)
                .append_pair("offset", &offset.saturating_add(24).to_string());
            page.next = Some(next.into());
        }
        Ok(page)
    }

    pub fn feed(&self, cursor: Option<&str>) -> Result<ClipPage, String> {
        let endpoint = format!("feeds/content/trending?limit=24&include={FEED_INCLUDE}");
        parse_page(self.get(cursor.unwrap_or(&endpoint))?)
    }

    pub fn friends_clips(&self, cursor: Option<&str>) -> Result<ClipPage, String> {
        let endpoint =
            format!("feeds/content/now?includeTypes=FOLLOWED_USER&limit=24&include={FEED_INCLUDE}");
        parse_friend_stories(self.get(cursor.unwrap_or(&endpoint))?)
    }

    pub fn followed_games(&self) -> Result<Vec<RemoteGame>, String> {
        let value = self.get(&format!("users/{}/categories?limit=150", self.user_id))?;
        let items = value
            .as_array()
            .ok_or_else(|| "Medal returned an unsupported followed-games response.".to_owned())?;
        items.iter().map(parse_game).collect()
    }

    pub fn game_top10(&self, category_id: &str) -> Result<ClipPage, String> {
        validate_id(category_id)?;
        parse_top10(self.get(&format!("categories/{category_id}/top10Story"))?)
    }

    pub fn game_clips(&self, category_id: &str, cursor: Option<&str>) -> Result<ClipPage, String> {
        validate_id(category_id)?;
        let endpoint = format!(
            "feeds/content/trending?categoryId={category_id}&limit=24&include={FEED_INCLUDE}"
        );
        parse_page(self.get(cursor.unwrap_or(&endpoint))?)
    }

    pub fn game_by_slug(&self, slug: &str) -> Result<RemoteGame, String> {
        validate_id(slug)?;
        parse_game(&self.get(&format!("categories/slug/{slug}"))?)
    }

    pub fn featured_games(&self) -> Result<Vec<FeaturedGame>, String> {
        parse_featured_games(
            self.get("feeds/home/announcements?acceptedTypes=FEATURED_DEV,EVENT,FEATURED_QUEST")?,
        )
    }

    pub fn delete_clip(&self, content_id: &str) -> Result<(), String> {
        let content = self.content(content_id)?;
        require_owned_clip(&content, &self.user_id)?;
        response_json(
            self.client
                .delete(api_url(&format!("content/{content_id}"))?)
                .send()
                .map_err(network_error)?,
        )?;
        Ok(())
    }

    pub fn content(&self, id: &str) -> Result<RemoteClip, String> {
        validate_id(id)?;
        parse_clip(&self.get(&format!("content/{id}?include={CONTENT_INCLUDE}"))?)
    }

    pub fn clip(&self, id: &str) -> Result<RemoteClip, String> {
        self.content(id)
    }

    pub fn albums(&self) -> Result<Vec<RemoteAlbum>, String> {
        let value = self.get("collections")?;
        let entries = value
            .as_array()
            .or_else(|| value.get("items").and_then(Value::as_array))
            .or_else(|| value.get("collections").and_then(Value::as_array))
            .ok_or_else(|| "Medal returned an unsupported album response.".to_owned())?;
        entries
            .iter()
            .map(|value| parse_album(value, &self.user_id))
            .collect()
    }

    pub fn album_members(&self, id: &str) -> Result<std::collections::HashSet<String>, String> {
        validate_id(id)?;
        let mut next = format!("collections/{id}/contentIds?limit=10000");
        let mut members = std::collections::HashSet::new();
        let mut visited = std::collections::HashSet::new();
        loop {
            let url = api_url(&next)?;
            if url.path() != format!("/collections/{id}/contentIds")
                || visited.len() >= 100
                || !visited.insert(url)
            {
                return Err("Medal returned an invalid album page. Refresh and retry.".into());
            }
            let value = self.get(&next)?;
            parse_album_members(&value, &mut members)?;
            let Some(cursor) = next_page(&value)? else {
                return Ok(members);
            };
            next = cursor;
        }
    }

    pub fn save_album(&self, mut change: AlbumChange) -> Result<Option<RemoteAlbum>, String> {
        change.endpoint()?;
        if let AlbumChange::Add(album, ids) = &mut change {
            let mut members = self.album_members(&album.id)?;
            ids.retain(|id| members.insert(id.clone()));
        }
        if let AlbumChange::Add(_, ids) | AlbumChange::Create(_, ids) = &change {
            for id in ids {
                let clip = self.content(id)?;
                if clip.id != *id || clip.author_id != self.user_id {
                    return Err("Only your own Medal clips can be added to this album.".into());
                }
            }
        }
        let albums = self.albums()?;
        change.check_current(&albums)?;
        if let AlbumChange::Add(album, ids) = &change
            && ids.is_empty()
        {
            return Ok(Some(album.clone()));
        }
        let (method, endpoint, body) = change.request()?;
        let mut request = self.client.request(method, api_url(&endpoint)?);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = response_json(request.send().map_err(network_error)?)?;
        match change {
            AlbumChange::Delete(_) => Ok(None),
            AlbumChange::Create(name, ids) => {
                let mut album = parse_album(&response, &self.user_id)
                    .map_err(|_| "Medal accepted the album but returned no usable ID. Refresh before retrying.".to_owned())?;
                if album.name.is_empty() {
                    album.name = name;
                }
                album.count = album.count.max(ids.len() as u64);
                Ok(Some(album))
            }
            AlbumChange::Rename(mut album, name) => {
                album.name = name;
                Ok(Some(album))
            }
            AlbumChange::Add(mut album, ids) => {
                album.count = album.count.saturating_add(ids.len() as u64);
                Ok(Some(album))
            }
            AlbumChange::Remove(mut album, _) => {
                album.count = album.count.saturating_sub(1);
                Ok(Some(album))
            }
        }
    }

    pub fn album_clips(&self, id: &str, cursor: Option<&str>) -> Result<ClipPage, String> {
        validate_id(id)?;
        let endpoint = format!("collections/{id}/content?limit=24&include={CONTENT_INCLUDE}");
        parse_page(self.get(cursor.unwrap_or(&endpoint))?)
    }

    pub fn set_like(&self, content_id: &str, liked: bool) -> Result<(), String> {
        validate_id(content_id)?;
        self.write(
            &format!("content/{content_id}/likes"),
            &json!({
                "action": if liked { "like" } else { "unlike" }, "userId": self.user_id
            }),
        )?;
        Ok(())
    }

    pub fn add_to_story(&self, content_ids: &[String]) -> Result<(), String> {
        if content_ids.is_empty() || content_ids.len() > 100 {
            return Err("Choose between 1 and 100 clips for your Medal story.".into());
        }
        for id in content_ids {
            validate_id(id)?;
        }
        self.write("users/@me/story/items", &json!({"contentIds": content_ids}))?;
        Ok(())
    }

    pub fn fetch_thumbnail(&self, value: &str) -> Result<Vec<u8>, String> {
        download_thumbnail(&self.media_client, media_url(value)?)
    }

    pub(crate) fn preload_video(&self, url: Url, interest: std::sync::Weak<()>) {
        const LIMIT: u64 = 96 * 1024;
        if interest.strong_count() == 0
            || crate::library::cached_remote_probe(&url).is_some()
            || url.host_str() == Some("api-v2.medal.tv")
            || crate::library::validated_remote_media_url(url.as_str()).is_err()
        {
            return;
        }
        let Ok(response) = self
            .media_client
            .get(url.clone())
            .header(reqwest::header::RANGE, format!("bytes=0-{}", LIMIT - 1))
            .timeout(Duration::from_secs(2))
            .send()
        else {
            return;
        };
        if response.status() != reqwest::StatusCode::PARTIAL_CONTENT
            || !response
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .is_some_and(|range| range.as_bytes().starts_with(b"bytes 0-"))
            || response.content_length().is_some_and(|len| len > LIMIT)
        {
            return;
        }
        let mut bytes = Vec::with_capacity(LIMIT as usize);
        let mut response = response.take(LIMIT);
        let mut block = [0; 8192];
        while interest.strong_count() > 0 {
            match response.read(&mut block) {
                Ok(0) => {
                    crate::library::preload_video_header(&url, bytes);
                    break;
                }
                Ok(size) => bytes.extend_from_slice(&block[..size]),
                Err(_) => break,
            }
        }
    }

    pub fn upload_clip(
        &self,
        path: &Path,
        title: &str,
        category_id: &str,
        privacy: Privacy,
        existing_content_id: Option<&str>,
        progress: impl Fn(UploadProgress) + Send + Sync + 'static,
    ) -> Result<RemoteClip, String> {
        validate_id(category_id)?;
        let title = title.trim();
        if title.is_empty() || title.chars().count() > 500 || title.chars().any(char::is_control) {
            return Err("Use a clip title between 1 and 500 characters.".into());
        }
        let mut file =
            File::open(path).map_err(|_| "Could not open this clip for upload.".to_owned())?;
        let metadata = file
            .metadata()
            .map_err(|_| "Could not read the clip size.".to_owned())?;
        if !metadata.is_file()
            || metadata.len() == 0
            || !crate::library::available_locally(&metadata)
        {
            return Err("Download this clip to your PC before uploading it.".into());
        }
        let size = metadata.len();
        if size > 5 * 1024 * 1024 * 1024 {
            return Err("Medal clips must be smaller than 5 GB.".into());
        }
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase);
        let mime = match extension.as_deref() {
            Some("mp4") => "video/mp4",
            Some("mkv") => "video/x-matroska",
            _ => return Err("Choose an MP4 or MKV clip for Medal.".into()),
        };
        let progress = Arc::new(progress);
        progress(UploadProgress {
            sent: 0,
            total: size,
            stage: "Preparing clip".into(),
            content_id: existing_content_id.map(str::to_owned),
        });
        let duration = crate::library::probe_clip(path)?.duration_seconds;
        if !duration.is_finite() || duration <= 0.0 {
            return Err("The clip does not have a valid duration.".into());
        }
        let content = if let Some(id) = existing_content_id {
            validate_id(id)?;
            let raw = self.get(&format!("content/{id}?include={CONTENT_INCLUDE}"))?;
            let content = parse_clip(&raw)?;
            if content.author_id != self.user_id {
                return Err("This pending upload belongs to another Medal account.".into());
            }
            if content_ready(&raw) {
                return self
                    .publish_uploaded(id, title, privacy, size, progress.as_ref())
                    .map_err(|error| format!("{error} Medal clip ID: {id}."));
            }
            content
        } else {
            parse_clip(&self.write(
                "users/@me/content",
                &json!({
                    "categoryId": category_id, "contentTitle": title, "contentType": 21,
                    "videoLengthSeconds": duration, "privacy": 3,
                    "localContentUrl": path.to_string_lossy(), "tags": [], "clientId": self.client_id
                }),
            )?)?
        };
        let id = content.id.clone();
        progress(UploadProgress {
            sent: 0,
            total: size,
            stage: "Creating upload session".into(),
            content_id: Some(id.clone()),
        });
        if content.privacy != 3 {
            return Err(format!(
                "Medal did not confirm a private upload draft. No video was uploaded. Medal clip ID: {id}."
            ));
        }
        let result = (|| {
            self.write(
                &format!("content/{id}"),
                &json!({"publishType": "manual", "contentTitle": title, "batchUpload": false}),
            )?;
            let resource = self.write(
                &format!("uploads/content?contentId={id}"),
                &json!({
                    "resumable": true, "contentLength": size, "contentType": mime
                }),
            )?;
            let signed_url = resource
                .get("signedUrl")
                .and_then(Value::as_str)
                .ok_or_else(|| "Medal did not provide an upload destination.".to_owned())?;
            let signed_url = upload_url(signed_url)?;
            let task_id = identifier(resource.get("taskId"))
                .ok_or_else(|| "Medal did not provide an upload task.".to_owned())?;
            validate_id(&task_id)?;
            let start = self
                .media_client
                .post(signed_url)
                .header("Content-Type", mime)
                .header("Content-Length", 0)
                .header("x-goog-resumable", "start")
                .send()
                .map_err(network_error)?;
            check_status(&start)?;
            let session_url = start
                .headers()
                .get("Location")
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| "Medal storage did not provide an upload session.".to_owned())?;
            let session_url = upload_url(session_url)?;
            file.seek(SeekFrom::Start(0))
                .map_err(|_| "Could not rewind the clip.".to_owned())?;
            let checksum = Arc::new(Mutex::new(!0u32));
            let reader = UploadReader {
                file,
                sent: 0,
                total: size,
                content_id: id.clone(),
                progress: progress.clone(),
                checksum: checksum.clone(),
                last_report: Instant::now(),
            };
            let response = self
                .media_client
                .put(session_url)
                .header("Content-Type", mime)
                .header("Content-Length", size)
                .header("Content-Range", format!("bytes 0-{}/{size}", size - 1))
                .body(Body::sized(reader, size))
                .send()
                .map_err(network_error)?;
            check_status(&response)?;
            let checksum_value = !*checksum
                .lock()
                .map_err(|_| "Could not verify the upload checksum.".to_owned())?;
            let encoded_checksum = base64_checksum(checksum_value);
            let remote_checksum = response
                .headers()
                .get("x-goog-hash")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| {
                    value
                        .split(',')
                        .find_map(|part| part.trim().strip_prefix("crc32c="))
                });
            if remote_checksum != Some(encoded_checksum.as_str()) {
                return Err("The uploaded clip checksum did not match. Retry this upload.".into());
            }
            self.write(
                &format!("tasks/{task_id}/checksum"),
                &json!({"crc32c": encoded_checksum}),
            )?;
            progress(UploadProgress {
                sent: size,
                total: size,
                stage: "Processing on Medal".into(),
                content_id: Some(id.clone()),
            });
            for attempt in 0..60 {
                let task = self.get(&format!(
                    "tasks/{task_id}?includeResource=true&include={CONTENT_INCLUDE}"
                ))?;
                match task.get("state").and_then(Value::as_str) {
                    Some("error") => {
                        return Err("Medal could not process this upload. Retry the clip.".into());
                    }
                    Some("done") => {
                        let content =
                            self.get(&format!("content/{id}?include={CONTENT_INCLUDE}"))?;
                        if content_ready(&content) {
                            return self.publish_uploaded(
                                &id,
                                title,
                                privacy,
                                size,
                                progress.as_ref(),
                            );
                        }
                    }
                    _ => {}
                }
                if attempt < 59 {
                    std::thread::sleep(Duration::from_secs(2));
                }
            }
            Err("The clip was uploaded and is still processing on Medal. Retry this upload in a moment to finish publishing.".into())
        })();
        result.map_err(|error: String| format!("{error} Medal clip ID: {id}."))
    }

    fn publish_uploaded(
        &self,
        id: &str,
        title: &str,
        privacy: Privacy,
        size: u64,
        progress: &dyn Fn(UploadProgress),
    ) -> Result<RemoteClip, String> {
        let current = self.get(&format!("content/{id}?include={CONTENT_INCLUDE}"))?;
        let clip = parse_clip(&current)?;
        if clip.author_id != self.user_id || !content_ready(&current) {
            return Err("Medal has not confirmed that this clip is ready to publish.".into());
        }
        self.write(
            &format!("content/{id}"),
            &json!({"privacy": privacy.value(), "contentTitle": title}),
        )?;
        for attempt in 0..15 {
            let raw = self.get(&format!("content/{id}?include={CONTENT_INCLUDE}"))?;
            let uploaded = parse_clip(&raw)?;
            if content_ready(&raw)
                && uploaded.privacy == privacy.value()
                && uploaded.share_url.is_some()
            {
                progress(UploadProgress {
                    sent: size,
                    total: size,
                    stage: "Published on Medal".into(),
                    content_id: Some(id.to_owned()),
                });
                return Ok(uploaded);
            }
            if attempt < 14 {
                std::thread::sleep(Duration::from_secs(2));
            }
        }
        Err("Medal accepted the upload but has not confirmed the requested visibility and share link yet. Refresh your account in a moment.".into())
    }
}

struct UploadReader<F: Fn(UploadProgress)> {
    file: File,
    sent: u64,
    total: u64,
    content_id: String,
    progress: Arc<F>,
    checksum: Arc<Mutex<u32>>,
    last_report: Instant,
}

impl<F: Fn(UploadProgress)> Read for UploadReader<F> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.file.read(buffer)?;
        if read > 0 {
            let mut checksum = self
                .checksum
                .lock()
                .map_err(|_| std::io::Error::other("Upload checksum unavailable"))?;
            *checksum = crc32c_update(*checksum, &buffer[..read]);
            drop(checksum);
            self.sent += read as u64;
            if self.sent == self.total || self.last_report.elapsed() >= Duration::from_millis(100) {
                self.last_report = Instant::now();
                (self.progress)(UploadProgress {
                    sent: self.sent,
                    total: self.total,
                    stage: "Uploading clip".into(),
                    content_id: Some(self.content_id.clone()),
                });
            }
        }
        Ok(read)
    }
}

fn download_thumbnail(client: &Client, url: Url) -> Result<Vec<u8>, String> {
    let response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "image/jpeg, image/png")
        .timeout(Duration::from_secs(8))
        .send()
        .map_err(network_error)?;
    check_status(&response)?;
    let length = response.content_length().unwrap_or_default();
    if length > MAX_THUMBNAIL_BYTES {
        return Err("The Medal thumbnail is too large.".into());
    }
    let mut bytes = Vec::with_capacity(length as usize);
    response
        .take(MAX_THUMBNAIL_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read the Medal thumbnail.".to_owned())?;
    if bytes.len() as u64 > MAX_THUMBNAIL_BYTES {
        return Err("The Medal thumbnail is too large.".into());
    }
    Ok(bytes)
}

fn client_builder(timeout: Duration) -> reqwest::blocking::ClientBuilder {
    Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(10))
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("Kidal/0.2.0")
}

fn client_identifier() -> Result<String, String> {
    static IDENTIFIER: std::sync::OnceLock<Result<String, String>> = std::sync::OnceLock::new();
    IDENTIFIER.get_or_init(random_identifier).clone()
}

fn random_identifier() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|_| "Could not initialize the Medal client ID.".to_owned())?;
    bytes[6] = (bytes[6] & 15) | 64;
    bytes[8] = (bytes[8] & 63) | 128;
    let hex = bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

fn validate_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        Err("Medal returned an invalid resource ID.".into())
    } else {
        Ok(())
    }
}

fn api_url(endpoint: &str) -> Result<Url, String> {
    let base = Url::parse(API_BASE).unwrap();
    let url = base
        .join(endpoint)
        .map_err(|_| "Medal returned an invalid page address.".to_owned())?;
    if url.scheme() != "https"
        || url.host_str() != base.host_str()
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err("Medal returned an untrusted page address.".into());
    }
    Ok(url)
}

fn upload_url(value: &str) -> Result<Url, String> {
    let url =
        Url::parse(value).map_err(|_| "Medal returned an invalid upload address.".to_owned())?;
    let host = url.host_str().unwrap_or_default();
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || !(host == "storage.googleapis.com" || host.ends_with(".storage.googleapis.com"))
    {
        return Err("Medal returned an unsupported storage destination.".into());
    }
    Ok(url)
}

fn media_url(value: &str) -> Result<Url, String> {
    let url =
        Url::parse(value).map_err(|_| "Medal returned an invalid media address.".to_owned())?;
    let host = url.host_str().unwrap_or_default();
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || !(host == "medal.tv" || host.ends_with(".medal.tv"))
    {
        return Err("Medal returned an unsupported media destination.".into());
    }
    Ok(url)
}

fn share_url(value: &str, content_id: &str) -> Option<String> {
    let url = Url::parse(value).ok()?;
    let segments = url.path_segments()?.collect::<Vec<_>>();
    let clip_path = matches!(segments.as_slice(), ["games", game, "clips", id] if !game.is_empty() && *id == content_id);
    (url.scheme() == "https"
        && matches!(url.host_str(), Some("medal.tv" | "www.medal.tv"))
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && clip_path)
        .then(|| url.into())
}

fn network_error(error: reqwest::Error) -> String {
    if error.is_timeout() {
        "Medal took too long to respond. Try again.".into()
    } else {
        "Could not reach Medal. Check your internet connection.".into()
    }
}

fn check_status(response: &Response) -> Result<(), String> {
    if response.status().is_success() {
        return Ok(());
    }
    Err(match response.status().as_u16() {
        400 | 422 => "Medal rejected these values. Check the clip or account details.",
        401 => "Your Medal session has expired. Sign in again.",
        403 => "Medal declined this action for your account.",
        404 => "This Medal resource is unavailable, or Medal changed its API.",
        409 => {
            "Medal could not complete this action because the resource changed. Refresh and retry."
        }
        413 => "This clip exceeds your Medal account's upload limit.",
        429 => "Medal is limiting requests. Wait a moment before trying again.",
        500..=599 => "Medal is temporarily unavailable. Try again later.",
        _ => "Medal returned an unexpected response. Try again.",
    }
    .into())
}

fn response_json(response: Response) -> Result<Value, String> {
    check_status(&response)?;
    let mut bytes = Vec::new();
    response
        .take(MAX_JSON_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read the response from Medal.".to_owned())?;
    if bytes.len() as u64 > MAX_JSON_BYTES {
        return Err("Medal returned too much data.".into());
    }
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|_| "Medal returned invalid data.".to_owned())?;
    if value
        .get("errorCode")
        .is_some_and(|code| !code.is_null() && code.as_i64() != Some(0))
    {
        return Err("Medal could not complete this request. Refresh and try again.".into());
    }
    Ok(value)
}

fn user_badges(value: &Value, id: &str) -> Arc<[UserBadge]> {
    let mut badges = Vec::new();
    if id == CREATOR_MEDAL_ID {
        badges.push(UserBadge::KidalCreator);
    }
    let mut seen = std::collections::HashSet::new();
    for role in value["roles"].as_array().into_iter().flatten() {
        let Some(name) = role["name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let key = identifier(role.get("roleId").or_else(|| role.get("id")))
            .unwrap_or_else(|| name.to_lowercase());
        if !seen.insert(key) {
            continue;
        }
        badges.push(UserBadge::Medal {
            name: name.to_owned(),
            description: string(role, "description").trim().to_owned(),
            icon: media_field(role, "icon"),
        });
    }
    badges.into()
}

fn parse_profile(value: &Value) -> Result<Profile, String> {
    let id = identifier(value.get("userId"))
        .ok_or_else(|| "Medal did not return a profile ID.".to_owned())?;
    validate_id(&id)?;
    let username = string(value, "userName");
    if username.is_empty() {
        return Err("Medal did not return a username.".into());
    }
    let stats = value
        .get("stats")
        .or_else(|| value.get("userStats"))
        .unwrap_or(value);
    let social_count = |name: &str| {
        [value, &value["stats"], &value["userStats"]]
            .into_iter()
            .find_map(|source| {
                let count = source.get(name)?;
                count.as_u64().or_else(|| count.as_str()?.parse().ok())
            })
    };
    let banner_url = ["coverPhoto", "animatedCoverPhoto"]
        .into_iter()
        .find_map(|field| {
            let address = value.get(field)?.as_str()?;
            let url = media_url(address).ok()?;
            (!url.path().ends_with("/default-cover-photo.jpg")).then(|| address.to_owned())
        });
    Ok(Profile {
        badges: user_badges(value, &id),
        id,
        username,
        description: string(value, "slogan"),
        avatar_url: media_field(value, "thumbnail"),
        banner_url,
        is_following: json_flag(value.get("isFollowing")),
        follows_you: json_flag(value.get("isFollowedBy")).unwrap_or(false),
        has_story: json_flag(value.get("hasStory")).unwrap_or(false),
        followers: social_count("followers"),
        following: social_count("following"),
        clips: stats
            .get("content")
            .or_else(|| stats.get("clips"))
            .and_then(Value::as_u64),
    })
}

fn parse_clip(value: &Value) -> Result<RemoteClip, String> {
    let value = value
        .get("content")
        .filter(|value| value.is_object())
        .unwrap_or(value);
    let id = identifier(value.get("contentId"))
        .ok_or_else(|| "Medal returned a clip without an ID.".to_owned())?;
    validate_id(&id)?;
    let poster = value
        .get("poster")
        .or_else(|| value.get("user"))
        .unwrap_or(&Value::Null);
    let title = string(value, "contentTitle");
    let unavailable = json_flag(value.get("policyRemoved")) == Some(true)
        || json_flag(value.get("hasAccess")) == Some(false)
        || json_flag(value.pointer("/state/isSuccess")) == Some(false)
        || json_flag(value.get("processed")) == Some(false);
    let share = (!unavailable && json_flag(value.pointer("/state/isShareable")) != Some(false))
        .then(|| {
            value
                .get("contentShareUrl")
                .and_then(Value::as_str)
                .and_then(|url| share_url(url, &id))
        })
        .flatten();
    let video_url = (!unavailable)
        .then(|| {
            [
                "contentUrl720p",
                "contentUrl",
                "contentUrl480p",
                "contentUrl360p",
                "contentUrl1080p",
                "contentUrlHls",
            ]
            .into_iter()
            .find_map(|name| {
                value
                    .get(name)
                    .and_then(Value::as_str)
                    .filter(|url| crate::library::validated_remote_media_url(url).is_ok())
                    .map(str::to_owned)
            })
        })
        .flatten();
    let author_id = identifier(poster.get("userId"))
        .or_else(|| identifier(value.get("userId")))
        .unwrap_or_default();
    Ok(RemoteClip {
        id,
        game: string(&value["category"], "categoryName"),
        created: ["created", "contentUploadedAt", "publishedAt"]
            .into_iter()
            .filter_map(|field| {
                value[field]
                    .as_i64()
                    .or_else(|| value[field].as_str()?.parse().ok())
            })
            .find(|t| *t > 0)
            .map(|t| if t >= 100_000_000_000 { t / 1000 } else { t })
            .unwrap_or_default(),
        size_bytes: number(value, "contentSize"),
        title: if title.trim().is_empty() {
            "Untitled clip".into()
        } else {
            title
        },
        description: string(value, "contentDescription"),
        username: string(poster, "userName"),
        author_badges: user_badges(poster, &author_id),
        author_id,
        share_url: share,
        video_url,
        thumbnail_url: [
            "thumbnail360p",
            "thumbnail480p",
            "thumbnailUrl",
            "thumbnail720p",
        ]
        .into_iter()
        .find_map(|name| {
            value
                .get(name)
                .and_then(Value::as_str)
                .filter(|url| media_url(url).is_ok())
                .map(str::to_owned)
        }),
        likes: number(value, "likes"),
        liked: json_flag(value.get("userLiked")).unwrap_or(false),
        privacy: value
            .get("privacy")
            .and_then(Value::as_u64)
            .unwrap_or(2)
            .min(255) as u8,
        rank: None,
    })
}

fn parse_game(value: &Value) -> Result<RemoteGame, String> {
    let id = identifier(value.get("categoryId"))
        .ok_or_else(|| "Medal returned a game without an ID.".to_owned())?;
    validate_id(&id)?;
    Ok(RemoteGame {
        id,
        name: string(value, "categoryName"),
        icon_url: ["icon", "categoryThumbnail", "coverPhoto"]
            .into_iter()
            .find_map(|field| media_field(value, field)),
    })
}

fn parse_friend_stories(value: Value) -> Result<ClipPage, String> {
    let items = value
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| "Medal returned an unsupported friends response.".to_owned())?;
    let mut clips = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for story in items
        .iter()
        .filter(|story| story.get("type").and_then(Value::as_str) == Some("FOLLOWED_USER"))
    {
        for item in story
            .get("initialContents")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let clip = parse_clip(item)?;
            if seen.insert(clip.id.clone()) {
                clips.push(clip);
            }
        }
    }
    let next = next_page(&value)?;
    Ok(ClipPage { clips, next })
}

fn parse_top10(value: Value) -> Result<ClipPage, String> {
    let items = value
        .get("initialContents")
        .and_then(Value::as_array)
        .ok_or_else(|| "Medal returned an unsupported Top 10 response.".to_owned())?;
    let mut clips = items
        .iter()
        .map(|item| {
            let mut clip = parse_clip(item)?;
            clip.rank = item
                .get("rank")
                .and_then(Value::as_u64)
                .and_then(|rank| u32::try_from(rank).ok());
            Ok(clip)
        })
        .collect::<Result<Vec<_>, String>>()?;
    clips.sort_by_key(|clip| clip.rank.unwrap_or(u32::MAX));
    clips.truncate(10);
    Ok(ClipPage { clips, next: None })
}

fn parse_featured_games(value: Value) -> Result<Vec<FeaturedGame>, String> {
    let items = value
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| "Medal returned an unsupported featured-games response.".to_owned())?;
    items
        .iter()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("FEATURED_DEV"))
        .map(|item| {
            let id = identifier(item.get("id"))
                .ok_or_else(|| "Medal returned a featured game without an ID.".to_owned())?;
            let clip = item
                .get("mediaContent")
                .filter(|value| value.get("contentId").is_some())
                .map(parse_clip)
                .transpose()?;
            let cta_url = item
                .get("ctaUrl")
                .and_then(Value::as_str)
                .and_then(public_target);
            let category_slug = cta_url.as_deref().and_then(|value| {
                let url = Url::parse(value).ok()?;
                if !matches!(url.host_str(), Some("medal.tv" | "www.medal.tv")) {
                    return None;
                }
                let segments = url
                    .path_segments()?
                    .filter(|segment| !segment.is_empty())
                    .collect::<Vec<_>>();
                match segments.as_slice() {
                    ["games", slug] if validate_id(slug).is_ok() => Some((*slug).to_owned()),
                    _ => None,
                }
            });
            let thumbnail_url = if item.get("mediaType").and_then(Value::as_str) == Some("IMAGE") {
                media_field(item, "mediaUrl")
            } else {
                clip.as_ref().and_then(|clip| clip.thumbnail_url.clone())
            }
            .or_else(|| media_field(item, "iconUrl"));
            Ok(FeaturedGame {
                id,
                title: string(item, "title"),
                description: plain_text(&string(item, "description")),
                header: string(item, "header"),
                thumbnail_url,
                cta_label: string(item, "ctaLabel"),
                cta_url,
                category_slug,
                clip,
            })
        })
        .collect()
}

fn public_target(value: &str) -> Option<String> {
    let url = Url::parse("https://medal.tv/").ok()?.join(value).ok()?;
    (url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none())
    .then(|| url.into())
}

fn plain_text(value: &str) -> String {
    let value = value
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("</p>", "\n");
    let mut tag = false;
    value
        .chars()
        .filter(|character| match character {
            '<' => {
                tag = true;
                false
            }
            '>' if tag => {
                tag = false;
                false
            }
            _ => !tag,
        })
        .collect::<String>()
        .replace("&amp;", "&")
        .replace("&nbsp;", " ")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .trim()
        .to_owned()
}

fn media_field(value: &Value, name: &str) -> Option<String> {
    value
        .get(name)
        .and_then(Value::as_str)
        .filter(|url| media_url(url).is_ok())
        .map(str::to_owned)
}

fn require_owned_clip(clip: &RemoteClip, user_id: &str) -> Result<(), String> {
    if clip.author_id != user_id || user_id.is_empty() {
        return Err("You can only delete clips owned by your Medal account.".into());
    }
    Ok(())
}

fn next_page(value: &Value) -> Result<Option<String>, String> {
    let next = value
        .pointer("/meta/next")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    if let Some(next) = &next {
        api_url(next)?;
    }
    Ok(next)
}

fn parse_page(value: Value) -> Result<ClipPage, String> {
    let items = value
        .as_array()
        .or_else(|| value.get("items").and_then(Value::as_array))
        .ok_or_else(|| "Medal returned an unsupported clip response.".to_owned())?;
    let clips = items
        .iter()
        .map(parse_clip)
        .collect::<Result<Vec<_>, _>>()?;
    let next = value
        .pointer("/meta/next")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    if let Some(next) = &next {
        api_url(next)?;
    }
    Ok(ClipPage { clips, next })
}

fn identifier(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(value) if !value.is_empty() => Some(value.clone()),
        Value::Number(value) => Some(value.to_string()),
        _ => None,
    }
}

fn string(value: &Value, name: &str) -> String {
    value
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn number(value: &Value, name: &str) -> u64 {
    value.get(name).and_then(Value::as_u64).unwrap_or_default()
}

fn json_flag(value: Option<&Value>) -> Option<bool> {
    value.and_then(|value| {
        value
            .as_bool()
            .or_else(|| value.as_u64().map(|value| value != 0))
    })
}

fn content_ready(value: &Value) -> bool {
    let value = value
        .get("content")
        .filter(|value| value.is_object())
        .unwrap_or(value);
    json_flag(value.get("processed")) == Some(true)
        && value
            .get("contentUploadedAt")
            .and_then(Value::as_u64)
            .is_some_and(|value| value > 0)
        && json_flag(value.get("policyRemoved")) != Some(true)
        && json_flag(value.get("hasAccess")) != Some(false)
        && json_flag(value.pointer("/state/isSuccess")) != Some(false)
}

fn crc32c_update(mut crc: u32, bytes: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        std::array::from_fn(|value| {
            let mut crc = value as u32;
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0x82f63b78 & 0u32.wrapping_sub(crc & 1));
            }
            crc
        })
    });
    for &byte in bytes {
        crc = table[((crc ^ u32::from(byte)) & 255) as usize] ^ (crc >> 8);
    }
    crc
}

fn base64_checksum(crc: u32) -> String {
    let bytes = crc.to_be_bytes();
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let input = [bytes[0], bytes[1], bytes[2], bytes[3], 0, 0];
    let mut output = String::new();
    for chunk in input.as_chunks::<3>().0 {
        output.push(alphabet[(chunk[0] >> 2) as usize] as char);
        output.push(alphabet[(((chunk[0] & 3) << 4) | (chunk[1] >> 4)) as usize] as char);
        output.push(alphabet[(((chunk[1] & 15) << 2) | (chunk[2] >> 6)) as usize] as char);
        output.push(alphabet[(chunk[2] & 63) as usize] as char);
    }
    output.truncate(6);
    output.push_str("==");
    output
}
