use super::*;
use std::collections::HashSet;

const STORY_LIMIT: usize = 50;

#[derive(Clone, Debug, Default)]
pub struct StoryPage {
    pub items: Vec<Story>,
    pub next: Option<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct Story {
    pub user: Profile,
    pub viewed: bool,
    pub recommended: bool,
    pub count: usize,
    pub first: Option<RemoteClip>,
}

impl ApiClient {
    pub fn stories(&self, offset: usize) -> Result<StoryPage, String> {
        let response = self.get(&format!(
            "v2/stories?offset={offset}&limit={STORY_LIMIT}&include={FEED_INCLUDE},user_icon,user_follow_status&includeCategoryTop10Stories=false"
        ))?;
        parse_stories(&response, offset)
    }

    pub fn story_clips(&self, id: &str) -> Result<Vec<RemoteClip>, String> {
        validate_id(id)?;
        let response = self.get(&format!("users/{id}/story/items?include={FEED_INCLUDE}"))?;
        parse_story_clips(&response, id)
    }
}

fn next_offset(value: &Value, offset: usize, received: usize) -> Result<Option<usize>, String> {
    if received == 0 {
        return Ok(None);
    }
    if let Some(next) = next_page(value)? {
        let url = api_url(&next)?;
        if url.path() != "/v2/stories" {
            return Err("Medal returned an invalid stories page.".into());
        }
        return Ok(url
            .query_pairs()
            .find(|(key, _)| key == "offset")
            .and_then(|(_, value)| value.parse::<usize>().ok())
            .filter(|n| *n > offset));
    }
    if value.pointer("/meta/next").is_some() {
        return Ok(None);
    }
    Ok(offset.checked_add(received).filter(|next| {
        value
            .pointer("/meta/total")
            .and_then(Value::as_u64)
            .map_or(received >= STORY_LIMIT, |total| (*next as u64) < total)
    }))
}

fn story_content(item: &Value, owner: &str) -> Option<RemoteClip> {
    let content = item.get("content")?;
    if json_flag(item.get("expired")) == Some(true)
        || json_flag(content.get("hasAccess")) == Some(false)
        || json_flag(content.get("policyRemoved")) == Some(true)
    {
        return None;
    }
    let mut clip = parse_clip(content).ok()?;
    if clip.author_id.is_empty() {
        clip.author_id = owner.to_owned();
    }
    validate_id(&clip.author_id).ok()?;
    Some(clip)
}

fn parse_stories(value: &Value, offset: usize) -> Result<StoryPage, String> {
    let Some(rows) = value.get("items").filter(|items| !items.is_null()) else {
        return Ok(StoryPage::default());
    };
    let rows = rows
        .as_array()
        .ok_or("Medal returned an unsupported stories response.")?;
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    for row in rows {
        if row["type"] != "USER" {
            continue;
        }
        let Ok(user) = parse_profile(&row["user"]) else {
            continue;
        };
        let mut first = story_content(&row["firstItem"], &user.id);
        if let Some(clip) = &mut first
            && clip.username.is_empty()
            && clip.author_id == user.id
        {
            clip.username.clone_from(&user.username);
        }
        let count = row
            .get("itemCount")
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or_else(|| usize::from(first.is_some()));
        if count == 0 || !seen.insert(user.id.clone()) {
            continue;
        }
        items.push(Story {
            user,
            viewed: json_flag(row.get("viewed")).unwrap_or(false),
            recommended: json_flag(row.get("isRecommended")).unwrap_or(false),
            count,
            first,
        });
    }
    Ok(StoryPage {
        items,
        next: next_offset(value, offset, rows.len())?,
    })
}

fn parse_story_clips(value: &Value, owner: &str) -> Result<Vec<RemoteClip>, String> {
    if value.is_null() || value.get("items").is_some_and(Value::is_null) {
        return Ok(Vec::new());
    }
    let rows = value
        .as_array()
        .or_else(|| value.get("items")?.as_array())
        .ok_or("Medal returned an unsupported story response.")?;
    let mut seen = HashSet::new();
    Ok(rows
        .iter()
        .filter_map(|row| story_content(row, owner))
        .filter(|clip| clip.video_url.is_some() && seen.insert(clip.id.clone()))
        .collect())
}
