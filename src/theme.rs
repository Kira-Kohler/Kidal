use eframe::egui::{
    self, Align2, Color32, FontFamily, FontId, Rect, RichText, Stroke, Vec2, pos2, vec2,
};

pub const BG: Color32 = Color32::from_rgb(16, 22, 35);
pub const SIDEBAR: Color32 = Color32::from_rgb(22, 34, 54);
pub const PANEL: Color32 = Color32::from_rgb(34, 49, 73);
pub const HOVER: Color32 = Color32::from_rgb(47, 67, 96);
pub const LINE: Color32 = Color32::from_rgb(65, 84, 113);
pub const TEXT: Color32 = Color32::from_rgb(243, 246, 251);
pub const MUTED: Color32 = Color32::from_rgb(184, 198, 217);
pub const GREEN: Color32 = Color32::from_rgb(101, 237, 188);
pub const RED: Color32 = Color32::from_rgb(255, 137, 149);
const GOLD: Color32 = Color32::from_rgb(255, 204, 61);

static ACCENT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0xFFCC3D);

pub fn accent() -> Color32 {
    let value = ACCENT.load(std::sync::atomic::Ordering::Relaxed);
    Color32::from_rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

pub fn set_accent(ctx: &egui::Context, rgb: [u8; 3]) {
    let mut color = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
    while luminance(color) < 0.30 {
        color = color.lerp_to_gamma(Color32::WHITE, 0.08);
    }
    let [r, g, b, _] = color.to_array();
    ACCENT.store(
        (r as u32) << 16 | (g as u32) << 8 | b as u32,
        std::sync::atomic::Ordering::Relaxed,
    );
    ctx.style_mut(|style| {
        let v = &mut style.visuals;
        v.selection.bg_fill = SIDEBAR.lerp_to_gamma(accent(), 0.19);
        v.selection.stroke = Stroke::new(1.0_f32, accent());
        v.widgets.active.bg_stroke = v.selection.stroke;
        v.widgets.active.bg_fill = HOVER;
        v.widgets.active.weak_bg_fill = HOVER;
        v.widgets.active.fg_stroke = Stroke::new(1.5_f32, TEXT);
        v.text_cursor.stroke = Stroke::new(1.5_f32, accent());
        v.hyperlink_color = accent();
    });
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("Semibold".into()))
}

pub fn display(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("Display".into()))
}

pub fn setup(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let directory =
        std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:/Windows".into()))
            .join("Fonts");
    for (name, family, file) in [
        ("Segoe", FontFamily::Proportional, "segoeui.ttf"),
        (
            "Semibold",
            FontFamily::Name("Semibold".into()),
            "seguisb.ttf",
        ),
        (
            "Wordmark",
            FontFamily::Name("Wordmark".into()),
            "segoeuiz.ttf",
        ),
        ("Icons", FontFamily::Name("Icons".into()), "segmdl2.ttf"),
    ] {
        let mut fallback = fonts.families[&FontFamily::Proportional].clone();
        if let Ok(bytes) = std::fs::read(directory.join(file)) {
            fonts
                .font_data
                .insert(name.into(), egui::FontData::from_owned(bytes).into());
            fallback.insert(0, name.into());
        }
        fonts.families.insert(family, fallback);
    }
    fonts.font_data.insert(
        "Display".into(),
        egui::FontData::from_static(include_bytes!("../assets/Display.ttf")).into(),
    );
    let mut display_fonts = fonts.families[&FontFamily::Proportional].clone();
    display_fonts.insert(0, "Display".into());
    fonts
        .families
        .insert(FontFamily::Name("Display".into()), display_fonts);
    crate::emoji::install_fonts(&mut fonts, &directory);
    ctx.set_fonts(fonts);
    ctx.style_mut(|style| {
        let v = &mut style.visuals;
        *v = egui::Visuals::dark();
        v.panel_fill = BG;
        v.window_fill = PANEL;
        v.extreme_bg_color = BG;
        v.faint_bg_color = PANEL;
        v.override_text_color = Some(TEXT);
        v.widgets.inactive.bg_fill = LINE;
        v.widgets.inactive.weak_bg_fill = PANEL;
        v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, LINE);
        v.widgets.hovered.bg_fill = LINE;
        v.widgets.hovered.weak_bg_fill = HOVER;
        v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, LINE.lerp_to_gamma(MUTED, 0.45));
        v.widgets.open.bg_fill = HOVER;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE);
        v.window_corner_radius = 18.into();
        v.menu_corner_radius = 12.into();
        v.window_stroke = Stroke::new(1.0_f32, LINE);
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.2_f32, MUTED);
        v.widgets.inactive.fg_stroke = Stroke::new(1.3_f32, TEXT);
        v.widgets.hovered.fg_stroke = Stroke::new(1.4_f32, TEXT);
        v.widgets.hovered.expansion = 0.0;
        v.widgets.active.expansion = 0.0;
        v.slider_trailing_fill = true;
        v.button_frame = true;
        v.handle_shape = egui::style::HandleShape::Circle;
        v.widgets.inactive.corner_radius = 11.into();
        v.widgets.hovered.corner_radius = 11.into();
        v.widgets.active.corner_radius = 11.into();
        v.widgets.open.corner_radius = 11.into();
        style.spacing.item_spacing = Vec2::new(10.0, 9.0);
        style.spacing.button_padding = Vec2::new(12.0, 6.0);
        style.spacing.window_margin = 18.into();
        style.spacing.menu_margin = 6.into();
        style.spacing.combo_width = 145.0;
        style.spacing.slider_width = 155.0;
        style.spacing.scroll.bar_width = 6.0;
        style.spacing.interact_size = Vec2::new(32.0, 34.0);
        style.spacing.tooltip_width = 330.0;
        style.interaction.selectable_labels = false;
        style
            .text_styles
            .insert(egui::TextStyle::Body, FontId::proportional(14.0));
        style
            .text_styles
            .insert(egui::TextStyle::Button, bold(14.0));
        style
            .text_styles
            .insert(egui::TextStyle::Heading, display(42.0));
        style
            .text_styles
            .insert(egui::TextStyle::Small, FontId::proportional(12.0));
    });
}

pub fn texture(
    ui: &egui::Ui,
    name: &'static str,
    image: impl FnOnce() -> egui::ColorImage,
) -> egui::TextureHandle {
    let id = egui::Id::new(name);
    if let Some(texture) = ui.data(|data| data.get_temp::<egui::TextureHandle>(id)) {
        return texture;
    }
    let texture = ui
        .ctx()
        .load_texture(name, image(), egui::TextureOptions::LINEAR);
    ui.data_mut(|data| data.insert_temp(id, texture.clone()));
    texture
}

fn gradient(shade: impl Fn(f32, f32) -> Color32) -> egui::ColorImage {
    let mut image = egui::ColorImage::filled([128, 64], Color32::TRANSPARENT);
    for (index, pixel) in image.pixels.iter_mut().enumerate() {
        *pixel = shade((index % 128) as f32 / 127.0, (index / 128) as f32 / 63.0);
    }
    image
}

pub fn backdrop(ui: &egui::Ui) {
    let background = texture(ui, "kidal.backdrop", || {
        gradient(|x, y| {
            let distance = vec2((x - 0.72) / 0.92, (y - 0.02) / 1.08).length();
            Color32::from_rgb(38, 55, 82).lerp_to_gamma(BG, distance.min(1.0))
        })
    });
    egui::Image::new(&background).paint_at(ui, ui.max_rect());
}

pub fn chrome(ui: &egui::Ui, top: bool) {
    let bar = texture(ui, "kidal.chrome", || {
        gradient(|_, y| {
            Color32::from_rgb(33, 45, 64).lerp_to_gamma(Color32::from_rgb(19, 27, 42), y)
        })
    });
    let rect = ui.max_rect();
    egui::Image::new(&bar).paint_at(ui, rect);
    ui.painter().hline(
        rect.x_range(),
        if top {
            rect.bottom() - 0.5
        } else {
            rect.top() + 0.5
        },
        Stroke::new(1.0_f32, LINE),
    );
}

pub fn banner(ui: &egui::Ui, rect: Rect) {
    let light = texture(ui, "kidal.timeline", || {
        gradient(|x, y| {
            let d = vec2((x - 0.755) * 2.8, (y - 0.30) * 0.83).length();
            let base = Color32::from_rgb(25, 40, 67).lerp_to_gamma(SIDEBAR, y);
            base.lerp_to_gamma(Color32::from_rgb(52, 94, 151), (1.0 - d).max(0.0))
        })
    });
    let inset = rect.left() > ui.ctx().content_rect().left() + 1.0;
    let radius = if inset { 18 } else { 0 };
    egui::Image::new(&light)
        .corner_radius(radius)
        .paint_at(ui, rect);
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let center = rect.min + rect.size() * vec2(0.76, 0.5);
    let height = rect.height();
    let unit = height.min(rect.width() * 0.165);
    let axis = |x: f32, y: f32| center + vec2(x - y * 0.38, y) * unit;
    for (x, width, opacity) in [
        (-1.3, 0.06, 10),
        (-1.19, 0.44, 13),
        (-0.66, 0.24, 9),
        (0.32, 0.66, 12),
        (1.05, 0.09, 17),
    ] {
        p.add(egui::Shape::convex_polygon(
            vec![
                axis(x, -0.5),
                axis(x + width, -0.5),
                axis(x + width, 0.5),
                axis(x, 0.5),
            ],
            Color32::from_white_alpha(opacity),
            Stroke::NONE,
        ));
    }
    let start = rect.left() + rect.width() * 0.37;
    let end = rect.right() - 12.0;
    let bars = ((end - start) / 5.0) as usize;
    for i in 0..bars {
        let x = start + i as f32 * 5.0;
        let t = (x - center.x) / unit;
        let fade = ((x - start) / (rect.width() * 0.16)).min(1.0)
            * ((end - x) / 64.0).min(1.0)
            * ((t.abs() - 0.36) * 5.0).clamp(0.0, 1.0);
        if fade <= 0.0 {
            continue;
        }
        let level = (t * 6.0).sin().abs() * 0.52 + (t * 11.0).cos().abs() * 0.48;
        let wave = 1.0 + unit * 0.19 * level.powi(2) * (0.7 + 0.3 * (i as f32 * 27.1).sin());
        let color = Color32::from_rgb(151, 204, 255).gamma_multiply(fade * 0.48);
        p.vline(
            x,
            center.y - wave..=center.y + wave,
            Stroke::new(2.0_f32, color),
        );
        if i % 2 == 0 {
            let y = rect.bottom() - 13.0;
            let tick = if i % 10 == 0 { 9.0 } else { 4.0 };
            p.vline(
                x,
                y - tick..=y,
                Stroke::new(1.0_f32, color.gamma_multiply(0.55)),
            );
        }
    }
    let point = |[x, y]: [f32; 2]| center + vec2(x - 0.5 - (y - 0.5) * 0.17, y - 0.5) * unit * 1.17;
    for stroke in K_STROKES {
        p.add(egui::Shape::convex_polygon(
            stroke.map(point).to_vec(),
            Color32::from_rgba_unmultiplied(169, 210, 255, 56),
            Stroke::new(1.0_f32, Color32::from_white_alpha(66)),
        ));
    }
    p.add(egui::Shape::convex_polygon(
        PLAY_CUTOUT.map(point).to_vec(),
        accent(),
        Stroke::NONE,
    ));
    if inset {
        p.rect_stroke(
            rect,
            radius,
            Stroke::new(1.0_f32, LINE),
            egui::StrokeKind::Inside,
        );
    } else {
        p.hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            Stroke::new(1.0_f32, LINE),
        );
    }
}

pub fn glass(ui: &egui::Ui, rect: Rect, radius: u8, primary: bool, hot: bool) {
    let enabled = ui.is_enabled();
    let active = primary && enabled;
    let shine = texture(ui, "kidal.glass", || {
        gradient(|x, y| {
            let light = (1.0 - vec2((x - 0.5) * 2.5, (y + 0.12) * 1.2).length()).max(0.0);
            Color32::from_white_alpha((light * 42.0 + (1.0 - y).powi(2) * 27.0) as u8)
        })
    });
    let base = if active {
        if accent() == GOLD {
            Color32::from_rgb(255, 183, 99)
        } else {
            accent()
        }
    } else {
        Color32::from_rgba_unmultiplied(119, 153, 213, 45)
    };
    let hot = hot && enabled;
    let p = ui.painter();
    p.rect_filled(rect, radius, base);
    let cursor = ui
        .input(|i| i.pointer.hover_pos())
        .filter(|pt| hot && rect.contains(*pt));
    let center = cursor.map_or(0.23, |pt| (pt.x - rect.left()) / rect.width());
    let u = (1.0 - center) * 0.5;
    let uv = Rect::from_min_size(pos2(u, 0.0), vec2(0.5, 1.0));
    egui::Image::new(&shine)
        .corner_radius(radius)
        .uv(uv)
        .paint_at(ui, rect);
    if hot {
        p.rect_filled(rect, radius, Color32::from_white_alpha(26));
    }
    let rim = if hot {
        TEXT
    } else if active {
        base.lerp_to_gamma(Color32::WHITE, 0.55)
    } else {
        Color32::from_white_alpha(63)
    };
    p.rect_stroke(
        rect,
        radius,
        Stroke::new(if hot { 1.5_f32 } else { 1.0_f32 }, rim),
        egui::StrokeKind::Inside,
    );
}

fn luminance(color: Color32) -> f32 {
    let channel = |x: u8| {
        let v = f32::from(x) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(color.r()) + 0.7152 * channel(color.g()) + 0.0722 * channel(color.b())
}

pub fn contrast(color: Color32) -> Color32 {
    if luminance(color) > 0.18 { BG } else { TEXT }
}

pub fn tab(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let width = ui
        .painter()
        .layout_no_wrap(label.to_owned(), bold(14.0), TEXT)
        .size()
        .x
        + 20.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 36.0), egui::Sense::click());
    let hot = response.hovered() || response.has_focus();
    if active || hot {
        glass(ui, rect, 12, active, hot);
    }
    let color = if active {
        contrast(accent())
    } else if hot {
        TEXT
    } else {
        MUTED
    };
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        bold(14.0),
        color,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn tabs<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    title: &str,
    selected: &mut T,
    choices: &[(T, &str)],
) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).font(display(45.0)));
        ui.add_space(16.0);
        ui.spacing_mut().item_spacing.x = 6.0;
        for &(value, label) in choices {
            if tab(ui, label, *selected == value).clicked() {
                *selected = value;
            }
        }
    });
    ui.add_space(8.0);
}

pub fn search(ui: &mut egui::Ui, query: &mut String, hint: &str, width: f32) -> bool {
    search_field(ui, query, hint, width, false)
}

pub fn search_field(
    ui: &mut egui::Ui,
    query: &mut String,
    hint: &str,
    width: f32,
    focus: bool,
) -> bool {
    let width = width.max(100.0);
    let mut changed = false;
    ui.allocate_ui_with_layout(
        Vec2::new(width, 34.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.set_min_size(Vec2::new(width, 34.0));
            let rect = ui.max_rect();
            ui.painter().rect_filled(rect, 12, BG.gamma_multiply(0.78));
            ui.painter().rect_stroke(
                rect,
                12,
                Stroke::new(1.0_f32, LINE),
                egui::StrokeKind::Inside,
            );
            icon(
                ui.painter(),
                Icon::Search,
                Rect::from_center_size(
                    rect.left_center() + Vec2::new(18.0, 0.0),
                    Vec2::splat(15.0),
                ),
                MUTED,
            );
            ui.add_space(34.0);
            let shortcut = query.is_empty() && width >= 240.0;
            let reserved = if shortcut { 88.0 } else { 64.0 };
            let input = ui.add(
                egui::TextEdit::singleline(query)
                    .hint_text(RichText::new(hint).color(MUTED))
                    .margin(Vec2::new(0.0, 5.0))
                    .frame(false)
                    .desired_width((width - reserved).max(36.0)),
            );
            if focus || ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
                input.request_focus();
            }
            if input.has_focus() {
                ui.painter().rect_stroke(
                    rect,
                    12,
                    Stroke::new(1.5_f32, accent()),
                    egui::StrokeKind::Inside,
                );
            }
            changed = input.changed();
            if !query.is_empty() {
                if icon_button(ui, Icon::Close, "Clear search", 26.0, MUTED).clicked()
                    || (input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)))
                {
                    query.clear();
                    changed = true;
                }
            } else if shortcut && !input.has_focus() {
                ui.painter().text(
                    rect.right_center() - Vec2::new(11.0, 0.0),
                    Align2::RIGHT_CENTER,
                    "Ctrl+F",
                    bold(11.5),
                    MUTED,
                );
            }
        },
    );
    changed
}

pub fn primary(ui: &mut egui::Ui, text: &str) -> egui::Response {
    button(ui, None, text, true)
}

pub fn secondary(ui: &mut egui::Ui, text: &str) -> egui::Response {
    button(ui, None, text, false)
}

pub fn surface() -> egui::Frame {
    egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(35, 50, 74, 194))
        .stroke(Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(193, 214, 247, 48),
        ))
        .corner_radius(18)
        .inner_margin(20)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Library = 0xe8b2,
    Cloud = 0xe753,
    Community = 0xe716,
    Chat = 0xe8bd,
    Send = 0xe724,
    Heart = 0xeb51,
    HeartFilled = 0xeb52,
    Star = 0xe734,
    Starred = 0xe735,
    Capture = 0xe714,
    User = 0xe77b,
    Edit = 0xe70f,
    Lock = 0xe72e,
    View = 0xe890,
    Shield = 0xea18,
    Settings = 0xe713,
    Folder = 0xe8b7,
    Play = 0xe768,
    Next = 0xe893,
    Previous = 0xe892,
    Speaker = 0xe767,
    Mute = 0xe74f,
    Expand = 0xe740,
    Shrink = 0xe73f,
    Back = 0xe72b,
    Import = 0xe710,
    Copy = 0xe8c8,
    Share = 0xe72d,
    Albums = 0xe7b8,
    More = 0xe712,
    Trim = 0xe8c6,
    External = 0xe8a7,
    Search = 0xe721,
    Grid = 0xe8a9,
    Refresh = 0xe72c,
    Desktop = 0xe7f4,
    Game = 0xe7fc,
    Record = 0xe7c8,
    Stop = 0xe71a,
    Close = 0xe711,
    Minimize = 0xe921,
    Maximize = 0xe922,
    Restore = 0xe923,
    Check = 0xe73e,
    Info = 0xe946,
}

pub fn icon(p: &egui::Painter, icon: Icon, rect: Rect, color: Color32) {
    let font = FontId::new(
        rect.width().min(rect.height()),
        FontFamily::Name("Icons".into()),
    );
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        char::from_u32(icon as u32).unwrap(),
        font,
        color,
    );
}

pub fn icon_button(
    ui: &mut egui::Ui,
    icon_id: Icon,
    tooltip: &str,
    size: f32,
    color: Color32,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::click());
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(
            rect,
            7,
            if icon_id == Icon::Close && tooltip == "Close" {
                Color32::from_rgb(191, 47, 60)
            } else {
                LINE
            },
        );
    }
    icon(
        ui.painter(),
        icon_id,
        Rect::from_center_size(rect.center(), Vec2::splat(size * 0.48)),
        if response.hovered() { TEXT } else { color },
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tooltip)
}

pub fn action(ui: &mut egui::Ui, symbol: Icon, label: &str, primary: bool) -> egui::Response {
    button(ui, Some(symbol), label, primary)
}

fn button(ui: &mut egui::Ui, symbol: Option<Icon>, label: &str, primary: bool) -> egui::Response {
    let fg = if !ui.is_enabled() {
        MUTED
    } else if primary {
        contrast(accent())
    } else {
        TEXT
    };
    let padding = if symbol.is_some() { 50.0 } else { 28.0 };
    let galley = ui.painter().layout(
        label.to_owned(),
        bold(14.0),
        fg,
        (ui.available_width() - padding).max(70.0),
    );
    let (rect, response) = ui.allocate_exact_size(
        vec2(
            galley.size().x + padding,
            (galley.size().y + 13.0).max(34.0),
        ),
        egui::Sense::click(),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    let hot = response.hovered() || response.has_focus();
    glass(ui, rect, 12, primary, hot);
    if response.is_pointer_button_down_on() {
        ui.painter()
            .rect_filled(rect, 12, Color32::from_black_alpha(35));
    }
    let mut origin = rect.center() - galley.size() * 0.5;
    if let Some(symbol) = symbol {
        icon(
            ui.painter(),
            symbol,
            Rect::from_center_size(rect.left_center() + vec2(21.0, 0.0), Vec2::splat(16.0)),
            fg,
        );
        origin.x += 11.0;
    }
    ui.painter().galley(origin, galley, fg);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn clipped_text(p: &egui::Painter, rect: Rect, text: &str, font: FontId, color: Color32) {
    let mut job = egui::text::LayoutJob::simple_singleline(
        crate::emoji::display_text(text).into_owned(),
        font,
        color,
    );
    job.wrap.max_width = rect.width().max(1.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = p.layout_job(job);
    p.galley(
        rect.left_center() - Vec2::new(0.0, galley.size().y / 2.0),
        galley,
        color,
    );
}

const K_STROKES: [[[f32; 2]; 4]; 3] = [
    [[0.18, 0.19], [0.37, 0.19], [0.37, 0.81], [0.18, 0.81]],
    [[0.30, 0.49], [0.60, 0.19], [0.84, 0.19], [0.44, 0.59]],
    [[0.32, 0.55], [0.46, 0.40], [0.84, 0.81], [0.60, 0.81]],
];
const PLAY_CUTOUT: [[f32; 2]; 3] = [[0.25, 0.38], [0.46, 0.50], [0.25, 0.62]];
const LOGO_RADIUS: f32 = 0.235;

pub fn wordmark(p: &egui::Painter, rect: Rect) {
    let origin = rect.left_center();
    logo(
        p,
        Rect::from_center_size(origin + Vec2::new(18.0, 0.0), Vec2::splat(36.0)),
    );
    p.text(
        origin + Vec2::new(46.0, -1.0),
        Align2::LEFT_CENTER,
        "KIDAL",
        FontId::new(24.0, FontFamily::Name("Wordmark".into())),
        TEXT,
    );
}

pub fn logo(p: &egui::Painter, rect: Rect) {
    let fill = accent();
    p.rect_filled(rect, (rect.width() * LOGO_RADIUS).round() as u8, fill);
    kidal_mark(p, rect, contrast(fill), fill);
}

pub fn kidal_mark(p: &egui::Painter, rect: Rect, ink: Color32, fill: Color32) {
    let at = |[x, y]: [f32; 2]| rect.min + Vec2::new(x, y) * rect.size();
    for stroke in K_STROKES {
        p.add(egui::Shape::convex_polygon(
            stroke.map(at).to_vec(),
            ink,
            Stroke::NONE,
        ));
    }
    p.add(egui::Shape::convex_polygon(
        PLAY_CUTOUT.map(at).to_vec(),
        fill,
        Stroke::NONE,
    ));
}

fn inside_stroke(vertices: &[[f32; 2]], x: f32, y: f32) -> bool {
    vertices
        .iter()
        .zip(vertices.iter().cycle().skip(1))
        .all(|(a, b)| (b[0] - a[0]) * (y - a[1]) >= (b[1] - a[1]) * (x - a[0]))
}

pub fn app_icon() -> egui::IconData {
    const SIZE: u32 = 128;
    let gold = GOLD;
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for row in 0..SIZE {
        for column in 0..SIZE {
            let mut covered = 0;
            let mut ink = 0;
            for dx in [0.25, 0.75] {
                for dy in [0.25, 0.75] {
                    let x = (column as f32 + dx) / SIZE as f32;
                    let y = (row as f32 + dy) / SIZE as f32;
                    let corner = |value: f32| ((value - 0.5).abs() - 0.5 + LOGO_RADIUS).max(0.0);
                    if corner(x).powi(2) + corner(y).powi(2) > LOGO_RADIUS.powi(2) {
                        continue;
                    }
                    covered += 1;
                    if K_STROKES.iter().any(|stroke| inside_stroke(stroke, x, y))
                        && !inside_stroke(&PLAY_CUTOUT, x, y)
                    {
                        ink += 1;
                    }
                }
            }
            let color = gold.lerp_to_gamma(BG, ink as f32 / covered.max(1) as f32);
            rgba.extend([color.r(), color.g(), color.b(), (covered * 255 / 4) as u8]);
        }
    }
    egui::IconData {
        rgba,
        width: SIZE,
        height: SIZE,
    }
}
