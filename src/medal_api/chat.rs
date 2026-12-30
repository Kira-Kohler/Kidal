mod model;
mod wire;

use super::{Profile, RemoteClip, random_identifier, validate_id};
pub use model::{Address, Inbox, Room, can_attach, link_id};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};
use wire::{Packet, Socket};
use zeroize::Zeroizing;

const PAGE_SIZE: usize = 50;
pub const TEXT_LIMIT: usize = 2000;
const TIMEOUT: Duration = Duration::from_secs(18);
const UNCERTAIN: &str =
    "Medal did not confirm delivery. Check the conversation before sending again.";

pub enum Target {
    Existing(Address),
    Friend(Box<Profile>),
}

pub enum Command {
    History(Address, Option<String>),
    Send(Target, String, Option<Box<RemoteClip>>),
}

pub enum Update {
    Change(u8, u8, Value),
    Ready,
    History(Address, Result<Value, String>),
    Sent(Result<Address, String>),
    Closed(String),
}

pub struct Connection {
    tx: mpsc::SyncSender<Command>,
    pub events: mpsc::Receiver<Update>,
    stop: Arc<AtomicBool>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Connection {
    pub fn open(
        me: String,
        key: Zeroizing<String>,
        ctx: eframe::egui::Context,
    ) -> Result<Self, String> {
        let (tx, rx) = mpsc::sync_channel(10);
        let (updates, events) = mpsc::sync_channel(128);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        std::thread::Builder::new()
            .name("kidal-chat".into())
            .spawn(move || {
                let emit = |event| {
                    let result = updates.send(event);
                    ctx.request_repaint();
                    result.map_err(|_| "Chat closed.".to_owned())
                };
                let result = Socket::connect(&me, &key);
                drop(key);
                let session =
                    result.and_then(|mut socket| run(&mut socket, &me, rx, &stopped, &emit));
                if let Err(e) = session {
                    let _ = emit(Update::Closed(e));
                }
            })
            .map_err(|_| "Could not start chat.".to_owned())?;
        Ok(Self { tx, events, stop })
    }

    pub fn submit(&self, command: Command) -> bool {
        self.tx.try_send(command).is_ok()
    }
}

trait Transport {
    fn call(&mut self, sub: u8, action: u8, body: Value) -> Result<String, String>;
    fn next(&mut self) -> Result<Option<Packet>, String>;
}

impl Transport for Socket {
    fn call(&mut self, sub: u8, action: u8, body: Value) -> Result<String, String> {
        self.call(sub, action, body)
    }
    fn next(&mut self) -> Result<Option<Packet>, String> {
        self.next()
    }
}

type Emit<'a> = dyn Fn(Update) -> Result<(), String> + 'a;

fn run(
    socket: &mut impl Transport,
    me: &str,
    rx: mpsc::Receiver<Command>,
    stopped: &AtomicBool,
    emit: &Emit<'_>,
) -> Result<(), String> {
    let started = Instant::now();
    let mut authenticated = false;
    let mut ready = false;
    while !stopped.load(Ordering::Acquire) {
        if !ready && started.elapsed() > TIMEOUT {
            return Err("Medal took too long to load your inbox.".into());
        }
        if ready && let Ok(command) = rx.try_recv() {
            match command {
                Command::History(addr, oldest) => {
                    let body = json!({"communityID":addr.room,"channelID":addr.channel,"lastID":oldest,"limit":PAGE_SIZE});
                    let reply = rpc(socket, 5, 2, body, stopped, emit)?;
                    let history = reply.ok_or_else(|| "Could not load messages.".to_owned());
                    emit(Update::History(addr, history))?;
                }
                Command::Send(target, text, clip) => {
                    let result = send(socket, me, target, (&text, clip.as_deref()), stopped, emit);
                    match result {
                        Ok(Some(address)) => emit(Update::Sent(Ok(address)))?,
                        Ok(None) => emit(Update::Sent(Err(
                            "Medal declined the message. Check the recipient and attachment."
                                .into(),
                        )))?,
                        Err(_) => return Err(UNCERTAIN.into()),
                    }
                }
            }
        }
        match socket.next()? {
            Some(Packet::Push([0, 0, 2], v)) if v["data"]["id"] == me && v["success"] == true => {
                authenticated = true
            }
            Some(Packet::Push([0, 0, 0 | 2], _)) => {
                return Err("Sign in again to connect to Medal chat.".into());
            }
            Some(Packet::Push([1, 0, 9], _)) if authenticated && !ready => {
                ready = true;
                emit(Update::Ready)?
            }
            Some(packet) if authenticated => forward(packet, emit)?,
            _ => {}
        }
    }
    Ok(())
}

fn forward(packet: Packet, emit: &Emit<'_>) -> Result<(), String> {
    match packet {
        Packet::Push([1, sub @ (0 | 1 | 3 | 4 | 5), action @ (1 | 4 | 5)], v) => {
            emit(Update::Change(sub, action, v))
        }
        Packet::Push([0, 0, 0], _) => Err("Medal chat session expired.".into()),
        _ => Ok(()),
    }
}

fn rpc(
    socket: &mut impl Transport,
    sub: u8,
    action: u8,
    body: Value,
    stopped: &AtomicBool,
    emit: &Emit<'_>,
) -> Result<Option<Value>, String> {
    if stopped.load(Ordering::Acquire) {
        return Err("Chat closed.".into());
    }
    let id = socket.call(sub, action, body)?;
    let start = Instant::now();
    while start.elapsed() < TIMEOUT && !stopped.load(Ordering::Acquire) {
        match socket.next()? {
            Some(Packet::Reply(key, mut reply)) if key == id => {
                return Ok((reply["success"] == true).then(|| reply["data"].take()));
            }
            Some(packet) => forward(packet, emit)?,
            None => {}
        }
    }
    Err("Medal chat took too long to respond.".into())
}

pub fn composition(me: &str, text: &str, clip: Option<&RemoteClip>) -> Option<String> {
    let mut text = text.trim().to_owned();
    if let Some(clip) = clip {
        if !can_attach(clip, me) {
            return None;
        }
        let link = clip.share_url.as_deref()?;
        if !text.is_empty() {
            text.push('\n')
        }
        text.push_str(link);
    }
    (!text.is_empty() && text.encode_utf16().count() <= TEXT_LIMIT).then_some(text)
}

fn send(
    socket: &mut impl Transport,
    me: &str,
    target: Target,
    content: (&str, Option<&RemoteClip>),
    stopped: &AtomicBool,
    emit: &Emit<'_>,
) -> Result<Option<Address>, String> {
    let (text, clip) = content;
    let Some(text) = composition(me, text, clip) else {
        return Ok(None);
    };
    let temp = random_identifier()?;
    let embeds = if let Some(c) = clip {
        let mut child = json!({"contentId":c.id,"contentTitle":c.title,"contentShareUrl":c.share_url,"poster":{"userId":c.author_id,"userName":c.username}});
        if let Some(mut url) = c
            .thumbnail_url
            .as_deref()
            .and_then(|s| super::media_url(s).ok())
        {
            url.set_query(None);
            url.set_fragment(None);
            child["thumbnailUrl"] = json!(url.as_str());
        }
        json!([{"type":"medal","data":{"contentId":c.id,"children":[child],"streamName":"Chat clip","title":c.title,"unseenCount":0}}])
    } else {
        json!([])
    };
    let address = match target {
        Target::Existing(address) => address,
        Target::Friend(friend) => {
            if friend.id == me
                || validate_id(&friend.id).is_err()
                || friend.is_following != Some(true)
                || !friend.follows_you
            {
                return Ok(None);
            }
            let request = json!({"type":"request","name":"","partners":[friend.id]});
            let Some(data) = rpc(socket, 1, 3, request, stopped, emit)? else {
                return Ok(None);
            };
            let community = &data["community"];
            let Some(room) = community["id"].as_str().filter(|s| validate_id(s).is_ok()) else {
                return Err(UNCERTAIN.into());
            };
            let Some(channel) = model::values(&data["channels"]).iter().find(|c| {
                c["type"] == "text" && c["community_id"] == room && c["status"] == "active"
            }) else {
                return Err(UNCERTAIN.into());
            };
            if !matches!(community["type"].as_str(), Some("request" | "private"))
                || data["member"]["user_id"] != me
                || data["member"]["community_id"] != room
                || data["member"]["status"] != "active"
            {
                return Ok(None);
            }
            let query = json!({"communityID":room,"limit":PAGE_SIZE});
            let Some(members) = rpc(socket, 3, 2, query, stopped, emit)? else {
                return Ok(None);
            };
            let participants = model::values(&members);
            if participants.len() != 2
                || !participants.iter().all(|m| m["community_id"] == room)
                || !participants
                    .iter()
                    .any(|m| m["user_id"] == me && m["status"] == "active")
                || !participants.iter().any(|m| {
                    m["user_id"] == friend.id
                        && matches!(m["status"].as_str(), Some("active" | "pending"))
                })
            {
                return Ok(None);
            }
            emit(Update::Change(0, 1, community.clone()))?;
            emit(Update::Change(3, 1, members))?;
            emit(Update::Change(4, 1, channel.clone()))?;
            Address {
                room: room.to_owned(),
                channel: super::string(channel, "id"),
            }
        }
    };
    validate_id(&address.room)?;
    validate_id(&address.channel)?;
    let body = json!({"type":"text","user":format!("user:{me}"),"text":text,"embeds":embeds,"meta":{"platform":"web"},"temp":temp,"channelID":address.channel,"communityID":address.room});
    let Some(reply) = rpc(socket, 5, 3, body, stopped, emit)? else {
        return Ok(None);
    };
    if !address.matches(&reply)
        || reply["user"] != format!("user:{me}")
        || model::Message::parse(&reply).is_none()
        || reply["temp"].as_str().is_some_and(|s| s != temp)
    {
        return Err(UNCERTAIN.into());
    }
    emit(Update::Change(5, 1, reply))?;
    Ok(Some(address))
}
