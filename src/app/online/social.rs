use super::*;

fn adjust_count(count: &mut Option<u64>, following: bool) {
    if let Some(value) = count {
        *value = if following {
            value.saturating_add(1)
        } else {
            value.saturating_sub(1)
        };
    }
}

pub(super) enum Reply {
    People(u64, usize, Result<PeoplePage, String>),
    Person(u64, Result<Profile, String>),
    Following(String, bool, Result<(), String>),
    Tray(u64, usize, Result<StoryPage, String>),
    Items(u64, String, String, Result<Vec<RemoteClip>, String>),
}

pub(super) struct Visit {
    pub id: String,
    pub profile: Option<Profile>,
    pub from: Page,
    pub loading: bool,
    pub error: Option<String>,
    request: u64,
}

#[derive(Default)]
pub(super) struct Listing<T> {
    pub items: Vec<T>,
    pub next: Option<usize>,
    pub loaded: bool,
    pub loading: bool,
    pub problem: Option<String>,
    pub failed_offset: usize,
    request: u64,
}

impl<T> Listing<T> {
    fn append(
        &mut self,
        offset: usize,
        items: Vec<T>,
        next: Option<usize>,
        id: impl Fn(&T) -> &str,
    ) {
        if offset == 0 {
            self.items.clear();
        }
        let mut seen: HashSet<_> = self.items.iter().map(|item| id(item).to_owned()).collect();
        let before = self.items.len();
        self.items.extend(
            items
                .into_iter()
                .filter(|item| seen.insert(id(item).to_owned())),
        );
        self.next = next.filter(|n| *n > offset && (offset == 0 || self.items.len() > before));
        self.loaded = true;
        self.problem = None;
    }

    fn start(&mut self, request: u64, offset: usize, queued: bool) {
        self.loading = queued;
        self.failed_offset = offset;
        self.problem = (!queued).then(|| QUEUE_BUSY.into());
        self.request = request;
    }
}

pub(super) struct Social {
    pub people: Listing<Profile>,
    pub list: Option<PeopleList>,
    pub query: String,
    pub focus: bool,
    pub due: Option<Instant>,
    pub tray: Listing<Story>,
    pub opening_story: Option<u64>,
    pub visit: Option<Visit>,
    pub confirming: Option<Profile>,
    pub story_picker: bool,
    story_refresh: Option<Instant>,
    pub pending: HashSet<String>,
    serial: u64,
}

impl Default for Social {
    fn default() -> Self {
        Self {
            people: Listing::default(),
            list: Some(PeopleList::Friends),
            query: String::new(),
            focus: false,
            due: None,
            tray: Listing::default(),
            opening_story: None,
            visit: None,
            confirming: None,
            story_picker: false,
            story_refresh: None,
            pending: HashSet::new(),
            serial: 0,
        }
    }
}

impl Social {
    pub(super) fn scroll_key(&self) -> (Option<PeopleList>, Option<String>) {
        (self.list, self.visit.as_ref().map(|visit| visit.id.clone()))
    }
    pub(super) fn visitor_banner(&self) -> Option<&str> {
        self.visit.as_ref()?.profile.as_ref()?.banner_url.as_deref()
    }
    pub(super) fn refresh_busy(&self) -> bool {
        self.tray.loading || self.people.loading
    }
    pub(super) fn busy(&self) -> bool {
        self.refresh_busy()
            || self.opening_story.is_some()
            || !self.pending.is_empty()
            || self.visit.as_ref().is_some_and(|visit| visit.loading)
    }
    fn ticket(&mut self) -> u64 {
        self.serial = self.serial.wrapping_add(1);
        self.serial
    }
    pub(super) fn select(&mut self, list: Option<PeopleList>) {
        self.list = list;
        self.query.clear();
        self.due = None;
        self.people = Listing::default();
    }
    pub(super) fn search_changed(&mut self) {
        self.people = Listing::default();
        self.due = Some(Instant::now() + Duration::from_millis(300));
    }
    pub(super) fn searching(&self) -> bool {
        !self.query.trim().trim_start_matches('@').trim().is_empty()
    }
    pub(super) fn active(&self) -> Option<PeopleList> {
        if self.searching() {
            Some(PeopleList::Search)
        } else {
            self.list
        }
    }
    fn apply_follow(&mut self, id: &str, following: bool) {
        let update = |profile: &mut Profile| {
            if profile.id == id && profile.is_following != Some(following) {
                profile.is_following = Some(following);
                adjust_count(&mut profile.followers, following);
            }
        };
        for profile in &mut self.people.items {
            update(profile);
        }
        if let Some(person) = self.visit.as_mut().and_then(|v| v.profile.as_mut()) {
            update(person);
        }
        for item in &mut self.tray.items {
            update(&mut item.user);
        }
        if !following
            && matches!(
                self.active(),
                Some(PeopleList::Following | PeopleList::Friends)
            )
        {
            self.people.items.retain(|p| p.id != id);
        }
        if self.people.loading || self.active() != Some(PeopleList::Search) {
            self.people.request = 0;
            self.people.loaded = false;
            self.people.loading = false;
            self.people.problem = None;
            self.people.next = None;
        }
    }
}

impl Online {
    pub(in crate::app) fn leave_visitor(&mut self) {
        self.social.visit = None;
        self.social.opening_story = None;
    }

    pub(super) fn request_people(&mut self, ctx: &egui::Context, offset: usize) {
        let Some(list) = self.social.active() else {
            return;
        };
        if self.social.people.loading || self.api.is_none() {
            return;
        }
        let query = self.social.query.clone();
        let ticket = self.social.ticket();
        let queued = self.job(ctx, move |api| {
            Event::Social(Reply::People(
                ticket,
                offset,
                api.people(list, &query, offset),
            ))
        });
        self.social.people.start(ticket, offset, queued);
    }
    pub(super) fn ensure_stories(&mut self, ctx: &egui::Context) {
        let tray = &self.social.tray;
        let stale = self
            .social
            .story_refresh
            .is_some_and(|at| at.elapsed() >= Duration::from_secs(180));
        if (!tray.loaded || stale) && !tray.loading && tray.problem.is_none() {
            self.request_stories(ctx, 0);
        }
    }
    pub(super) fn request_stories(&mut self, ctx: &egui::Context, offset: usize) {
        if self.social.tray.loading || self.api.is_none() {
            return;
        }
        let ticket = self.social.ticket();
        let queued = self.job(ctx, move |api| {
            Event::Social(Reply::Tray(ticket, offset, api.stories(offset)))
        });
        self.social.tray.start(ticket, offset, queued);
    }
    pub(super) fn refresh_stories(&mut self, ctx: &egui::Context) {
        self.social.tray.loading = false;
        self.request_stories(ctx, 0);
    }
    pub(super) fn refresh_social(&mut self, ctx: &egui::Context) {
        self.refresh_stories(ctx);
        self.load_profile(ctx);
        if self.social.active().is_some() {
            self.request_people(ctx, 0);
        } else {
            self.load(Source::Friends, false, ctx);
        }
    }
    pub(super) fn refresh_after_follow(&mut self, id: &str, following: bool, ctx: &egui::Context) {
        self.social.apply_follow(id, following);
        if let Some(visit) = &mut self.social.visit
            && visit.id == id
            && visit.loading
        {
            visit.loading = false;
            self.load_visitor(ctx);
        }
        if self.profile_loading || self.saving {
            self.profile_refresh_pending = true;
        } else {
            self.load_profile(ctx);
        }
        self.refresh_stories(ctx);
        if let Some(list) = self.collections.get_mut(&Source::Friends) {
            list.loaded = false;
            list.problem = None;
        }
    }
    pub(super) fn load_visitor(&mut self, ctx: &egui::Context) {
        let Some(visit) = self.social.visit.as_ref() else {
            return;
        };
        if visit.loading {
            return;
        }
        let id = visit.id.clone();
        let request = self.social.ticket();
        let loading = self.job(ctx, move |api| {
            Event::Social(Reply::Person(request, api.person(&id)))
        });
        if let Some(visit) = self.social.visit.as_mut() {
            visit.request = request;
            visit.loading = loading;
            visit.error = (!loading).then(|| QUEUE_BUSY.into());
        }
    }
}

impl MedalApp {
    pub(super) fn open_people(&mut self, list: PeopleList) {
        self.navigate(Page::Feed);
        self.online.community.selected_game = None;
        self.online.community.tab = CommunityTab::Friends;
        let focus = list == PeopleList::Search;
        self.online
            .social
            .select(Some(if focus { PeopleList::Friends } else { list }));
        self.online.social.focus = focus;
    }

    pub(super) fn open_author(&mut self, clip: &RemoteClip, ctx: &egui::Context) {
        if !clip.author_id.is_empty() {
            self.visit_person(clip.author_id.clone(), ctx);
        }
    }

    pub(super) fn visit_person(&mut self, id: String, ctx: &egui::Context) {
        let from = self
            .online
            .social
            .visit
            .as_ref()
            .map_or(self.page, |visit| visit.from);
        self.online.stop_playback();
        if self.auth.user.as_ref().is_some_and(|user| user.id == id) {
            self.navigate(Page::Account);
            return;
        }
        self.navigate(Page::Feed);
        self.online.social.visit = Some(Visit {
            id: id.clone(),
            from,
            profile: None,
            request: 0,
            loading: false,
            error: None,
        });
        self.online.load_visitor(ctx);
        self.online.load(Source::Author(id), false, ctx);
    }

    pub(super) fn request_follow(
        &mut self,
        profile: &Profile,
        following: bool,
        ctx: &egui::Context,
    ) {
        if self.auth.user.as_ref().is_none_or(|me| me.id == profile.id)
            || profile.is_following != Some(!following)
            || self.online.social.pending.contains(&profile.id)
        {
            return;
        }
        let id = profile.id.clone();
        if self.online.job(ctx, move |api| {
            let result = api.set_following(&id, following);
            Event::Social(Reply::Following(id, following, result))
        }) {
            self.online.social.pending.insert(profile.id.clone());
        }
    }

    pub(super) fn watch_story(&mut self, profile: &Profile, ctx: &egui::Context) {
        let ticket = self.online.social.ticket();
        let id = profile.id.clone();
        let name = profile.username.clone();
        if self.online.job(ctx, move |api| {
            Event::Social(Reply::Items(ticket, id.clone(), name, api.story_clips(&id)))
        }) {
            self.online.social.opening_story = Some(ticket);
        }
    }

    pub(super) fn receive_social(&mut self, event: Reply, ctx: &egui::Context) {
        match event {
            Reply::People(request, offset, result) => {
                let people = &mut self.online.social.people;
                if !people.loading || people.request != request {
                    return;
                }
                people.loading = false;
                match result {
                    Ok(page) => {
                        people.append(offset, page.items, page.next, |p| &p.id);
                        let loaded = people.items.len() as u64;
                        let complete = people.next.is_none();
                        if let Some(profile) = &self.online.profile {
                            let count = match self.online.social.active() {
                                Some(PeopleList::Following) => profile.following,
                                Some(PeopleList::Followers) => profile.followers,
                                _ => return,
                            };
                            if count.is_none_or(|n| n < loaded || (complete && n != loaded)) {
                                self.online.load_profile(ctx);
                            }
                        }
                    }
                    Err(message) => people.problem = Some(message),
                }
            }
            Reply::Person(request, result) => {
                if let Some(visit) = &mut self.online.social.visit
                    && visit.request == request
                {
                    visit.loading = false;
                    match result {
                        Ok(person) => {
                            visit.profile = Some(person);
                            visit.error = None;
                        }
                        Err(message) => visit.error = Some(message),
                    }
                }
            }
            Reply::Following(id, following, result) => {
                if !self.online.social.pending.remove(&id) {
                    return;
                }
                match result {
                    Ok(()) => {
                        if let Some(profile) = &mut self.online.profile {
                            adjust_count(&mut profile.following, following);
                        }
                        self.online.refresh_after_follow(&id, following, ctx);
                        self.notify(
                            if following {
                                "Now following on Medal."
                            } else {
                                "Unfollowed on Medal."
                            },
                            false,
                        );
                    }
                    Err(message) => self.notify(message, true),
                }
            }
            Reply::Tray(request, offset, result) => {
                let tray = &mut self.online.social.tray;
                if !tray.loading || tray.request != request {
                    return;
                }
                tray.loading = false;
                match result {
                    Ok(page) => {
                        tray.append(offset, page.items, page.next, |item| &item.user.id);
                        self.online.social.story_refresh = Some(Instant::now());
                    }
                    Err(message) => tray.problem = Some(message),
                }
            }
            Reply::Items(ticket, owner, name, result) => {
                if self.online.social.opening_story != Some(ticket) {
                    return;
                }
                self.online.social.opening_story = None;
                match result {
                    Ok(mut clips) if !clips.is_empty() => {
                        for clip in &mut clips {
                            if clip.username.is_empty() && clip.author_id == owner {
                                clip.username.clone_from(&name);
                            }
                        }
                        self.play_stories(clips, 0, ctx);
                        if self.online.story_run.is_some()
                            && let Some(item) = self
                                .online
                                .social
                                .tray
                                .items
                                .iter_mut()
                                .find(|item| item.user.id == owner)
                        {
                            item.viewed = true;
                        }
                    }
                    Ok(_) => {
                        self.notify(
                            "There are no playable clips in this story right now.",
                            false,
                        );
                        self.online.refresh_stories(ctx);
                    }
                    Err(message) => self.notify(message, true),
                }
            }
        }
    }
}
