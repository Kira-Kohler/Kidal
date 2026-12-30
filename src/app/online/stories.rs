use super::*;
use std::ops::Range;

pub(super) struct StoryRun {
    clips: Vec<RemoteClip>,
    current: usize,
}

impl StoryRun {
    fn new(clips: Vec<RemoteClip>, start: usize, deleted: &HashSet<String>) -> Option<Self> {
        let mut available = Vec::with_capacity(clips.len());
        let mut current = None;
        for (index, clip) in clips.into_iter().enumerate() {
            if deleted.contains(&clip.id)
                || !clip
                    .video_url
                    .as_deref()
                    .is_some_and(|url| library::validated_remote_media_url(url).is_ok())
            {
                continue;
            }
            if index >= start && current.is_none() {
                current = Some(available.len());
            }
            available.push(clip);
        }
        Some(Self {
            clips: available,
            current: current?,
        })
    }

    fn author_range(&self) -> Range<usize> {
        let current = &self.clips[self.current];
        let same_author = |clip: &RemoteClip| {
            if current.author_id.is_empty() {
                clip.author_id.is_empty()
                    && !current.username.is_empty()
                    && current.username.eq_ignore_ascii_case(&clip.username)
            } else {
                current.author_id == clip.author_id
            }
        };
        let mut group = self.current..self.current + 1;
        while group.start > 0 && same_author(&self.clips[group.start - 1]) {
            group.start -= 1;
        }
        while group.end < self.clips.len() && same_author(&self.clips[group.end]) {
            group.end += 1;
        }
        group
    }

    pub(super) fn adjacent(&self, deleted: &HashSet<String>) -> (bool, bool) {
        (
            self.neighbor(-1, deleted).is_some(),
            self.neighbor(1, deleted).is_some(),
        )
    }

    pub(super) fn update_like(&mut self, id: &str, liked: bool) {
        for clip in self.clips.iter_mut().filter(|clip| clip.id == id) {
            update_like(clip, liked);
        }
    }

    fn neighbor(&self, step: isize, deleted: &HashSet<String>) -> Option<usize> {
        if !matches!(step, -1 | 1) {
            return None;
        }
        let mut index = self.current;
        loop {
            index = index.checked_add_signed(step)?;
            let clip = self.clips.get(index)?;
            if !deleted.contains(&clip.id) {
                return Some(index);
            }
        }
    }

    pub(super) fn paint_progress(&self, ui: &egui::Ui, position: f64, duration: f64) {
        let area = ui.available_rect_before_wrap();
        let width = (area.width() - 44.0).min(760.0);
        if width <= 0.0 {
            return;
        }
        let group = self.author_range();
        let gap = (width / group.len() as f32 * 0.15).min(5.0);
        let stride = (width + gap) / group.len() as f32;
        let origin = area.center_top() + vec2(-width * 0.5, 5.0);
        for (slot, index) in group.enumerate() {
            let rect = Rect::from_min_size(
                origin + vec2(slot as f32 * stride, 0.0),
                vec2(stride - gap, 4.0),
            );
            let painter = ui.painter();
            painter.rect_filled(rect.expand(1.0), 3, Color32::from_black_alpha(140));
            painter.rect_filled(rect, 2, Color32::from_white_alpha(85));
            if index < self.current {
                painter.rect_filled(rect, 2, Color32::WHITE);
            } else if index == self.current && duration > 0.0 {
                let fraction = (position / duration).clamp(0.0, 1.0) as f32;
                let filled = Rect::from_min_size(rect.min, vec2(rect.width() * fraction, 4.0));
                painter.rect_filled(filled, 2, theme::accent());
            }
        }
    }
}

impl MedalApp {
    pub(super) fn play_stories(
        &mut self,
        clips: Vec<RemoteClip>,
        start: usize,
        ctx: &egui::Context,
    ) {
        if let Some(run) = StoryRun::new(clips, start, &self.online.deleted) {
            self.open_story(run, ctx);
        } else {
            self.notify("These stories are unavailable. Refresh to try again.", true);
        }
    }

    fn open_story(&mut self, run: StoryRun, ctx: &egui::Context) {
        self.play_online(run.clips[run.current].clone(), ctx);
        if self.online.playing.is_some() {
            self.online.story_run = Some(run);
        }
        ctx.request_repaint();
    }

    pub(super) fn step_story(&mut self, step: isize, ctx: &egui::Context) -> bool {
        let Some(mut run) = self.online.story_run.take() else {
            return false;
        };
        let Some(next) = run.neighbor(step, &self.online.deleted) else {
            self.online.story_run = Some(run);
            return false;
        };
        run.current = next;
        self.open_story(run, ctx);
        true
    }
}

pub(super) fn author_line(ui: &egui::Ui, rect: Rect, clip: &RemoteClip) -> bool {
    let name = if clip.username.is_empty() && !clip.author_id.is_empty() {
        "View profile".to_owned()
    } else if clip.username.is_empty() {
        "Medal".to_owned()
    } else {
        format!("@{}", clip.username)
    };
    let font = FontId::proportional(13.0);
    let width = ui
        .painter()
        .layout_no_wrap(name.clone(), font.clone(), TEXT)
        .size()
        .x
        .ceil()
        .min(rect.width());
    let author = Rect::from_min_size(rect.min, vec2(width, rect.height()));
    let mut clicked = false;
    let mut color = MUTED;
    if !clip.author_id.is_empty() {
        let response = ui
            .interact(author, ui.id().with(("author", &clip.id)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("View profile");
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, true, &name));
        color = if response.hovered() || response.has_focus() {
            TEXT
        } else {
            theme::accent()
        };
        clicked = response.clicked();
    }
    theme::clipped_text(ui.painter(), author, &name, font.clone(), color);
    if !clip.description.is_empty() && rect.width() - width > 24.0 {
        let description = Rect::from_min_max(author.right_top(), rect.max);
        let text = format!("  ·  {}", clip.description);
        theme::clipped_text(ui.painter(), description, &text, font, MUTED);
        ui.interact(
            description,
            ui.id().with(("description", &clip.id)),
            Sense::hover(),
        )
        .on_hover_text(crate::emoji::display_text(&clip.description).as_ref());
    }
    clicked
}
