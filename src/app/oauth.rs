use crate::{library, theme};
use eframe::egui::{self, Rect, RichText, Sense, Vec2};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use wry::{NewWindowResponse, PermissionResponse, WebContext, WebView, WebViewBuilder};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Provider {
    Apple,
    Discord,
    Facebook,
    Google,
    Nexon,
    Riot,
    Roblox,
    Steam,
    TikTok,
    Twitter,
    Xbox,
}

impl Provider {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "apple" => Some(Self::Apple),
            "discord" => Some(Self::Discord),
            "facebook" => Some(Self::Facebook),
            "google" => Some(Self::Google),
            "nexon" => Some(Self::Nexon),
            "riot" => Some(Self::Riot),
            "roblox" => Some(Self::Roblox),
            "steam" => Some(Self::Steam),
            "tiktok" => Some(Self::TikTok),
            "twitter" => Some(Self::Twitter),
            "xbox" => Some(Self::Xbox),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Apple => "Apple",
            Self::Discord => "Discord",
            Self::Facebook => "Facebook",
            Self::Google => "Google",
            Self::Nexon => "Nexon",
            Self::Riot => "Riot Games",
            Self::Roblox => "Roblox",
            Self::Steam => "Steam",
            Self::TikTok => "TikTok",
            Self::Twitter => "X / Twitter",
            Self::Xbox => "Xbox",
        }
    }

    fn allows_host(self, host: &str) -> bool {
        if matches!(
            host,
            "medal.tv" | "www.medal.tv" | "auth.medal.tv" | "api-v2.medal.tv" | "api.medal.tv"
        ) {
            return true;
        }
        match self {
            Self::Apple => host == "appleid.apple.com",
            Self::Discord => matches!(
                host,
                "discord.com" | "www.discord.com" | "discordapp.com" | "www.discordapp.com"
            ),
            Self::Facebook => {
                matches!(host, "facebook.com" | "www.facebook.com" | "m.facebook.com")
            }
            Self::Google => host == "accounts.google.com",
            Self::Nexon => matches!(
                host,
                "nexon.com"
                    | "www.nexon.com"
                    | "accounts.nexon.com"
                    | "accounts.nexon.net"
                    | "www.nexon.net"
            ),
            Self::Riot => matches!(
                host,
                "auth.riotgames.com" | "authenticate.riotgames.com" | "account.riotgames.com"
            ),
            Self::Roblox => matches!(
                host,
                "roblox.com" | "www.roblox.com" | "apis.roblox.com" | "auth.roblox.com"
            ),
            Self::Steam => matches!(
                host,
                "steamcommunity.com"
                    | "www.steamcommunity.com"
                    | "login.steampowered.com"
                    | "store.steampowered.com"
            ),
            Self::TikTok => matches!(host, "tiktok.com" | "www.tiktok.com"),
            Self::Twitter => matches!(
                host,
                "twitter.com"
                    | "www.twitter.com"
                    | "api.twitter.com"
                    | "x.com"
                    | "www.x.com"
                    | "api.x.com"
            ),
            Self::Xbox => matches!(
                host,
                "login.live.com"
                    | "account.live.com"
                    | "login.microsoftonline.com"
                    | "account.microsoft.com"
            ),
        }
    }
}

const LOGIN_PROVIDERS: [&str; 11] = [
    "discord", "google", "tiktok", "steam", "twitter", "riot", "roblox", "nexon", "facebook",
    "apple", "xbox",
];

pub(super) fn provider_name(key: &str) -> Option<&'static str> {
    Provider::parse(key).map(Provider::name)
}

pub(super) fn provider_grid(ui: &mut egui::Ui) -> Option<&'static str> {
    let icons = theme::texture(ui, "kidal.login_icons", || {
        let image = image::load_from_memory(include_bytes!("../../assets/Providers.png"))
            .expect("Invalid embedded login icons")
            .into_rgba8();
        egui::ColorImage::from_rgba_unmultiplied(
            [image.width() as usize, image.height() as usize],
            image.as_raw(),
        )
    });
    let available = ui.available_width();
    let gap = if available >= 400.0 { 8.0 } else { 6.0 };
    let other = LOGIN_PROVIDERS.len() - 2;
    let columns = ((available + gap) / (33.0 + gap))
        .floor()
        .clamp(1.0, other as f32) as usize;
    let mut selected = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(gap);
        for row in
            std::iter::once(&LOGIN_PROVIDERS[..2]).chain(LOGIN_PROVIDERS[2..].chunks(columns))
        {
            let featured = row[0] == LOGIN_PROVIDERS[0];
            let count = if featured { 2 } else { columns };
            let width = (available + gap) / count as f32 - gap;
            ui.horizontal(|ui| {
                for &key in row {
                    let name = provider_name(key).expect("Known Medal provider");
                    let label = format!("Continue with {name}");
                    let size = Vec2::new(width, if featured { 46.0 } else { 40.0 });
                    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &label)
                    });
                    let hot = response.hovered() || response.has_focus();
                    let p = ui.painter();
                    let fill = if response.is_pointer_button_down_on() {
                        theme::BG
                    } else if hot {
                        theme::HOVER
                    } else {
                        theme::PANEL
                    };
                    let border = if hot { theme::accent() } else { theme::LINE };
                    p.rect(
                        rect,
                        9,
                        fill,
                        egui::Stroke::new(1.0_f32, border),
                        egui::StrokeKind::Inside,
                    );
                    let mut center = rect.center();
                    if featured {
                        let text =
                            p.layout_no_wrap(name.to_owned(), theme::bold(15.0), theme::TEXT);
                        center.x -= (text.size().x + 10.0) / 2.0;
                        p.galley(
                            egui::pos2(center.x + 21.0, center.y - text.size().y / 2.0),
                            text,
                            theme::TEXT,
                        );
                    }
                    let index = LOGIN_PROVIDERS.iter().position(|&id| id == key).unwrap();
                    let step = 1.0 / LOGIN_PROVIDERS.len() as f32;
                    let uv = Rect::from_min_size(
                        egui::pos2(index as f32 * step, 0.0),
                        Vec2::new(step, 1.0),
                    );
                    p.image(
                        icons.id(),
                        Rect::from_center_size(
                            center,
                            Vec2::splat(if featured { 23.0 } else { 21.0 }),
                        ),
                        uv,
                        egui::Color32::WHITE,
                    );
                    if response.clicked() {
                        selected = Some(key);
                    }
                    if response.has_focus() && !response.hovered() {
                        egui::Tooltip::for_widget(&response).show(|ui| {
                            ui.label(&label);
                        });
                    }
                    response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(label);
                }
            });
        }
    });
    selected
}

fn authorization_url(provider: Provider, value: &str, initial: bool) -> Option<url::Url> {
    let url = url::Url::parse(value).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || initial && url.fragment().is_some()
        || !url
            .host_str()
            .is_some_and(|host| provider.allows_host(host))
    {
        return None;
    }
    Some(url)
}

struct Authorization {
    provider: Provider,
    url: String,
}

#[derive(Default)]
pub(super) struct OAuth {
    webview: Option<WebView>,
    context: Option<WebContext>,
    authorization: Option<Authorization>,
    rect: Option<Rect>,
    bounds: Option<[u32; 4]>,
    shown: bool,
    embedded_failed: bool,
    external_opened: bool,
    problem: Option<String>,
    blocked_navigation: Arc<AtomicBool>,
}

impl OAuth {
    pub(super) fn begin_frame(&mut self) {
        self.rect = None;
    }

    pub(super) fn active(&self) -> bool {
        self.authorization.is_some()
    }

    pub(super) fn open(&mut self, provider: &str, value: &str) -> Result<(), String> {
        self.close();
        let provider = Provider::parse(provider).ok_or_else(|| {
            "This Medal sign-in provider is not supported inside Kidal.".to_owned()
        })?;
        let url = authorization_url(provider, value, true).ok_or_else(|| {
            "Medal returned an unsupported authorization address. Try signing in again.".to_owned()
        })?;
        self.authorization = Some(Authorization {
            provider,
            url: url.into(),
        });
        Ok(())
    }

    fn drop_webview(&mut self) {
        if let Some(view) = self.webview.take() {
            let _ = view.set_visible(false);
            let _ = view.focus_parent();
        }
        self.context = None;
        self.bounds = None;
        self.shown = false;
    }

    pub(super) fn close(&mut self) {
        self.drop_webview();
        self.authorization = None;
        self.rect = None;
        self.problem = None;
        self.embedded_failed = false;
        self.external_opened = false;
        self.blocked_navigation = Arc::new(AtomicBool::new(false));
    }

    pub(super) fn panel(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(authorization) = self.authorization.as_ref() else {
            return false;
        };
        let provider = authorization.provider;
        let url = authorization.url.clone();
        ui.label(
            RichText::new(format!("Continue with {}", provider.name())).font(theme::bold(21.0)),
        );
        ui.label(
            RichText::new("Kidal will continue when Medal confirms your sign-in.")
                .color(theme::MUTED),
        );
        ui.add_space(8.0);
        let mut cancel = false;
        ui.horizontal_wrapped(|ui| {
            cancel = theme::secondary(ui, "Cancel sign-in").clicked();
            if theme::action(ui, theme::Icon::External, "Open in browser", false).clicked() {
                match open::that(&url) {
                    Ok(_) => {
                        self.external_opened = true;
                        self.problem = None;
                        self.drop_webview();
                    }
                    Err(_) => self.problem = Some(
                        "Kidal could not open your browser. Continue here or cancel and try again."
                            .into(),
                    ),
                }
            }
        });
        if cancel {
            return true;
        }
        if let Some(problem) = &self.problem {
            ui.colored_label(theme::RED, problem);
        }
        if self.external_opened {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Complete authorization in your browser, then return to Kidal.");
            });
            return false;
        }
        if self.blocked_navigation.load(Ordering::Acquire) {
            ui.label(
                RichText::new(
                    "Your provider needs another page. Choose Open in browser to continue.",
                )
                .color(theme::MUTED),
            );
        } else if provider == Provider::Google {
            ui.label(
                RichText::new("If Google requests a browser, choose Open in browser.")
                    .color(theme::MUTED),
            );
        }
        if !self.embedded_failed {
            ui.add_space(8.0);
            let height = ui.available_height().clamp(280.0, 560.0);
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
            ui.painter().rect_filled(rect, 7, theme::PANEL);
            let clipped = rect.intersect(ui.clip_rect());
            if clipped.width() > 1.0 && clipped.height() > 1.0 {
                self.rect = Some(clipped);
            }
        }
        false
    }

    fn fail_embedded(&mut self) -> String {
        self.drop_webview();
        self.embedded_failed = true;
        let message = "Kidal could not open authorization here. Choose Open in browser or check Microsoft Edge WebView2.".to_owned();
        self.problem = Some(message.clone());
        message
    }

    pub(super) fn sync(
        &mut self,
        frame: &eframe::Frame,
        ctx: &egui::Context,
        visible: bool,
    ) -> Result<(), String> {
        if !visible
            || !self.active()
            || self.external_opened
            || self.embedded_failed
            || self.rect.is_none()
        {
            if self.shown {
                if self
                    .webview
                    .as_ref()
                    .is_some_and(|view| view.set_visible(false).is_err())
                {
                    return Err(self.fail_embedded());
                }
                self.shown = false;
            }
            return Ok(());
        }
        let rect = self
            .rect
            .ok_or_else(|| "The authorization area is unavailable.".to_owned())?;
        let scale = ctx.pixels_per_point();
        let physical = [rect.left(), rect.top(), rect.width(), rect.height()]
            .map(|value| (value * scale).round().max(0.0) as u32);
        let [x, y, width, height] = physical;
        let bounds = wry::Rect {
            position: wry::dpi::PhysicalPosition::new(x as i32, y as i32).into(),
            size: wry::dpi::PhysicalSize::new(width.max(1), height.max(1)).into(),
        };
        if let Some(view) = self.webview.as_ref() {
            if self.bounds != Some(physical) && view.set_bounds(bounds).is_err()
                || !self.shown && view.set_visible(true).is_err()
            {
                return Err(self.fail_embedded());
            }
            self.bounds = Some(physical);
            self.shown = true;
            return Ok(());
        }
        let Some(authorization) = self.authorization.as_ref() else {
            return Ok(());
        };
        let provider = authorization.provider;
        let url = authorization.url.clone();
        let directory = library::app_data_dir().join("KidalOAuth");
        if std::fs::create_dir_all(&directory).is_err() {
            return Err(self.fail_embedded());
        }
        self.context = Some(WebContext::new(Some(directory)));
        let Some(context) = self.context.as_mut() else {
            return Err(self.fail_embedded());
        };
        let blocked = self.blocked_navigation.clone();
        let blocked_popup = self.blocked_navigation.clone();
        let navigation_ctx = ctx.clone();
        let popup_ctx = ctx.clone();
        let load_ctx = ctx.clone();
        let view = WebViewBuilder::new_with_web_context(context)
            .with_bounds(bounds)
            .with_background_color((22, 22, 25, 255))
            .with_devtools(false)
            .with_autoplay(false)
            .with_incognito(true)
            .with_clipboard(false)
            .with_permission_handler(|_| PermissionResponse::Deny)
            .with_navigation_handler(move |candidate| {
                let trusted = authorization_url(provider, &candidate, false).is_some();
                if !trusted {
                    blocked.store(true, Ordering::Release);
                    navigation_ctx.request_repaint();
                }
                trusted
            })
            .with_download_started_handler(|_, _| false)
            .with_new_window_req_handler(move |_, _| {
                blocked_popup.store(true, Ordering::Release);
                popup_ctx.request_repaint();
                NewWindowResponse::Deny
            })
            .with_on_page_load_handler(move |_, _| load_ctx.request_repaint())
            .with_url(url)
            .build_as_child(frame);
        match view {
            Ok(view) => {
                self.webview = Some(view);
                self.bounds = Some(physical);
                self.shown = true;
                Ok(())
            }
            Err(_) => Err(self.fail_embedded()),
        }
    }
}
