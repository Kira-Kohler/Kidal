use crate::library;
use flate2::read::GzDecoder;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

const PAGE_SIZE: usize = 5_000;
const MAX_ENTRIES: usize = 500_000;
const CACHE_LIMIT: u64 = 48 * 1024 * 1024;
const PAGE_LIMIT: u64 = 16 * 1024 * 1024;
const FRESH_FOR: Duration = Duration::from_secs(14 * 24 * 3600);
const UNAVAILABLE: &str = "Couldn’t load the Medal game list. Check your connection and try again.";

#[derive(Clone, Debug)]
pub(crate) struct Game {
    pub name: String,
    pub category_id: String,
    folded: String,
    alias: String,
}

impl Game {
    pub(crate) fn new(name: String, category_id: String) -> Self {
        Self {
            folded: normalize(&name),
            name,
            category_id,
            alias: String::new(),
        }
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        match self.folded.as_str() {
            "counter strike 2" => &["cs2", "cs 2"],
            "league of legends" => &["lol"],
            "overwatch" => &["ow2", "overwatch 2"],
            "gta v" => &["gtav", "gta5", "gta 5", "grand theft auto 5"],
            "gta vi" => &["gtavi", "gta6", "gta 6", "grand theft auto 6"],
            "rainbow six siege" => &["r6", "r6s"],
            "world of warcraft" => &["wow"],
            _ => &[],
        }
    }

    pub(crate) fn exact(&self, query: &str) -> bool {
        !query.is_empty()
            && (self.folded == query || self.alias == query || self.shortcuts().contains(&query))
    }

    pub(crate) fn matches(&self, query: &str) -> bool {
        query.split_whitespace().all(|word| {
            self.folded.contains(word)
                || self.alias.contains(word)
                || self
                    .shortcuts()
                    .iter()
                    .any(|shortcut| shortcut.contains(word))
        })
    }
}

pub(crate) fn installed_games() -> Result<Vec<Game>, String> {
    let path = crate::medal_bridge::installed_recorder()?.join("events.json");
    let bytes = fs::read(path).map_err(|error| error.to_string())?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err("The Medal game list is too large.".into());
    }
    let entries: serde_json::Map<String, serde_json::Value> =
        serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    let mut games = entries
        .into_iter()
        .filter_map(|(id, game)| {
            let name = game["GameName"].as_str()?.trim();
            if id.is_empty()
                || name.is_empty()
                || id == name
                || name.eq_ignore_ascii_case("Steam Achievements")
            {
                return None;
            }
            Some(Game::new(name.to_owned(), id))
        })
        .collect::<Vec<_>>();
    games.sort_by(|a, b| a.folded.cmp(&b.folded));
    Ok(games)
}

pub(crate) fn normalize(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    let mut gap = false;
    for ch in value.chars().flat_map(char::to_lowercase) {
        let letter = match ch {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'č' => 'c',
            'ď' | 'đ' => 'd',
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
            'ğ' => 'g',
            'ì' | 'í' | 'î' | 'ï' | 'ı' | 'ī' | 'į' => 'i',
            'ł' => 'l',
            'ñ' | 'ń' | 'ň' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => 'o',
            'ř' | 'ŕ' => 'r',
            'ś' | 'ş' | 'š' => 's',
            'ť' | 'ț' => 't',
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => 'u',
            'ý' | 'ÿ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            '\u{300}'..='\u{36f}' | '\'' | '’' => continue,
            ch if ch.is_alphanumeric() => ch,
            _ => {
                gap = !result.is_empty();
                continue;
            }
        };
        if gap {
            result.push(' ');
            gap = false;
        }
        result.push(letter);
    }
    result
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Category {
    category_id: String,
    category_name: String,
    alternative_name: Option<String>,
    release_date: Option<String>,
    published_clip_count: Option<u64>,
    is_game: bool,
}

#[derive(Serialize, Deserialize)]
struct Cache<T> {
    count: usize,
    entries: Vec<(T, T, T)>,
}

fn valid(name: &str, id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        && !name.trim().is_empty()
        && name.len() <= 1024
        && !name.chars().any(char::is_control)
}

fn sort_games(games: &mut [Game]) {
    let group = |game: &Game| match game.folded.as_bytes().first() {
        Some(b'a'..=b'z') => 0,
        Some(b'0'..=b'9') => 1,
        Some(_) => 2,
        None => 3,
    };
    games.sort_unstable_by(|a, b| {
        group(a)
            .cmp(&group(b))
            .then_with(|| a.folded.cmp(&b.folded))
            .then_with(|| a.name.cmp(&b.name))
    });
}

fn load_cache(path: &Path) -> Option<Vec<Game>> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.file_type().is_file() || metadata.len() > CACHE_LIMIT {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    let cache: Cache<String> = serde_json::from_slice(&bytes).ok()?;
    if cache.count != cache.entries.len() || !(1..=MAX_ENTRIES).contains(&cache.count) {
        return None;
    }
    let mut ids = HashSet::with_capacity(cache.count);
    for (name, id, alias) in &cache.entries {
        if !valid(name, id)
            || !ids.insert(id.as_str())
            || alias.len() > 1024
            || alias.chars().any(char::is_control)
        {
            return None;
        }
    }
    drop(ids);
    let mut games: Vec<_> = cache
        .entries
        .into_iter()
        .map(|(name, category_id, alias)| {
            let mut game = Game::new(name, category_id);
            game.alias = alias;
            game
        })
        .collect();
    sort_games(&mut games);
    Some(games)
}

fn save_cache(path: &Path, games: &[Game]) -> Result<(), String> {
    let entries: Vec<_> = games
        .iter()
        .map(|g| (&g.name, &g.category_id, &g.alias))
        .collect();
    let bytes = serde_json::to_vec(&Cache {
        count: entries.len(),
        entries,
    })
    .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > CACHE_LIMIT {
        return Err("The Medal game list is too large to cache.".into());
    }
    library::atomic_write(path, &bytes)
}

fn page(client: &Client, offset: usize) -> Result<Vec<Category>, String> {
    let response = client
        .get("https://api-v2.medal.tv/categories")
        .query(&[
            ("sortBy", "categoryName"),
            ("sortDirection", "ASC"),
            ("gamesOnly", "true"),
            ("limit", &PAGE_SIZE.to_string()),
            ("offset", &offset.to_string()),
        ])
        .header("Accept", "application/json")
        .header("Accept-Encoding", "gzip")
        .send()
        .and_then(|res| res.error_for_status())
        .map_err(|_| UNAVAILABLE.to_owned())?;
    if response
        .content_length()
        .is_some_and(|length| length > PAGE_LIMIT)
    {
        return Err(UNAVAILABLE.into());
    }
    let gzip = response
        .headers()
        .get("Content-Encoding")
        .is_some_and(|v| v == "gzip");
    let stream = response.take(PAGE_LIMIT + 1);
    let reader: Box<dyn Read> = if gzip {
        Box::new(GzDecoder::new(stream))
    } else {
        Box::new(stream)
    };
    let mut bytes = Vec::new();
    reader
        .take(PAGE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| UNAVAILABLE.to_owned())?;
    if bytes.len() as u64 > PAGE_LIMIT {
        return Err(UNAVAILABLE.into());
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| "Medal returned an unreadable game list. Try again later.".into())
}

fn catalog(categories: impl IntoIterator<Item = Category>) -> Vec<Game> {
    let mut games = HashMap::new();
    for mut item in categories {
        item.category_name = item.category_name.trim().to_owned();
        if !item.is_game || !valid(&item.category_name, &item.category_id) {
            continue;
        }
        let key = item.category_name.to_lowercase();
        if matches!(
            key.as_str(),
            "medal category video"
                | "desktop"
                | "desktop capture"
                | "unknown game"
                | "other game"
                | "screen capture"
        ) {
            continue;
        }
        let year = item
            .release_date
            .as_deref()
            .and_then(|d| d.get(..4))
            .and_then(|year| year.parse::<u16>().ok());
        let editions = games.entry(key).or_insert_with(HashMap::new);
        let replace = editions.get(&year).is_none_or(|previous: &Category| {
            (item.published_clip_count.unwrap_or(0), &item.category_id)
                > (
                    previous.published_clip_count.unwrap_or(0),
                    &previous.category_id,
                )
        });
        if replace {
            editions.insert(year, item);
        }
    }
    let mut result = Vec::with_capacity(games.len());
    for editions in games.into_values() {
        let multiple = editions.len() > 1;
        for (year, entry) in editions {
            let mut game = Game::new(entry.category_name, entry.category_id);
            if let Some(alias) = entry.alternative_name.filter(|s| s.len() <= 1024) {
                let alias = normalize(&alias);
                if alias != game.folded {
                    game.alias = alias;
                }
            }
            if multiple && let Some(year) = year {
                if game.alias.is_empty() {
                    game.alias.clone_from(&game.folded);
                }
                game.name.push_str(&format!(" ({year})"));
                game.folded.push_str(&format!(" {year}"));
            }
            result.push(game);
        }
    }
    sort_games(&mut result);
    result
}

fn download(mut progress: impl FnMut(usize)) -> Result<Vec<Game>, String> {
    let client = Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(25))
        .user_agent(crate::USER_AGENT)
        .build()
        .map_err(|_| UNAVAILABLE.to_owned())?;
    let mut offset = 0;
    let mut received = HashMap::new();
    while offset < MAX_ENTRIES {
        let rows = page(&client, offset)?;
        if rows.is_empty() {
            if received.is_empty() {
                return Err(UNAVAILABLE.into());
            }
            let games = catalog(received.into_values());
            return if games.is_empty() {
                Err(UNAVAILABLE.into())
            } else {
                Ok(games)
            };
        }
        let previous = received.len();
        offset += rows.len();
        for row in rows {
            received.entry(row.category_id.clone()).or_insert(row);
        }
        if received.len() == previous || offset > MAX_ENTRIES {
            return Err(UNAVAILABLE.into());
        }
        progress(received.len());
    }
    Err(UNAVAILABLE.into())
}

pub(crate) fn load_with_progress(progress: impl FnMut(usize)) -> Result<Vec<Game>, String> {
    let path = library::app_data_dir().join("medal-games-v1.json");
    if let Some(cached) = load_cache(&path) {
        let fresh = fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| m.elapsed().ok())
            .is_some_and(|age| age < FRESH_FOR);
        if !fresh {
            let count = cached.len();
            std::thread::spawn(move || {
                if let Ok(updated) = download(|_| {})
                    && updated.len() >= count * 9 / 10
                {
                    let _ = save_cache(&path, &updated);
                }
            });
        }
        return Ok(cached);
    }
    let games = download(progress)?;
    let _ = save_cache(&path, &games);
    Ok(games)
}
