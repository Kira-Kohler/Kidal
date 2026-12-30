use super::*;
use std::collections::HashSet;

pub const PAGE_SIZE: usize = 20;
const PROFILE_INCLUDE: &str = "user_stats,user_icon,user_follow_status,user_story";
const LIST_INCLUDE: &str = "user_stats,user_state,user_status,user_icon,user_follow_status,following_categories,user_story";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PeopleList {
    #[default]
    Search,
    Followers,
    Following,
    Friends,
}

#[derive(Clone, Debug, Default)]
pub struct PeoplePage {
    pub items: Vec<Profile>,
    pub next: Option<usize>,
}

impl PeopleList {
    fn endpoint(self, user_id: &str, query: &str, offset: usize) -> Result<Option<Url>, String> {
        let query = query.trim().trim_start_matches('@').trim();
        if self == Self::Search && query.is_empty() {
            return Ok(None);
        }
        validate_id(user_id)?;
        let mut url = match self {
            Self::Search => api_url("search")?,
            Self::Followers => api_url(&format!("users/{user_id}/followers"))?,
            Self::Following => api_url(&format!("users/{user_id}/following"))?,
            Self::Friends => api_url(&format!("users/{user_id}/friends"))?,
        };
        {
            let mut params = url.query_pairs_mut();
            if self != Self::Friends && !query.is_empty() {
                params.append_pair("q", query);
            }
            if self == Self::Search {
                params.append_pair("collection", "");
            }
            params
                .append_pair("limit", &PAGE_SIZE.to_string())
                .append_pair("offset", &offset.to_string());
            match self {
                Self::Search => {}
                Self::Friends => {
                    params.append_pair("include", PROFILE_INCLUDE);
                }
                Self::Followers | Self::Following => {
                    params.append_pair("include", LIST_INCLUDE);
                }
            }
        }
        Ok(Some(url))
    }

    fn parse(self, value: &Value, offset: usize, viewer_id: &str) -> Result<PeoplePage, String> {
        let entries = match self {
            Self::Search => value.get("users").and_then(Value::as_array),
            _ => value
                .as_array()
                .or_else(|| value.get("items").and_then(Value::as_array)),
        }
        .ok_or_else(|| "Medal returned an unsupported people list.".to_owned())?;
        let mut seen = HashSet::new();
        let mut items = Vec::with_capacity(entries.len());
        for entry in entries {
            let mut profile = parse_profile(entry)?;
            if (self != Self::Search && profile.id == viewer_id) || !seen.insert(profile.id.clone())
            {
                continue;
            }
            if matches!(self, Self::Following | Self::Friends) {
                profile.is_following.get_or_insert(true);
            }
            if matches!(self, Self::Followers | Self::Friends) {
                profile.follows_you = true;
            }
            items.push(profile);
        }
        let next = if entries.len() >= PAGE_SIZE {
            offset.checked_add(entries.len())
        } else {
            None
        };
        Ok(PeoplePage { items, next })
    }
}

fn follow_request(
    client: &Client,
    user_id: &str,
    id: &str,
    following: bool,
) -> Result<reqwest::blocking::RequestBuilder, String> {
    validate_id(user_id)?;
    validate_id(id)?;
    if user_id == id {
        return Err("You cannot follow your own Medal account.".into());
    }
    let action = if following { "follow" } else { "unfollow" };
    Ok(client
        .post(api_url(&format!("users/{user_id}/following"))?)
        .json(&json!({"action": action, "followingId": id})))
}

impl ApiClient {
    pub fn people(
        &self,
        list: PeopleList,
        query: &str,
        offset: usize,
    ) -> Result<PeoplePage, String> {
        let Some(url) = list.endpoint(&self.user_id, query, offset)? else {
            return Ok(PeoplePage::default());
        };
        list.parse(&self.get(url.as_str())?, offset, &self.user_id)
    }

    pub fn person(&self, id: &str) -> Result<Profile, String> {
        validate_id(id)?;
        let profile = parse_profile(&self.get(&format!("users/{id}?include={PROFILE_INCLUDE}"))?)?;
        if profile.id != id {
            return Err("Medal returned a different profile. Refresh and retry.".into());
        }
        Ok(profile)
    }

    pub fn set_following(&self, id: &str, following: bool) -> Result<(), String> {
        let response = follow_request(&self.client, &self.user_id, id, following)?
            .send()
            .map_err(network_error)?;
        check_status(&response)?;
        if response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|kind| kind.starts_with("application/json"))
        {
            let result = response_json(response)?;
            if result == false || result["success"] == false {
                return Err("Medal could not update this follow. Refresh and retry.".into());
            }
        }
        Ok(())
    }
}
