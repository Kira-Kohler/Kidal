use super::*;
use crate::medal_api::chat::{self, Command, Connection, Inbox, Room, Target, Update};

#[derive(Default)]
pub(super) struct Draft {
    pub text: String,
    pub clip: Option<RemoteClip>,
    pub error: Option<String>,
}

#[derive(Default)]
pub(super) struct Chat {
    connection: Option<Connection>,
    pub inbox: Inbox,
    pub ready: bool,
    pub disconnected: Option<String>,
    pub selected: Option<String>,
    pub new_friend: Option<Profile>,
    pub friends: social::Listing<Profile>,
    pub show_friends: bool,
    pub query: String,
    pub picking_clip: bool,
    pub clip_query: String,
    pub choosing_for: Option<RemoteClip>,
    pub loading_clip: bool,
    ticket: u64,
    pub drafts: HashMap<String, Draft>,
    pub sending: Option<String>,
    pub focus: bool,
}

impl Chat {
    pub fn room(&self) -> Option<&Room> {
        self.inbox
            .rooms
            .get(self.selected.as_deref()?)
            .filter(|r| r.visible())
    }

    pub fn draft_key(&self) -> Option<String> {
        self.room()
            .map(|r| r.address.room.clone())
            .or_else(|| self.new_friend.as_ref().map(|p| format!("friend:{}", p.id)))
    }

    pub fn ordered(&self) -> Vec<String> {
        let mut rooms = self
            .inbox
            .rooms
            .values()
            .filter(|r| r.visible())
            .collect::<Vec<_>>();
        rooms.sort_by_key(|r| {
            std::cmp::Reverse((
                r.messages.last().map(|m| m.time).unwrap_or(r.updated),
                &r.address.room,
            ))
        });
        rooms.into_iter().map(|r| r.address.room.clone()).collect()
    }

    pub fn select_room(&mut self, room: String) {
        if let Some(r) = self.inbox.rooms.get_mut(&room) {
            if let Some(person) = r.peer() {
                let key = format!("friend:{}", person.id);
                if self.sending.as_ref() != Some(&key)
                    && !self.drafts.contains_key(&room)
                    && let Some(draft) = self.drafts.remove(&key)
                {
                    self.drafts.insert(room.clone(), draft);
                }
            }
            r.unseen = false;
            self.selected = Some(room);
            self.new_friend = None;
            self.finish_selection();
        }
    }

    pub fn select_friend(&mut self, friend: Profile) {
        if let Some(r) = self.inbox.direct(&friend.id) {
            self.select_room(r.address.room.clone());
        } else {
            self.selected = None;
            self.new_friend = Some(friend);
            self.finish_selection();
        }
    }

    fn finish_selection(&mut self) {
        if let Some(key) = self.draft_key()
            && self.sending.as_deref() != Some(&key)
            && self.room().is_none_or(Room::can_send)
            && self.drafts.get(&key).is_none_or(|d| d.clip.is_none())
            && let Some(clip) = self.choosing_for.take()
        {
            let draft = self.drafts.entry(key).or_default();
            draft.clip = Some(clip);
            draft.error = None;
        }
        self.picking_clip = false;
        self.focus = true;
        if self.show_friends {
            self.query.clear()
        }
        self.show_friends = false;
    }

    fn reconcile(&mut self) {
        if let Some(friend) = &self.new_friend
            && let Some(room) = self.inbox.direct(&friend.id)
        {
            let address = room.address.room.clone();
            let key = format!("friend:{}", friend.id);
            if self.sending.as_deref() == Some(&key) {
                return;
            }
            self.select_room(address);
        }
    }

    pub fn history(&mut self, older: bool) {
        let Some(room) = self
            .selected
            .as_ref()
            .and_then(|id| self.inbox.rooms.get_mut(id))
        else {
            return;
        };
        if !self.ready || room.loading || !room.visible() {
            return;
        }
        let cursor = if older { room.earlier.clone() } else { None };
        let command = Command::History(room.address.clone(), cursor);
        room.loading = self.connection.as_ref().is_some_and(|c| c.submit(command));
        room.error = (!room.loading).then(|| QUEUE_BUSY.into());
    }

    pub fn send(&mut self, me: &str) {
        if !self.ready || self.sending.is_some() || self.choosing_for.is_some() || self.picking_clip
        {
            return;
        }
        self.reconcile();
        let Some(key) = self.draft_key() else { return };
        let target = if let Some(room) = self.room().filter(|r| r.can_send()) {
            Target::Existing(room.address.clone())
        } else if let Some(friend) = &self.new_friend {
            Target::Friend(Box::new(friend.clone()))
        } else {
            return;
        };
        let Some(draft) = self.drafts.get_mut(&key) else {
            return;
        };
        if chat::composition(me, &draft.text, draft.clip.as_ref()).is_none() {
            return;
        }
        let command = Command::Send(target, draft.text.clone(), draft.clip.clone().map(Box::new));
        if self.connection.as_ref().is_some_and(|c| c.submit(command)) {
            self.sending = Some(key);
            draft.error = None;
        } else {
            draft.error = Some(QUEUE_BUSY.into())
        }
    }

    fn apply(&mut self, event: Update, me: &str, on_page: bool) {
        match event {
            Update::Change(sub, action, value) => {
                let selected = on_page.then_some(self.selected.as_deref()).flatten();
                self.inbox
                    .apply(me, sub, action, &value, selected, self.ready);
                if self.ready {
                    self.reconcile()
                }
            }
            Update::Ready => {
                self.ready = true;
                self.reconcile();
                if self.draft_key().is_none()
                    && self.selected.is_none()
                    && self.choosing_for.is_none()
                    && !self.show_friends
                {
                    self.selected = self.ordered().into_iter().next();
                }
            }
            Update::History(addr, reply) => {
                if let Some(room) = self.inbox.rooms.get_mut(&addr.room)
                    && room.address == addr
                {
                    room.history(reply)
                }
            }
            Update::Sent(result) => {
                let Some(key) = self.sending.take() else {
                    return;
                };
                match result {
                    Ok(addr) => {
                        self.drafts.remove(&key);
                        if self.draft_key().as_ref() == Some(&key) && self.choosing_for.is_none() {
                            self.select_room(addr.room);
                            self.focus = true;
                        }
                    }
                    Err(e) => self.drafts.entry(key).or_default().error = Some(e),
                }
                self.reconcile();
            }
            Update::Closed(e) => {
                if let Some(key) = self.sending.take() {
                    self.drafts.entry(key).or_default().error = Some(
                        "Check the conversation before sending again. Delivery was not confirmed."
                            .into(),
                    );
                }
                self.ready = false;
                self.connection = None;
                self.disconnected = Some(e);
            }
        }
    }

    pub fn friends_loaded(&mut self, offset: usize, result: Result<PeoplePage, String>) {
        let friends = &mut self.friends;
        friends.loading = false;
        match result {
            Ok(page) => {
                if offset == 0 {
                    friends.items.clear()
                }
                for person in page.items {
                    if !friends.items.iter().any(|p| p.id == person.id) {
                        friends.items.push(person)
                    }
                }
                friends.next = page.next;
                friends.loaded = true;
                friends.problem = None;
            }
            Err(e) => friends.problem = Some(e),
        }
    }
}

impl Online {
    pub(in crate::app) fn leave_chat(&mut self) {
        self.chat.ticket = self.chat.ticket.wrapping_add(1);
        self.chat.loading_clip = false;
        self.chat.picking_clip = false;
    }

    pub(in crate::app) fn chat_unseen(&self) -> bool {
        self.chat.inbox.rooms.values().any(|r| r.unseen)
    }

    pub(super) fn load_chat_friends(&mut self, ctx: &egui::Context, offset: usize) {
        if self.chat.friends.loading {
            return;
        }
        self.chat.friends.failed_offset = offset;
        self.chat.friends.loading = self.job(ctx, move |api| {
            Event::ChatFriends(offset, api.people(PeopleList::Friends, "", offset))
        });
        self.chat.friends.problem = (!self.chat.friends.loading).then(|| QUEUE_BUSY.into());
    }
}

impl MedalApp {
    pub(super) fn start_chat(&mut self, ctx: &egui::Context) {
        let chat = &mut self.online.chat;
        if chat.connection.is_some() || chat.ready || self.online.api.is_none() {
            return;
        }
        let Some((id, _, key)) = self.auth.recorder_session() else {
            chat.disconnected = Some("Sign in to Medal to open your messages.".into());
            return;
        };
        chat.inbox = Inbox::default();
        chat.disconnected = None;
        match Connection::open(id, key, ctx.clone()) {
            Ok(c) => chat.connection = Some(c),
            Err(e) => chat.disconnected = Some(e),
        }
    }

    pub(super) fn poll_chat(&mut self) {
        let Some(me) = self.auth.user.as_ref() else {
            return;
        };
        let visible = self.page == Page::Chat && !self.online.has_playback();
        let chat = &mut self.online.chat;
        while let Some(c) = &chat.connection {
            let event = match c.events.try_recv() {
                Ok(event) => event,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Update::Closed("Medal chat disconnected.".into())
                }
            };
            chat.apply(event, &me.id, visible);
        }
    }

    pub(super) fn message_friend(&mut self, person: &Profile, ctx: &egui::Context) {
        if !person.follows_you
            || person.is_following != Some(true)
            || self.auth.user.as_ref().is_none_or(|me| me.id == person.id)
        {
            return;
        }
        self.online.social.list = None;
        self.navigate(Page::Chat);
        let chat = &mut self.online.chat;
        chat.choosing_for = None;
        chat.query.clear();
        chat.loading_clip = false;
        chat.ticket = chat.ticket.wrapping_add(1);
        chat.select_friend(person.clone());
        self.start_chat(ctx);
    }

    pub(super) fn chat_shareable(&self, clip: &RemoteClip) -> bool {
        self.auth
            .user
            .as_ref()
            .is_some_and(|me| chat::can_attach(clip, &me.id))
            && !self.online.deleted.contains(&clip.id)
            && !self.online.deleting.contains(&clip.id)
            && !self.share.is_updating_clip(&clip.id)
    }

    pub(super) fn share_in_chat(&mut self, clip: RemoteClip) {
        if !self.chat_shareable(&clip) {
            self.notify("Choose a shareable Medal clip.", true);
            return;
        }
        self.online.stop_playback();
        self.navigate(Page::Chat);
        let chat = &mut self.online.chat;
        chat.ticket = chat.ticket.wrapping_add(1);
        chat.loading_clip = false;
        chat.selected = None;
        chat.new_friend = None;
        chat.picking_clip = false;
        chat.show_friends = false;
        chat.query.clear();
        chat.choosing_for = Some(clip);
    }

    pub(in crate::app) fn prepare_chat_link(&mut self, link: &str, ctx: &egui::Context) {
        let Some(id) = chat::link_id(link) else {
            self.notify("This Medal link is unavailable.", true);
            return;
        };
        let ticket = self.online.chat.ticket.wrapping_add(1);
        if self.online.job(ctx, move |api| {
            Event::ChatClip(
                ticket,
                api.clip(&id).and_then(|clip| {
                    if clip.id == id {
                        Ok(clip)
                    } else {
                        Err("Medal returned a different clip.".into())
                    }
                }),
            )
        }) {
            self.navigate(Page::Chat);
            let chat = &mut self.online.chat;
            chat.ticket = ticket;
            chat.choosing_for = None;
            chat.picking_clip = false;
            chat.loading_clip = true;
        } else {
            self.notify("Connect to Medal to share a clip.", true)
        }
    }

    pub(super) fn chat_clip_loaded(&mut self, ticket: u64, result: Result<RemoteClip, String>) {
        if self.online.chat.ticket != ticket {
            return;
        }
        self.online.chat.loading_clip = false;
        if self.page != Page::Chat {
            return;
        }
        match result {
            Ok(clip) if self.owns_clip(&clip) => self.share_in_chat(clip),
            Ok(_) => self.notify("That clip belongs to a different account.", true),
            Err(e) => self.notify(e, true),
        }
    }

    pub(super) fn attach_chat_clip(&mut self, clip: RemoteClip) {
        if let Some(key) = self.online.chat.draft_key()
            && self.chat_shareable(&clip)
        {
            let chat = &mut self.online.chat;
            let draft = chat.drafts.entry(key).or_default();
            draft.clip = Some(clip);
            draft.error = None;
            chat.focus = true;
            chat.picking_clip = false;
        }
    }

    pub(super) fn open_chat_clip(&mut self, id: String, ctx: &egui::Context) {
        self.online.stop_playback();
        let generation = self.online.playback_generation;
        self.online.clip_loading = self
            .online
            .job(ctx, move |api| Event::Clip(generation, api.clip(&id)));
    }
}
