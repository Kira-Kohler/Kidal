use super::*;
use std::collections::{BTreeSet, HashSet};
use std::sync::Weak;

const BATCH_SIZE: usize = 50;
const PAGE_SIZE: usize = 100;
const MAX_PAGES: usize = 10_000;

impl ApiClient {
    pub fn favorite_clips(
        &self,
        index: Option<BTreeSet<String>>,
        active: Weak<()>,
    ) -> Result<ClipPage, String> {
        collect_favorites(&self.user_id, index, active, |endpoint| self.get(endpoint))
    }
}

fn collect_favorites(
    owner: &str,
    index: Option<BTreeSet<String>>,
    active: Weak<()>,
    mut get: impl FnMut(&str) -> Result<Value, String>,
) -> Result<ClipPage, String> {
    validate_id(owner)?;
    let check_session = || {
        active
            .upgrade()
            .map(|_| ())
            .ok_or_else(|| "The Medal session changed while loading favorites.".to_owned())
    };
    let mut result = ClipPage::default();
    let mut scanned = HashSet::new();
    let mut favorites = HashSet::new();
    let mut load = |endpoint: String, batch: Option<&[String]>| -> Result<usize, String> {
        check_session()?;
        let response = get(&endpoint)?;
        check_session()?;
        let rows = response
            .get("items")
            .and_then(Value::as_array)
            .or_else(|| response.as_array().filter(|_| batch.is_none()))
            .ok_or("Medal returned an unsupported favorites response.")?;
        let previous = scanned.len();
        for row in rows {
            let content = row.get("content").filter(|c| c.is_object()).unwrap_or(row);
            if !content.is_object() {
                return Err("Medal returned an invalid favorites entry.".into());
            }
            let Some(id) = identifier(content.get("contentId")) else {
                continue;
            };
            if validate_id(&id).is_err() {
                continue;
            }
            if let Some(ids) = batch {
                if ids.binary_search(&id).is_err() {
                    continue;
                }
            } else {
                scanned.insert(id);
            }
            if json_flag(content.get("userSaved")) != Some(true)
                || json_flag(content.get("isPlaceholder")) == Some(true)
            {
                continue;
            }
            let clip = parse_clip(content)?;
            if clip.author_id == owner
                && clip.video_url.is_some()
                && favorites.insert(clip.id.clone())
            {
                result.clips.push(clip);
            }
        }
        if batch.is_none() && rows.len() >= PAGE_SIZE && scanned.len() == previous {
            return Err("Medal repeated a favorites page. Refresh and retry.".into());
        }
        Ok(rows.len())
    };
    if let Some(index) = index {
        let ids = index.into_iter().collect::<Vec<_>>();
        for id in &ids {
            validate_id(id)?;
        }
        for batch in ids.chunks(BATCH_SIZE) {
            load(
                format!(
                    "content/bulk?contentIds={}&limit={BATCH_SIZE}&include={CONTENT_INCLUDE}",
                    batch.join(",")
                ),
                Some(batch),
            )?;
        }
    } else {
        let mut offset = 0;
        loop {
            if offset >= MAX_PAGES * PAGE_SIZE {
                return Err("Medal did not finish listing your clips. Refresh and retry.".into());
            }
            let count = load(
                format!(
                    "content?userId={owner}&limit={PAGE_SIZE}&offset={offset}&sortBy=publishedAt&sortDirection=DESC&include={CONTENT_INCLUDE}"
                ),
                None,
            )?;
            if count < PAGE_SIZE {
                break;
            }
            offset += PAGE_SIZE;
        }
    }
    check_session()?;
    Ok(result)
}
