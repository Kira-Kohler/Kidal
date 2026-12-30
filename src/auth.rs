use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};
use url::Url;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

const API_BASE: &str = "https://api-v2.medal.tv";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UserProfile {
    pub id: String,
    pub username: String,
    pub avatar_url: Option<String>,
}

pub enum AuthEvent {
    LoggedIn(UserProfile, bool),
    LoggedOut,
    MfaRequired(Vec<String>),
    ExternalAuthorization { provider: String, url: String },
    Error(String),
}

#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
struct Session {
    user_id: String,
    key: String,
}

enum WorkerResult {
    Connected(UserProfile, Session),
    Mfa(Zeroizing<String>, Vec<String>),
    ExternalAuthorization {
        provider: String,
        url: String,
    },
    ExternalMfa {
        challenge: Zeroizing<String>,
        factors: Vec<String>,
        callback_id: Zeroizing<String>,
    },
    Failed(String),
}

pub struct AuthClient {
    pub user: Option<UserProfile>,
    pub mfa_required: bool,
    busy: bool,
    fresh_login: bool,
    generation: u64,
    challenge: Option<Zeroizing<String>>,
    social_callback: Option<Zeroizing<String>>,
    external_provider: Option<String>,
    external_cancel: Option<Arc<AtomicBool>>,
    session: Option<Session>,
    session_path: PathBuf,
    sender: Sender<(u64, WorkerResult)>,
    receiver: Receiver<(u64, WorkerResult)>,
    pending: Vec<AuthEvent>,
}

impl AuthClient {
    pub fn new(data_dir: PathBuf) -> Self {
        let (sender, receiver) = mpsc::channel();
        let mut auth = Self {
            user: None,
            mfa_required: false,
            busy: false,
            fresh_login: false,
            generation: 0,
            challenge: None,
            social_callback: None,
            external_provider: None,
            external_cancel: None,
            session: None,
            session_path: data_dir.join("session.dat"),
            sender,
            receiver,
            pending: Vec::new(),
        };
        if auth.session_path.is_file() {
            auth.busy = true;
            let path = auth.session_path.clone();
            let sender = auth.sender.clone();
            thread::spawn(move || {
                let result = read_session(&path)
                    .and_then(|session| current_user(&session).map(|user| (user, session)));
                let message = match result {
                    Ok((user, session)) => WorkerResult::Connected(user, session),
                    Err(error) => WorkerResult::Failed(error),
                };
                let _ = sender.send((0, message));
            });
        }
        auth
    }

    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn is_external_login(&self) -> bool {
        self.external_cancel.is_some()
    }

    pub fn external_provider(&self) -> Option<&str> {
        self.external_provider.as_deref()
    }

    fn stop_external(&mut self) {
        if let Some(cancel) = self.external_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.social_callback = None;
        self.external_provider = None;
    }

    pub fn cancel_external_login(&mut self) {
        if self.external_cancel.is_none() && self.social_callback.is_none() {
            return;
        }
        self.stop_external();
        self.generation = self.generation.wrapping_add(1);
        self.busy = false;
        self.fresh_login = false;
        self.mfa_required = false;
        self.challenge = None;
    }

    pub fn login_external(&mut self, provider: &str) {
        if self.busy {
            return;
        }
        if !matches!(
            provider,
            "apple"
                | "discord"
                | "facebook"
                | "google"
                | "nexon"
                | "riot"
                | "roblox"
                | "steam"
                | "tiktok"
                | "twitter"
                | "xbox"
        ) {
            self.pending.push(AuthEvent::Error(
                "Choose one of Medal's available sign-in providers.".into(),
            ));
            return;
        }
        self.stop_external();
        self.generation = self.generation.wrapping_add(1);
        self.busy = true;
        self.fresh_login = true;
        self.mfa_required = false;
        self.challenge = None;
        self.external_provider = Some(provider.to_owned());
        let cancel = Arc::new(AtomicBool::new(false));
        self.external_cancel = Some(cancel.clone());
        let provider = provider.to_owned();
        let generation = self.generation;
        let sender = self.sender.clone();
        thread::spawn(move || {
            let result = external_login_request(&provider, generation, &sender, &cancel);
            if !cancel.load(Ordering::Acquire) {
                let _ = sender.send((generation, result.unwrap_or_else(WorkerResult::Failed)));
            }
        });
    }

    pub fn recorder_session(&self) -> Option<(String, String, Zeroizing<String>)> {
        let session = self.session.as_ref()?;
        let user = self.user.as_ref()?;
        if user.id != session.user_id {
            return None;
        }
        Some((
            session.user_id.clone(),
            user.username.clone(),
            Zeroizing::new(session.key.clone()),
        ))
    }

    pub fn login(&mut self, identifier: String, password: String) {
        let password = Zeroizing::new(password);
        if self.busy {
            return;
        }
        let identifier = identifier.trim().to_owned();
        if identifier.is_empty() || password.is_empty() {
            self.pending.push(AuthEvent::Error(
                "Enter your username or email and password.".into(),
            ));
            return;
        }
        self.stop_external();
        self.generation = self.generation.wrapping_add(1);
        self.busy = true;
        self.fresh_login = true;
        self.mfa_required = false;
        self.challenge = None;
        let generation = self.generation;
        let sender = self.sender.clone();
        thread::spawn(move || {
            let result = login_request(&identifier, &password);
            let _ = sender.send((generation, result.unwrap_or_else(WorkerResult::Failed)));
        });
    }

    pub fn verify_mfa(&mut self, code: String, recovery: bool) {
        let code = Zeroizing::new(code);
        if self.busy {
            return;
        }
        let Some(challenge) = self.challenge.clone() else {
            self.pending.push(AuthEvent::Error(
                "Sign in before entering a verification code.".into(),
            ));
            return;
        };
        let code = match normalize_mfa_code(&code, recovery) {
            Ok(code) => code,
            Err(error) => {
                self.pending.push(AuthEvent::Error(error));
                return;
            }
        };
        self.busy = true;
        let generation = self.generation;
        let sender = self.sender.clone();
        let social_callback = self.social_callback.clone();
        thread::spawn(move || {
            let result = verify_mfa_request(
                &challenge,
                &code,
                recovery,
                social_callback.as_deref().map(String::as_str),
            );
            let _ = sender.send((generation, result.unwrap_or_else(WorkerResult::Failed)));
        });
    }

    pub fn logout(&mut self) {
        self.stop_external();
        self.generation = self.generation.wrapping_add(1);
        self.busy = false;
        self.fresh_login = false;
        self.mfa_required = false;
        self.challenge = None;
        self.user = None;
        self.session = None;
        match fs::remove_file(&self.session_path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => self.pending.push(AuthEvent::Error(
                "Signed out, but Kidal could not remove the saved session. Check the folder permissions before reopening the app.".into(),
            )),
        }
        self.pending.push(AuthEvent::LoggedOut);
    }

    pub fn poll_events(&mut self) -> Vec<AuthEvent> {
        let mut events = std::mem::take(&mut self.pending);
        while let Ok((generation, result)) = self.receiver.try_recv() {
            if generation != self.generation {
                continue;
            }
            match result {
                WorkerResult::Connected(user, session) => {
                    self.busy = false;
                    let fresh_login = std::mem::take(&mut self.fresh_login);
                    self.stop_external();
                    self.challenge = None;
                    self.mfa_required = false;
                    self.user = Some(user.clone());
                    events.push(AuthEvent::LoggedIn(user, fresh_login));
                    if write_session(&self.session_path, &session).is_err() {
                        events.push(AuthEvent::Error(
                            "Signed in. Windows could not save the protected session. Sign in again the next time you open Kidal.".into(),
                        ));
                    }
                    self.session = Some(session);
                }
                WorkerResult::Mfa(challenge, factors) => {
                    self.busy = false;
                    self.challenge = Some(challenge);
                    self.mfa_required = true;
                    events.push(AuthEvent::MfaRequired(factors));
                }
                WorkerResult::ExternalAuthorization { provider, url } => {
                    self.busy = true;
                    events.push(AuthEvent::ExternalAuthorization { provider, url });
                }
                WorkerResult::ExternalMfa {
                    challenge,
                    factors,
                    callback_id,
                } => {
                    self.busy = false;
                    if let Some(cancel) = self.external_cancel.take() {
                        cancel.store(true, Ordering::Release);
                    }
                    self.social_callback = Some(callback_id);
                    self.challenge = Some(challenge);
                    self.mfa_required = true;
                    events.push(AuthEvent::MfaRequired(factors));
                }
                WorkerResult::Failed(error) => {
                    self.busy = false;
                    if !self.mfa_required {
                        self.stop_external();
                        self.fresh_login = false;
                    }
                    events.push(AuthEvent::Error(error));
                }
            }
        }
        events
    }
}

impl Drop for AuthClient {
    fn drop(&mut self) {
        if let Some(cancel) = &self.external_cancel {
            cancel.store(true, Ordering::Release);
        }
    }
}

#[derive(Serialize)]
struct ExternalConnectionRequest<'a> {
    provider: &'a str,
}

fn external_login_request(
    provider: &str,
    generation: u64,
    sender: &Sender<(u64, WorkerResult)>,
    cancel: &AtomicBool,
) -> Result<WorkerResult, String> {
    let client = http_client()?;
    let providers = request_json(client.get(format!("{API_BASE}/auth-providers")))?;
    let available = providers.as_array().is_some_and(|providers| {
        providers.iter().any(|entry| {
            entry.get("name").and_then(Value::as_str) == Some(provider)
                && entry.get("displayOnLoginScreen").and_then(Value::as_bool) == Some(true)
        })
    });
    if !available {
        return Err(
            "Medal does not currently offer this sign-in provider. Choose another option.".into(),
        );
    }
    if cancel.load(Ordering::Acquire) {
        return Err("Sign-in cancelled.".into());
    }
    let mut connection = request_json(
        client
            .post(format!("{API_BASE}/connections"))
            .json(&ExternalConnectionRequest { provider }),
    )?;
    let callback_id = take_secret(&mut connection, "callbackId")
        .ok_or_else(|| "Medal did not provide a valid authorization request.".to_owned())?;
    let callback_id = Zeroizing::new(callback_id);
    let callback_url = external_callback_url(&callback_id, false)?;
    let login_url = connection
        .get("loginUrl")
        .and_then(Value::as_str)
        .ok_or_else(|| "Medal did not provide an authorization page.".to_owned())?;
    let login_url = external_login_url(login_url, provider)?;
    if cancel.load(Ordering::Acquire) {
        return Err("Sign-in cancelled.".into());
    }
    sender
        .send((
            generation,
            WorkerResult::ExternalAuthorization {
                provider: provider.to_owned(),
                url: login_url,
            },
        ))
        .map_err(|_| "Sign-in cancelled.".to_owned())?;
    let deadline = Instant::now() + Duration::from_secs(600);
    let mut consecutive_errors = 0u32;
    for _ in 0..300 {
        if cancel.load(Ordering::Acquire) {
            return Err("Sign-in cancelled.".into());
        }
        if Instant::now() >= deadline {
            break;
        }
        let mut retry_delay = Duration::from_secs(2);
        match poll_external_response(&client, &callback_url) {
            Ok(Some(mut response)) => {
                consecutive_errors = 0;
                if cancel.load(Ordering::Acquire) {
                    return Err("Sign-in cancelled.".into());
                }
                match response.get("status").and_then(Value::as_str) {
                    Some("success") => return finish_social_login(response, Some(provider)),
                    Some("mfa_required") => {
                        let challenge =
                            take_secret(&mut response, "challengeToken").ok_or_else(|| {
                                "Medal did not provide a valid verification challenge.".to_owned()
                            })?;
                        let factors = response
                            .get("allowedFactors")
                            .and_then(Value::as_array)
                            .map(|items| {
                                items
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_owned)
                                    .collect()
                            })
                            .unwrap_or_default();
                        return Ok(WorkerResult::ExternalMfa {
                            challenge: Zeroizing::new(challenge),
                            factors,
                            callback_id,
                        });
                    }
                    Some("failure" | "error" | "cancelled" | "denied") => {
                        return Err(
                            "The provider did not authorize Medal. Start sign-in again to retry."
                                .into(),
                        );
                    }
                    _ => {}
                }
            }
            Ok(None) => {
                consecutive_errors = 0;
            }
            Err(ExternalPollError::Terminal(error)) => return Err(error),
            Err(ExternalPollError::RateLimited(delay)) => {
                retry_delay = delay;
            }
            Err(ExternalPollError::Transient(error)) => {
                consecutive_errors += 1;
                if consecutive_errors >= 5 {
                    return Err(error);
                }
                retry_delay = Duration::from_secs(2u64.pow(consecutive_errors));
            }
        }

        let retry_at = Instant::now() + retry_delay;
        while Instant::now() < retry_at && Instant::now() < deadline {
            if cancel.load(Ordering::Acquire) {
                return Err("Sign-in cancelled.".into());
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
    Err("This authorization request expired. Start sign-in again.".into())
}

enum ExternalPollError {
    Terminal(String),
    Transient(String),
    RateLimited(Duration),
}

fn poll_external_response(client: &Client, url: &str) -> Result<Option<Value>, ExternalPollError> {
    let response = client
        .get(url)
        .header("Accept", "application/json")
        .header("Medal-User-Agent", "Kidal/0.2.0 (Windows; string_id_v2)")
        .send()
        .map_err(|_| {
            ExternalPollError::Transient(
                "Could not reach Medal while waiting for authorization. Try signing in again."
                    .into(),
            )
        })?;
    match response.status().as_u16() {
        200..=299 => read_json_response(response)
            .map(Some)
            .map_err(ExternalPollError::Transient),
        404 => Ok(None),
        401 | 403 => Err(ExternalPollError::Terminal(
            "Medal declined this authorization request. Start sign-in again.".into(),
        )),
        429 => {
            let seconds = response
                .headers()
                .get("Retry-After")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(10)
                .clamp(2, 60);
            Err(ExternalPollError::RateLimited(Duration::from_secs(seconds)))
        }
        500..=599 => Err(ExternalPollError::Transient(
            "Medal is temporarily unavailable. Try signing in again in a moment.".into(),
        )),
        _ => Err(ExternalPollError::Terminal(
            "This authorization request is no longer available. Start sign-in again.".into(),
        )),
    }
}

fn external_callback_url(callback_id: &str, complete: bool) -> Result<String, String> {
    if callback_id.is_empty()
        || callback_id.len() > 512
        || matches!(callback_id, "." | "..")
        || !callback_id.bytes().all(|value| {
            value.is_ascii_alphanumeric() || matches!(value, b'-' | b'_' | b'.' | b'=')
        })
    {
        return Err("Medal returned an invalid authorization request ID.".into());
    }
    let mut url = Url::parse(API_BASE).unwrap();
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|_| "Could not initialize the authorization address.".to_owned())?;
        path.clear().push("connections");
        if complete {
            path.push("callback");
        }
        path.push(callback_id);
        if complete {
            path.push("complete");
        }
    }
    Ok(url.into())
}

fn external_login_url(value: &str, provider: &str) -> Result<String, String> {
    let url = Url::parse(value)
        .map_err(|_| "Medal returned an invalid authorization address.".to_owned())?;
    let host = url.host_str().unwrap_or_default();
    let medal = host == "medal.tv" || host.ends_with(".medal.tv");
    let provider_host = match provider {
        "discord" => matches!(
            host,
            "discord.com" | "www.discord.com" | "discordapp.com" | "www.discordapp.com"
        ),
        "google" => host == "accounts.google.com",
        "steam" => matches!(
            host,
            "steamcommunity.com" | "www.steamcommunity.com" | "login.steampowered.com"
        ),
        "apple" => host == "appleid.apple.com",
        "facebook" => matches!(host, "facebook.com" | "www.facebook.com" | "m.facebook.com"),
        "riot" => matches!(
            host,
            "auth.riotgames.com" | "authenticate.riotgames.com" | "account.riotgames.com"
        ),
        "roblox" => matches!(
            host,
            "www.roblox.com" | "auth.roblox.com" | "apis.roblox.com"
        ),
        "xbox" => matches!(
            host,
            "login.live.com" | "account.live.com" | "login.microsoftonline.com"
        ),
        "twitter" => matches!(
            host,
            "twitter.com" | "api.twitter.com" | "x.com" | "api.x.com"
        ),
        "tiktok" => matches!(host, "www.tiktok.com" | "tiktok.com"),
        "nexon" => matches!(
            host,
            "www.nexon.com" | "accounts.nexon.net" | "www.nexon.net"
        ),
        _ => false,
    };
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || !(medal || provider_host)
    {
        return Err("Medal returned an untrusted authorization address.".into());
    }
    Ok(url.into())
}

fn take_secret(response: &mut Value, field: &str) -> Option<String> {
    response
        .get_mut(field)
        .and_then(|value| match value.take() {
            Value::String(value) if !value.is_empty() && value.len() <= 65536 => Some(value),
            _ => None,
        })
}

fn finish_social_login(response: Value, provider: Option<&str>) -> Result<WorkerResult, String> {
    if let Some(expected) = provider
        && let Some(actual) = response
            .pointer("/connection/provider")
            .and_then(Value::as_str)
        && actual != expected
    {
        return Err("Medal returned a session for a different sign-in provider.".into());
    }
    let session = session_from_response(response, true)?;
    let user = current_user(&session)?;
    Ok(WorkerResult::Connected(user, session))
}

fn http_client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(25))
        .connect_timeout(Duration::from_secs(10))
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("Kidal/0.2.0")
        .build()
        .map_err(|_| "Could not create a secure connection to Medal.".into())
}

fn request_json(request: reqwest::blocking::RequestBuilder) -> Result<Value, String> {
    let response = request
        .header("Accept", "application/json")
        .header("Medal-User-Agent", "Kidal/0.2.0 (Windows; string_id_v2)")
        .send()
        .map_err(|error| {
            if error.is_timeout() {
                "Medal took too long to respond. Try again."
            } else {
                "Could not reach Medal. Check your internet connection."
            }
            .to_owned()
        })?;
    read_json_response(response)
}

fn read_json_response(response: reqwest::blocking::Response) -> Result<Value, String> {
    let status = response.status();
    if !status.is_success() {
        return Err(match status.as_u16() {
            400 => "Check your username and verification code.",
            401 => "Incorrect sign-in details, or the session has expired.",
            403 => "Medal declined access. Check your account on medal.tv.",
            404 => "The request expired or the service changed. Try signing in on medal.tv.",
            429 => "Too many attempts. Wait a few minutes before trying again.",
            500..=599 => "Medal is temporarily unavailable.",
            _ => "Unexpected response from Medal. Try again.",
        }
        .into());
    }
    let mut bytes = Zeroizing::new(Vec::new());
    response
        .take(2 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read the response from Medal.".to_owned())?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err("The response from Medal was too large.".into());
    }
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&bytes).map_err(|_| "Medal returned invalid data.".into())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LoginRequest<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    email: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    user_name: Option<&'a str>,
    password: &'a str,
}

fn login_request(identifier: &str, password: &str) -> Result<WorkerResult, String> {
    let client = http_client()?;
    let is_email = identifier.contains('@');
    let body = LoginRequest {
        email: is_email.then_some(identifier),
        user_name: (!is_email).then_some(identifier),
        password,
    };
    let mut response = request_json(
        client
            .post(format!("{API_BASE}/authentication"))
            .json(&body),
    )?;
    if response.get("mfaRequired").and_then(Value::as_bool) == Some(true) {
        let challenge = response
            .get_mut("challengeToken")
            .and_then(|value| match value.take() {
                Value::String(value) => Some(value),
                _ => None,
            })
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                "Medal requested verification but did not provide a valid challenge.".to_owned()
            })?;
        let factors = response
            .get("allowedFactors")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        return Ok(WorkerResult::Mfa(Zeroizing::new(challenge), factors));
    }
    finish_login(response)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VerifyRequest<'a> {
    challenge_token: &'a str,
    code: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CompleteRequest<'a> {
    challenge_token: &'a str,
}

fn normalize_mfa_code(code: &str, recovery: bool) -> Result<Zeroizing<String>, String> {
    let normalized = Zeroizing::new(if recovery {
        code.chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|value| value.to_ascii_uppercase())
            .collect::<String>()
    } else {
        code.chars()
            .filter(|value| !value.is_ascii_whitespace())
            .collect::<String>()
    });
    if recovery && normalized.len() == 10
        || !recovery
            && normalized.len() == 6
            && normalized.bytes().all(|value| value.is_ascii_digit())
    {
        Ok(normalized)
    } else {
        Err(if recovery {
            "Enter the 10 letters and numbers of your Medal recovery code."
        } else {
            "Enter the 6-digit code from your authenticator app."
        }
        .into())
    }
}

fn verify_mfa_request(
    challenge: &str,
    code: &str,
    recovery: bool,
    social_callback: Option<&str>,
) -> Result<WorkerResult, String> {
    let client = http_client()?;
    let factor = if recovery { "recovery" } else { "totp" };
    request_json(
        client
            .post(format!("{API_BASE}/authentication/mfa/verify/{factor}"))
            .json(&VerifyRequest {
                challenge_token: challenge,
                code,
            }),
    )?;
    let endpoint = if let Some(callback_id) = social_callback {
        external_callback_url(callback_id, true)?
    } else {
        format!("{API_BASE}/authentication/complete")
    };
    let response = request_json(client.post(endpoint).json(&CompleteRequest {
        challenge_token: challenge,
    }))?;
    if social_callback.is_some() {
        finish_social_login(response, None)
    } else {
        finish_login(response)
    }
}

fn finish_login(response: Value) -> Result<WorkerResult, String> {
    let session = session_from_response(response, false)?;
    let user = current_user(&session)?;
    Ok(WorkerResult::Connected(user, session))
}

fn session_from_response(mut response: Value, social: bool) -> Result<Session, String> {
    let user_id = value_identifier(response.get("userId"))
        .ok_or_else(|| "Medal did not return an account ID.".to_owned())?;
    let key = if social {
        take_secret(&mut response, "token").or_else(|| take_secret(&mut response, "key"))
    } else {
        take_secret(&mut response, "key")
    }
    .ok_or_else(|| "Medal did not return a valid session.".to_owned())?;
    Ok(Session { user_id, key })
}

fn value_identifier(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(value) if !value.is_empty() => Some(value.clone()),
        Value::Number(value) => Some(value.to_string()),
        _ => None,
    }
}

fn current_user(session: &Session) -> Result<UserProfile, String> {
    let client = http_client()?;
    let authentication = Zeroizing::new(format!("{},{}", session.user_id, session.key));
    let mut authentication_header = reqwest::header::HeaderValue::from_str(&authentication)
        .map_err(|_| "Medal returned an invalid session key.".to_owned())?;
    authentication_header.set_sensitive(true);
    let value = request_json(
        client
            .get(format!("{API_BASE}/users/@me"))
            .header("X-Authentication", authentication_header),
    )?;
    let id = value_identifier(value.get("userId"))
        .ok_or_else(|| "Medal could not verify your profile.".to_owned())?;
    if id != session.user_id {
        return Err("The profile does not match the current session.".into());
    }
    let username = value
        .get("userName")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "Medal did not return a profile name.".to_owned())?
        .to_owned();
    let avatar_url = value
        .get("thumbnail")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Ok(UserProfile {
        id,
        username,
        avatar_url,
    })
}

pub fn fetch_recorder_capabilities(
    user_id: &str,
    key: &str,
    hardware_id: &str,
) -> Result<Zeroizing<String>, String> {
    if user_id.is_empty() || key.is_empty() || hardware_id.is_empty() || hardware_id.len() > 1024 {
        return Err("The recorder did not provide a valid device ID.".into());
    }
    let client = http_client()?;
    let authentication = Zeroizing::new(format!("{user_id},{key}"));
    let mut authentication_header = reqwest::header::HeaderValue::from_str(&authentication)
        .map_err(|_| "The recorder could not use this session.".to_owned())?;
    authentication_header.set_sensitive(true);
    let mut response = request_json(
        client
            .get(format!("{API_BASE}/capabilities/jwt"))
            .query(&[("clientId", hardware_id)])
            .header("X-Authentication", authentication_header),
    )?;
    let token = response
        .get_mut("jwt")
        .and_then(|value| match value.take() {
            Value::String(value) if !value.is_empty() && value.len() <= 65536 => Some(value),
            _ => None,
        })
        .ok_or_else(|| {
            "Medal did not return the available features for this recorder.".to_owned()
        })?;
    Ok(Zeroizing::new(token))
}

fn write_session(path: &Path, session: &Session) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "Invalid session folder.".to_owned())?;
    fs::create_dir_all(parent).map_err(|_| "Could not create the session folder.".to_owned())?;
    let bytes = Zeroizing::new(
        serde_json::to_vec(session).map_err(|_| "Could not initialize the session.".to_owned())?,
    );
    let encrypted = protect(&bytes)?;
    let temporary = path.with_extension("dat.new");
    fs::write(&temporary, encrypted)
        .map_err(|_| "Could not save your protected session.".to_owned())?;
    fs::rename(&temporary, path).map_err(|_| "Could not finish saving your session.".to_owned())
}

fn read_session(path: &Path) -> Result<Session, String> {
    let metadata =
        fs::symlink_metadata(path).map_err(|_| "Could not read your saved session.".to_owned())?;
    if !metadata.file_type().is_file() || metadata.len() > 64 * 1024 {
        return Err("Invalid session file. Sign in again.".into());
    }
    let mut encrypted = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(64 * 1024 + 1).read_to_end(&mut encrypted))
        .map_err(|_| "Could not read your saved session.".to_owned())?;
    if encrypted.len() > 64 * 1024 {
        return Err("Invalid session file. Sign in again.".into());
    }
    let bytes = unprotect(&encrypted)?;
    let session: Session = serde_json::from_slice(&bytes)
        .map_err(|_| "Your saved session is invalid. Sign in again.".to_owned())?;
    if session.user_id.is_empty() || session.key.is_empty() {
        return Err("Your saved session is incomplete. Sign in again.".into());
    }
    Ok(session)
}

#[cfg(windows)]
fn protect(bytes: &[u8]) -> Result<Vec<u8>, String> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(
            &input,
            windows::core::PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
        .map_err(|_| "Windows could not protect this session.".to_owned())?;
        let encrypted = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
        Ok(encrypted)
    }
}

#[cfg(windows)]
fn unprotect(bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(
            &input,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
        .map_err(|_| "Windows could not restore your session. Sign in again.".to_owned())?;
        let decrypted = Zeroizing::new(
            std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec(),
        );
        std::ptr::write_bytes(output.pbData, 0, output.cbData as usize);
        let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
        Ok(decrypted)
    }
}

#[cfg(not(windows))]
fn protect(_bytes: &[u8]) -> Result<Vec<u8>, String> {
    Err("Secure session storage requires Windows.".into())
}

#[cfg(not(windows))]
fn unprotect(_bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
    Err("Protected sessions require Windows.".into())
}
