use super::*;
use crate::medal_api::UserBadge;
use egui::{StrokeKind, Ui, pos2};

const GOLD: Color32 = Color32::from_rgb(255, 219, 144);

fn title(badge: &UserBadge) -> &str {
    match badge {
        UserBadge::KidalCreator => "Kidal Creator",
        UserBadge::Medal { name, .. } => name,
    }
}

fn creator_emblem(p: &egui::Painter, rect: Rect) {
    let at = |x, y| rect.min + vec2(x, y) * rect.size();
    let edge = [
        at(0.5, 0.01),
        at(0.94, 0.24),
        at(0.90, 0.74),
        at(0.5, 0.99),
        at(0.10, 0.74),
        at(0.06, 0.24),
    ];
    let violet = Color32::from_rgb(105, 66, 196);
    p.add(egui::Shape::convex_polygon(
        edge.to_vec(),
        violet,
        Stroke::NONE,
    ));
    p.add(egui::Shape::convex_polygon(
        vec![edge[0], edge[1], at(0.5, 0.39), edge[5]],
        Color32::from_rgb(172, 136, 255),
        Stroke::NONE,
    ));
    p.add(egui::Shape::convex_polygon(
        vec![edge[2], edge[3], edge[4], at(0.5, 0.62)],
        Color32::from_rgb(69, 40, 139),
        Stroke::NONE,
    ));
    p.add(egui::Shape::closed_line(
        edge.to_vec(),
        Stroke::new(rect.width() * 0.067, GOLD),
    ));
    theme::kidal_mark(p, rect.shrink(rect.width() * 0.12), Color32::WHITE, violet);
}

impl Online {
    fn badge_icon(&mut self, ui: &Ui, badge: &UserBadge, rect: Rect) {
        let p = ui.painter();
        match badge {
            UserBadge::KidalCreator => creator_emblem(p, rect.shrink(0.7)),
            UserBadge::Medal { icon, name, .. } => {
                if let Some(texture) = icon
                    .as_ref()
                    .and_then(|url| self.image_texture(ui.ctx(), url))
                {
                    let size = texture.size_vec2();
                    let scale = (rect.width() / size.x).min(rect.height() / size.y);
                    egui::Image::new(texture)
                        .paint_at(ui, Rect::from_center_size(rect.center(), size * scale));
                } else {
                    p.circle_filled(rect.center(), rect.width() * 0.45, theme::accent());
                    p.text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        name.chars().next().unwrap_or('M'),
                        theme::bold(rect.width() * 0.62),
                        BG,
                    );
                }
            }
        }
    }

    fn badge_tip(&mut self, ui: &Ui, rect: Rect, badges: &[UserBadge]) {
        if ui.rect_contains_pointer(rect) {
            let id = ui
                .id()
                .with(("badges", rect.min.x.to_bits(), rect.min.y.to_bits()));
            ui.interact(rect, id, Sense::hover()).on_hover_ui(|ui| {
                ui.set_max_width(285.0);
                for badge in badges {
                    ui.horizontal(|ui| {
                        let (icon, _) = ui.allocate_exact_size(Vec2::splat(22.), Sense::hover());
                        self.badge_icon(ui, badge, icon);
                        ui.strong(title(badge));
                    });
                    match badge {
                        UserBadge::KidalCreator => {
                            ui.small("Creator of Kidal");
                        }
                        UserBadge::Medal { description, .. } if !description.is_empty() => {
                            ui.small(description);
                        }
                        _ => {
                            ui.small("Medal badge");
                        }
                    }
                }
            });
        }
    }

    pub(super) fn profile_badges(&mut self, ui: &mut Ui, badges: &[UserBadge]) {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
        let mut x = row.left();
        for (i, badge) in badges.iter().enumerate() {
            let remaining = badges.len() - i;
            let available = row.right() - x;
            if remaining > 1 && available < 74.0 {
                let more = Rect::from_min_size(pos2(x, row.top()), vec2(available, 28.0));
                ui.painter().text(
                    more.center(),
                    Align2::CENTER_CENTER,
                    format!("+{remaining}"),
                    theme::bold(13.0),
                    TEXT,
                );
                self.badge_tip(ui, more, &badges[i..]);
                break;
            }
            let creator = matches!(badge, UserBadge::KidalCreator);
            let (fill, edge, ink) = if creator {
                (
                    Color32::from_rgb(55, 39, 85),
                    GOLD.gamma_multiply(0.7),
                    GOLD,
                )
            } else {
                (
                    Color32::from_black_alpha(68),
                    Color32::from_white_alpha(43),
                    TEXT,
                )
            };
            let text = ui
                .painter()
                .layout_no_wrap(title(badge).to_owned(), theme::bold(13.0), ink);
            let width = text.size().x + 42.0;
            let label = width + if remaining > 1 { 44.0 } else { 0.0 } <= available;
            let chip = Rect::from_min_size(
                pos2(x, row.top()),
                vec2(if label { width } else { 28.0 }, 28.0),
            );
            let p = ui.painter();
            p.rect(
                chip,
                14,
                fill,
                Stroke::new(1.0_f32, edge),
                StrokeKind::Inside,
            );
            self.badge_icon(
                ui,
                badge,
                Rect::from_center_size(chip.left_center() + vec2(15., 0.), Vec2::splat(21.)),
            );
            if label {
                p.galley(
                    chip.left_center() + vec2(30., -text.size().y / 2.),
                    text,
                    ink,
                );
            }
            self.badge_tip(ui, chip, std::slice::from_ref(badge));
            x = chip.right() + 6.0;
        }
    }

    pub(super) fn badged_name(
        &mut self,
        ui: &Ui,
        rect: Rect,
        name: &str,
        font: FontId,
        color: Color32,
        badges: &[UserBadge],
    ) {
        let size = (font.size + 2.0).min(rect.height()).min(20.);
        let count = badges
            .len()
            .min(3)
            .min(((rect.width() - 62.) / (size + 4.)) as usize);
        if count == 0 {
            theme::clipped_text(ui.painter(), rect, name, font, color);
            return;
        }
        let mut job = egui::text::LayoutJob::simple_singleline(
            crate::emoji::display_text(name).into_owned(),
            font,
            color,
        );
        job.wrap.max_width = rect.width() - 4.0 - count as f32 * (size + 4.);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let text = ui.painter().layout_job(job);
        let start = rect.left() + text.size().x + 7.;
        ui.painter().galley(
            rect.left_center() - vec2(0., text.size().y / 2.),
            text,
            color,
        );
        for (i, badge) in badges.iter().take(count).enumerate() {
            let center = pos2(start + i as f32 * (size + 4.) + size / 2., rect.center().y);
            self.badge_icon(ui, badge, Rect::from_center_size(center, Vec2::splat(size)));
        }
        self.badge_tip(
            ui,
            Rect::from_min_max(
                pos2(start, rect.top()),
                pos2(start + count as f32 * (size + 4.), rect.bottom()),
            ),
            badges,
        );
    }
}
