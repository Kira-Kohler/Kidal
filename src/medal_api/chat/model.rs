use super::super::{Profile, RemoteClip, identifier, media_url, share_url, string, validate_id};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::HashMap;

fn field_id(v: &Value, key: &str) -> Option<String> {
    identifier(v.get(key)).filter(|s| validate_id(s).is_ok())
}

fn picture(value: &Value) -> Option<String> {
    value
        .pointer("/image/data")
        .and_then(Value::as_str)
        .and_then(|s| media_url(s).ok())
        .map(Into::into)
}

fn timestamp(value: &Value) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value.as_str()?)
        .ok()
        .map(Into::into)
}

pub fn link_id(link: &str) -> Option<String> {
    let url = url::Url::parse(link).ok()?;
    let id = url.path_segments()?.next_back()?;
    validate_id(id).ok()?;
    if share_url(link, id).is_none()
        && !(url.scheme() == "https"
            && url.host_str() == Some("medal.tv")
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == format!("/clips/{id}"))
    {
        return None;
    }
    Some(id.to_owned())
}

pub fn can_attach(clip: &RemoteClip, me: &str) -> bool {
    (clip.privacy == 0 || (clip.privacy == 1 && clip.author_id == me && !me.is_empty()))
        && validate_id(&clip.id).is_ok()
        && clip
            .share_url
            .as_deref()
            .and_then(|s| share_url(s, &clip.id))
            .is_some()
}

pub(super) fn values(v: &Value) -> &[Value] {
    match v {
        Value::Array(a) => a,
        Value::Object(_) => std::slice::from_ref(v),
        _ => &[],
    }
}

#[derive(Clone, PartialEq, Eq, Default)]
pub struct Address {
    pub room: String,
    pub channel: String,
}

impl Address {
    pub(super) fn matches(&self, v: &Value) -> bool {
        v["channel_id"] == self.channel && v["community_id"] == self.room
    }
}

#[derive(Clone, Default)]
pub struct Attachment {
    pub id: String,
    pub title: String,
    pub image: Option<String>,
}

impl Attachment {
    fn parse(embed: &Value) -> Option<Self> {
        if embed["type"] != "medal" {
            return None;
        }
        let data = &embed["data"];
        let child = &data["children"][0];
        let id = field_id(data, "contentId").or_else(|| field_id(child, "contentId"))?;
        let title = child["contentTitle"]
            .as_str()
            .or_else(|| data["title"].as_str())
            .unwrap_or("Medal clip")
            .to_owned();
        let image = ["thumbnail360p", "thumbnailUrl", "thumbnail480p"]
            .iter()
            .find_map(|k| media_url(child[*k].as_str()?).ok().map(Into::into));
        Some(Self { id, title, image })
    }
}

#[derive(Clone, Default)]
pub struct Message {
    pub id: String,
    pub temp: String,
    pub user: String,
    pub author: String,
    pub time: DateTime<Utc>,
    pub text: String,
    pub clip: Option<Attachment>,
}

impl Message {
    pub(super) fn parse(v: &Value) -> Option<Self> {
        let id = field_id(v, "id")?;
        let time = timestamp(&v["created_at"])?;
        let user = v["user"]
            .as_str()
            .and_then(|s| s.strip_prefix("user:"))
            .map(str::to_owned)
            .or_else(|| field_id(v, "user_id"))
            .unwrap_or_default();
        let mut text = string(v, "text");
        let mut clip = values(&v["embeds"]).iter().find_map(Attachment::parse);
        if let Some(last) = text.split_whitespace().next_back()
            && let Some(id) = link_id(last)
            && clip.as_ref().is_none_or(|c| c.id == id)
        {
            clip.get_or_insert_with(|| Attachment {
                id,
                title: "Medal clip".into(),
                image: None,
            });
            text = text.trim_end().trim_end_matches(last).trim_end().to_owned();
        }
        if text.is_empty() && clip.is_none() {
            if v["type"] == "system" {
                return None;
            }
            text = "Attachment on Medal".into();
        }
        Some(Self {
            id,
            temp: string(v, "temp"),
            user,
            author: string(v, "userName"),
            time,
            text,
            clip,
        })
    }
}

#[derive(Default)]
pub struct Room {
    pub address: Address,
    pub kind: String,
    pub name: String,
    pub image: Option<String>,
    pub members: HashMap<String, Profile>,
    pub joined: bool,
    pub writable: bool,
    pub updated: DateTime<Utc>,
    pub messages: Vec<Message>,
    pub loaded: bool,
    pub loading: bool,
    pub earlier: Option<String>,
    pub error: Option<String>,
    pub unseen: bool,
}

impl Room {
    pub fn peer(&self) -> Option<&Profile> {
        if !matches!(self.kind.as_str(), "private" | "request") || self.members.len() != 1 {
            return None;
        }
        self.members.values().next()
    }

    pub fn visible(&self) -> bool {
        self.joined
            && !self.address.channel.is_empty()
            && matches!(self.kind.as_str(), "private" | "request" | "group")
    }

    pub fn recipient(&self) -> Profile {
        if let Some(peer) = self.peer() {
            return peer.clone();
        }
        let name = if self.kind == "group" && !self.name.is_empty() {
            self.name.clone()
        } else {
            let mut names = self
                .members
                .values()
                .map(|p| p.username.as_str())
                .collect::<Vec<_>>();
            names.sort_unstable();
            names.join(", ")
        };
        Profile {
            username: if name.is_empty() {
                "Medal conversation".into()
            } else {
                name
            },
            avatar_url: self.image.clone(),
            ..Default::default()
        }
    }

    pub fn can_send(&self) -> bool {
        self.visible() && self.writable && (self.kind == "group" || self.peer().is_some())
    }

    fn merge(&mut self, values: &[Value]) {
        for v in values.iter().filter(|v| self.address.matches(v)) {
            if let Some(msg) = Message::parse(v) {
                if let Some(old) = self.messages.iter_mut().find(|m| {
                    m.id == msg.id
                        || (!msg.temp.is_empty() && m.temp == msg.temp && m.user == msg.user)
                }) {
                    *old = msg
                } else {
                    self.messages.push(msg)
                }
            }
        }
        self.messages
            .sort_by(|a, b| a.time.cmp(&b.time).then(a.id.cmp(&b.id)));
    }

    pub fn history(&mut self, v: Result<Value, String>) {
        self.loading = false;
        match v {
            Err(e) => self.error = Some(e),
            Ok(v) => {
                let rows = values(&v);
                let before = self.earlier.take();
                self.earlier = (rows.len() >= super::PAGE_SIZE)
                    .then(|| {
                        rows.iter()
                            .filter(|v| self.address.matches(v))
                            .min_by_key(|v| timestamp(&v["created_at"]))
                            .and_then(|v| field_id(v, "id"))
                    })
                    .flatten()
                    .filter(|id| Some(id) != before.as_ref());
                self.merge(rows);
                self.loaded = true;
                self.error = None;
            }
        }
    }
}

#[derive(Default)]
pub struct Inbox {
    pub rooms: HashMap<String, Room>,
}

impl Inbox {
    pub fn direct(&self, id: &str) -> Option<&Room> {
        self.rooms
            .values()
            .filter(|r| r.visible() && r.peer().is_some_and(|p| p.id == id))
            .max_by_key(|r| (r.can_send(), r.updated))
    }

    pub fn apply(
        &mut self,
        me: &str,
        sub: u8,
        action: u8,
        body: &Value,
        active: Option<&str>,
        live: bool,
    ) {
        for v in values(body) {
            let Some(id) = field_id(v, if sub <= 1 { "id" } else { "community_id" }) else {
                continue;
            };
            let removed = action == 5
                || matches!(
                    v["status"].as_str(),
                    Some("deleted" | "inactive" | "removed" | "left" | "blocked")
                );
            if sub <= 1 && removed {
                self.rooms.remove(&id);
                continue;
            }
            let room = self.rooms.entry(id.clone()).or_default();
            room.address.room = id.clone();
            match sub {
                0 | 1 => {
                    if let Some(kind) = v["type"].as_str() {
                        room.kind = kind.to_owned()
                    }
                    if let Some(name) = v["name"].as_str() {
                        room.name = name.to_owned()
                    }
                    if v.get("image").is_some() {
                        room.image = picture(v)
                    }
                    if let Some(ts) = timestamp(&v["updated_at"]) {
                        room.updated = ts
                    }
                }
                3 => {
                    let Some(user) = field_id(v, "user_id") else {
                        continue;
                    };
                    if user == me {
                        if removed {
                            self.rooms.remove(&id);
                            continue;
                        }
                        room.joined = true;
                        if let Some(status) = v["status"].as_str() {
                            room.writable = status == "active"
                        }
                    } else if removed {
                        room.members.remove(&user);
                    } else {
                        let member = room.members.entry(user.clone()).or_default();
                        member.id = user;
                        if member.badges.is_empty() || v.get("roles").is_some() {
                            member.badges = super::super::user_badges(v, &member.id);
                        }
                        if let Some(name) = v["username"].as_str() {
                            member.username = name.to_owned()
                        }
                        if v.get("image").is_some() {
                            member.avatar_url = picture(v)
                        }
                    }
                }
                4 => {
                    let Some(channel) = field_id(v, "id") else {
                        continue;
                    };
                    if removed && room.address.channel == channel {
                        self.rooms.remove(&id);
                        continue;
                    }
                    if !removed && v["type"] == "text" && room.address.channel.is_empty() {
                        room.address.channel = channel
                    }
                }
                5 if room.address.matches(v) => {
                    if removed {
                        room.messages.retain(|m| v["id"] != m.id)
                    } else {
                        let previous = room.messages.last().map(|m| m.id.clone());
                        room.merge(std::slice::from_ref(v));
                        if live
                            && active != Some(id.as_str())
                            && room
                                .messages
                                .last()
                                .is_some_and(|m| Some(&m.id) != previous.as_ref() && m.user != me)
                        {
                            room.unseen = true
                        }
                    }
                }
                _ => {}
            }
        }
    }
}
