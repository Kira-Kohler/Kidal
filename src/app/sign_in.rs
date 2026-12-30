use super::*;
use egui::{Align2, CornerRadius, StrokeKind, Ui, UiBuilder, pos2, vec2};
use zeroize::Zeroize;

const CORNER: u8 = 22;
const SIGN_UP: &str = "https://medal.tv/signup";
const RECOVER: &str = "https://medal.tv/forgot";

fn row(ui: &mut Ui, height: f32) -> Rect {
    ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover())
        .0
}

fn heading(ui: &mut Ui, text: &str) {
    let rect = row(ui, 42.0);
    ui.painter().text(
        rect.left_center(),
        Align2::LEFT_CENTER,
        text,
        theme::bold(32.0),
        TEXT,
    );
}

fn field(
    ui: &mut Ui,
    value: &mut String,
    icon: Icon,
    visible: Option<&mut bool>,
) -> egui::Response {
    let rect = row(ui, 44.0);
    ui.painter().rect_filled(rect, 9, BG);
    let masked = icon == Icon::Lock && !visible.as_deref().copied().unwrap_or(false);
    let mut edit = rect;
    if visible.is_some() {
        edit.max.x -= 42.0;
    }
    let response = ui.place(
        edit,
        egui::TextEdit::singleline(value)
            .password(masked)
            .vertical_align(Align::Center)
            .font(FontId::proportional(16.0))
            .frame(false)
            .margin(egui::Margin {
                left: 40,
                right: if visible.is_some() { 2 } else { 12 },
                top: 0,
                bottom: 0,
            })
            .desired_width(edit.width()),
    );
    let focused = response.has_focus();
    let color = if focused {
        theme::accent()
    } else if response.hovered() {
        MUTED
    } else {
        LINE
    };
    ui.painter().rect_stroke(
        rect,
        9,
        Stroke::new(if focused { 1.5_f32 } else { 1.0_f32 }, color),
        StrokeKind::Inside,
    );
    theme::icon(
        ui.painter(),
        icon,
        Rect::from_center_size(rect.left_center() + vec2(21.0, 0.0), Vec2::splat(16.0)),
        if focused { color } else { MUTED },
    );
    if let Some(shown) = visible {
        let eye = Rect::from_center_size(rect.right_center() - vec2(23.0, 0.0), Vec2::splat(36.0));
        let toggle = ui.interact(eye, response.id.with("visibility"), Sense::click());
        let label = if *shown {
            "Hide password"
        } else {
            "Show password"
        };
        toggle.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), *shown, label)
        });
        let ink = if toggle.hovered() || toggle.has_focus() || *shown {
            theme::accent()
        } else {
            MUTED
        };
        theme::icon(ui.painter(), Icon::View, eye.shrink(9.0), ink);
        if *shown {
            ui.painter().line_segment(
                [eye.center() - vec2(8.0, 8.0), eye.center() + vec2(8.0, 8.0)],
                Stroke::new(1.6_f32, ink),
            );
        }
        if toggle
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(label)
            .clicked()
        {
            *shown = !*shown;
        }
    }
    response
}

fn submit(ui: &mut Ui, label: &str) -> bool {
    let accent = theme::accent();
    let button = egui::Button::new(
        RichText::new(label)
            .font(theme::bold(16.0))
            .color(theme::contrast(accent)),
    )
    .fill(accent)
    .corner_radius(10)
    .stroke(Stroke::NONE);
    let response = ui.add_sized(vec2(ui.available_width(), 46.0), button);
    if response.hovered() || response.has_focus() {
        ui.painter().rect_stroke(
            response.rect,
            10,
            Stroke::new(1.5_f32, TEXT),
            StrokeKind::Inside,
        );
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

fn divider(ui: &mut Ui, height: f32) {
    let rect = row(ui, height);
    let center = rect.center();
    let gap = vec2(24.0, 0.0);
    for ends in [
        [rect.left_center(), center - gap],
        [center + gap, rect.right_center()],
    ] {
        ui.painter().line_segment(ends, Stroke::new(1.0_f32, LINE));
    }
    ui.painter().text(
        center,
        Align2::CENTER_CENTER,
        "or",
        FontId::proportional(14.0),
        MUTED,
    );
}

fn create_account(ui: &mut Ui) {
    let rect = row(ui, 22.0);
    let prompt =
        ui.painter()
            .layout_no_wrap("New to Medal?".into(), FontId::proportional(14.0), MUTED);
    let link = RichText::new("Create an account")
        .font(theme::bold(14.0))
        .color(theme::accent());
    let width = ui
        .painter()
        .layout_no_wrap("Create an account".into(), theme::bold(14.0), TEXT)
        .size()
        .x;
    let start = rect.center().x - (prompt.size().x + 5.0 + width) / 2.0;
    let x = start + prompt.size().x + 5.0;
    ui.painter().galley(
        pos2(start, rect.center().y - prompt.size().y / 2.0),
        prompt,
        MUTED,
    );
    ui.place(
        Rect::from_min_size(pos2(x, rect.top()), vec2(width + 2.0, rect.height())),
        egui::Hyperlink::from_label_and_url(link, SIGN_UP),
    );
}

impl MedalApp {
    pub(super) fn recorder_login(&mut self, ui: &mut Ui) {
        if self.oauth.active() {
            if self.oauth.panel(ui) {
                self.oauth.close();
                self.auth.cancel_external_login();
            }
            return;
        }
        let area = ui.available_rect_before_wrap();
        let wide = area.width() >= 760.0;
        let height = area
            .height()
            .clamp(506.0, 690.0)
            .min((area.width() / 1.5).max(540.0));
        let width = area
            .width()
            .min(if wide { height * 1.83 } else { 520.0 })
            .min(1216.0);
        let top = area.top() + ((area.height() - height) / 2.0).max(0.0);
        let card = Rect::from_min_size(
            pos2(area.center().x - width / 2.0, top),
            vec2(width, height),
        );
        ui.advance_cursor_after_rect(card);
        let shadow = egui::epaint::Shadow {
            offset: [0, 14],
            blur: 46,
            spread: 0,
            color: Color32::from_black_alpha(72),
        };
        ui.painter().add(shadow.as_shape(card, CORNER));
        ui.painter()
            .rect_filled(card, CORNER, Color32::from_rgb(24, 35, 54));
        let mut panel = card;
        if wide {
            let mut art = card;
            art.max.x = art.min.x + (height * 0.83).min(width - 420.0).round();
            self.sign_in_art(ui, art);
            panel.min.x = art.right();
        }
        ui.painter().rect_stroke(
            card,
            CORNER,
            Stroke::new(1.0_f32, Color32::from_white_alpha(36)),
            StrokeKind::Inside,
        );
        let room = ((height - 506.0) / 184.0).clamp(0.0, 1.0);
        let form_width = (panel.width() - 54.0).min(406.0 + room * 62.0);
        let form_height = if self.auth.user.is_some() {
            215.0
        } else if self.auth.mfa_required {
            305.0
        } else {
            472.0 + 74.0 * room
        };
        let content = Rect::from_center_size(panel.center(), vec2(form_width, form_height));
        let mut form = ui.new_child(
            UiBuilder::new()
                .id_salt("medal-sign-in")
                .max_rect(content)
                .layout(Layout::top_down(Align::Min)),
        );
        form.spacing_mut().item_spacing.y = 0.0;
        form.spacing_mut().interact_size.y = 18.0;
        if let Some(user) = &self.auth.user {
            heading(&mut form, "Connected to Medal");
            form.add_space(8.0);
            form.label(RichText::new(&user.username).size(18.0).color(MUTED));
            form.add_space(24.0);
            if submit(&mut form, "Continue to settings") {
                self.import_setup_settings();
            }
            form.add_space(12.0);
            form.vertical_centered(|ui| {
                if ui
                    .add_enabled(!self.share.is_uploading(), egui::Link::new("Sign out"))
                    .clicked()
                {
                    self.auth.logout();
                }
            });
            return;
        }
        if self.auth.mfa_required {
            self.verification_form(&mut form);
        } else {
            form.add_enabled_ui(!self.auth.is_busy(), |ui| self.credentials_form(ui, room));
        }
        form.add_space(15.0 + room * 13.0);
        if self.auth.is_busy() {
            let message = match self.auth.external_provider().and_then(oauth::provider_name) {
                Some(name) => format!("Connecting through {name}…"),
                None => "Connecting to Medal…".to_owned(),
            };
            form.vertical_centered(|ui| {
                ui.label(RichText::new(message).color(MUTED));
            });
        } else if self.setup.is_active() {
            form.vertical_centered(|ui| {
                if ui
                    .link(
                        RichText::new("Continue without Medal")
                            .font(theme::bold(15.0))
                            .color(TEXT),
                    )
                    .clicked()
                {
                    self.import_setup_settings();
                }
            });
        } else {
            let rect = row(&mut form, 20.0);
            let label = form.painter().layout_no_wrap(
                "Windows encrypts your session on this PC.".into(),
                FontId::proportional(13.0),
                MUTED,
            );
            let origin = rect.center() - vec2(label.size().x / 2.0 - 10.0, 0.0);
            theme::icon(
                form.painter(),
                Icon::Shield,
                Rect::from_center_size(origin - vec2(14.0, 0.0), Vec2::splat(14.0)),
                MUTED,
            );
            form.painter()
                .galley(origin - vec2(0.0, label.size().y / 2.0), label, MUTED);
        }
    }

    fn sign_in_art(&self, ui: &Ui, rect: Rect) {
        let image = theme::texture(ui, "kidal.sign_in.art", || {
            let image = image::load_from_memory(include_bytes!("../../assets/SignIn.png"))
                .expect("Invalid embedded sign-in artwork")
                .into_rgba8();
            egui::ColorImage::from_rgba_unmultiplied(
                [image.width() as usize, image.height() as usize],
                image.as_raw(),
            )
        });
        let scale = (rect.size() / image.size_vec2()).max_elem();
        let uv_size = rect.size() / (image.size_vec2() * scale);
        let uv = Rect::from_min_size((Vec2::splat(1.0) - uv_size).to_pos2() * 0.5, uv_size);
        let corners = CornerRadius {
            nw: CORNER,
            sw: CORNER,
            ..Default::default()
        };
        egui::Image::new(&image)
            .uv(uv)
            .corner_radius(corners)
            .paint_at(ui, rect);
        let (title, description) = if self.setup.is_active() {
            (
                "Welcome to Kidal",
                "Connect your Medal account or get started with the clips on this PC.",
            )
        } else if self.page == Page::Feed {
            (
                "Medal Community",
                "Follow your favorite games and discover what other players are clipping.",
            )
        } else if self.page == Page::Library {
            (
                "Your Medal library",
                "Access clips saved to your Medal account alongside your local recordings.",
            )
        } else {
            (
                "Your best plays",
                "Manage your Medal profile, organize your clips into albums and share highlights with friends.",
            )
        };
        let margin = (rect.width() * 0.077).round();
        let p = ui.painter();
        let caption = p.layout(
            description.into(),
            FontId::proportional(if rect.width() < 410.0 { 14.0 } else { 16.0 }),
            TEXT,
            rect.width() - margin * 2.0,
        );
        let origin = rect.left_bottom() + vec2(margin, -margin - caption.size().y);
        p.galley(origin, caption, TEXT);
        p.text(
            origin - vec2(0.0, 8.0),
            Align2::LEFT_BOTTOM,
            title,
            theme::display((rect.width() * 0.11).min(62.0)),
            Color32::WHITE,
        );
        if self.setup.is_active() {
            let origin = rect.left_top() + vec2(margin, 36.0);
            p.rect_filled(
                Rect::from_min_size(origin - vec2(12.0, 15.0), vec2(146.0, 30.0)),
                15,
                BG.gamma_multiply(0.82),
            );
            self.setup.progress(ui, origin);
        }
    }

    fn credentials_form(&mut self, ui: &mut Ui, room: f32) {
        heading(ui, "Sign in to Medal");
        ui.add_space(16.0 + room * 12.0);
        if let Some(provider) = oauth::provider_grid(ui) {
            self.password.zeroize();
            self.password_visible = false;
            self.auth.login_external(provider);
        }
        divider(ui, 40.0 + room * 16.0);
        ui.label(RichText::new("Username or email").font(theme::bold(14.0)));
        ui.add_space(6.0);
        let login = field(ui, &mut self.identifier, Icon::User, None);
        ui.add_space(12.0 + room * 8.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Password").font(theme::bold(14.0)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.hyperlink_to(
                    RichText::new("Forgot password?")
                        .size(14.0)
                        .color(theme::accent()),
                    RECOVER,
                );
            });
        });
        ui.add_space(6.0);
        let password = field(
            ui,
            &mut self.password,
            Icon::Lock,
            Some(&mut self.password_visible),
        );
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        if login.lost_focus() && enter {
            password.request_focus();
        }
        ui.add_space(10.0 + room * 12.0);
        let clicked = submit(ui, "Sign in");
        if !self.auth.is_busy() && (clicked || password.lost_focus() && enter) {
            self.password_visible = false;
            self.auth
                .login(self.identifier.clone(), std::mem::take(&mut self.password));
        }
        ui.add_space(14.0 + room * 12.0);
        create_account(ui);
    }

    fn verification_form(&mut self, ui: &mut Ui) {
        heading(ui, "Verify your account");
        ui.add_space(12.0);
        if self.mfa_supported {
            let recovery = self.mfa_recovery;
            ui.label(
                RichText::new(if recovery {
                    "Enter a recovery code."
                } else {
                    "Enter the code from your authenticator app."
                })
                .color(MUTED),
            );
            ui.add_space(16.0);
            let code = field(ui, &mut self.mfa_code, Icon::Lock, None);
            ui.add_space(14.0);
            if ui
                .checkbox(&mut self.mfa_recovery, "Use a recovery code")
                .changed()
            {
                self.mfa_code.zeroize();
                code.request_focus();
            }
            ui.add_space(18.0);
            let enter = code.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let clicked = ui
                .add_enabled_ui(!self.auth.is_busy(), |ui| submit(ui, "Verify"))
                .inner;
            if !self.auth.is_busy() && (clicked || enter) {
                self.auth
                    .verify_mfa(std::mem::take(&mut self.mfa_code), self.mfa_recovery);
            }
        } else {
            ui.label("Kidal supports authenticator and recovery codes. Check your verification options on Medal.");
        }
        ui.add_space(14.0);
        if ui.link("Back to sign-in").clicked() {
            self.mfa_code.zeroize();
            self.mfa_recovery = false;
            self.auth.logout();
        }
    }
}
