use crate::library;
use crate::microphone::MicMode;
use crate::recorder::{CaptureJob, CaptureSettings};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tungstenite::handshake::server::{Request, Response};
use tungstenite::{Message, WebSocket};
use zeroize::Zeroizing;

#[derive(Clone)]
pub struct BridgeUser {
    pub user_id: String,
    pub user_name: String,
    pub key: Zeroizing<String>,
}

impl From<(String, String, Zeroizing<String>)> for BridgeUser {
    fn from((user_id, user_name, key): (String, String, Zeroizing<String>)) -> Self {
        Self {
            user_id,
            user_name,
            key,
        }
    }
}

pub enum BridgeEvent {
    Starting,
    Ready,
    GameStarted { category_id: String, name: String },
    GameEnded,
    Saved { path: PathBuf },
    Error(String),
    Disconnected(String),
    Stopped,
}

enum BridgeCommand {
    Start(Box<BridgeStart>),
    Stop,
    Save,
    Capabilities {
        session_id: String,
        result: Result<Zeroizing<String>, String>,
    },
    Shutdown,
}

struct BridgeStart {
    capture: CaptureSettings,
    hotkey: String,
    user: Option<BridgeUser>,
}

pub struct MedalBridge {
    commands: mpsc::Sender<BridgeCommand>,
    events: mpsc::Receiver<BridgeEvent>,
    active: Arc<AtomicBool>,
    capturing: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl MedalBridge {
    pub fn new() -> Self {
        let (commands, requests) = mpsc::channel();
        let (events, receiver) = mpsc::channel();
        let active = Arc::new(AtomicBool::new(false));
        let capturing = Arc::new(AtomicBool::new(false));
        let worker_active = active.clone();
        let worker_capturing = capturing.clone();
        let worker_commands = commands.clone();
        let worker = thread::spawn(move || {
            bridge_worker(
                requests,
                worker_commands,
                events,
                worker_active,
                worker_capturing,
            );
        });
        Self {
            commands,
            events: receiver,
            active,
            capturing,
            worker: Some(worker),
        }
    }

    pub fn start(&self, capture: CaptureSettings, hotkey: String, user: Option<BridgeUser>) {
        let _ = self
            .commands
            .send(BridgeCommand::Start(Box::new(BridgeStart {
                capture,
                hotkey,
                user,
            })));
    }

    pub fn stop(&self) {
        let _ = self.commands.send(BridgeCommand::Stop);
    }

    pub fn save_clip(&self) -> bool {
        self.is_active() && self.is_capturing() && self.commands.send(BridgeCommand::Save).is_ok()
    }

    pub fn save_trigger(&self) -> Box<dyn Fn() -> bool + Send> {
        let sender = self.commands.clone();
        let active = self.active.clone();
        let capturing = self.capturing.clone();
        Box::new(move || {
            if !active.load(Ordering::SeqCst) {
                return false;
            }
            let recording = capturing.load(Ordering::SeqCst);
            sender.send(BridgeCommand::Save).is_ok() && recording
        })
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    pub fn is_capturing(&self) -> bool {
        self.capturing.load(Ordering::SeqCst)
    }

    pub fn poll_events(&self) -> Vec<BridgeEvent> {
        self.events.try_iter().collect()
    }
}

impl Drop for MedalBridge {
    fn drop(&mut self) {
        let _ = self.commands.send(BridgeCommand::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub fn installed_recorder() -> Result<PathBuf, String> {
    let root = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| "Could not find the Windows application data folder.".to_owned())?
        .join("Medal");
    let mut candidates = fs::read_dir(&root)
        .map_err(|_| "Install Medal to use its recording engine.".to_owned())?
        .filter_map(Result::ok)
        .filter(|entry| {
            entry.file_type().is_ok_and(|kind| kind.is_dir())
                && entry.file_name().to_string_lossy().starts_with("recorder-")
        })
        .map(|entry| entry.path())
        .filter(|directory| {
            [
                "MedalEncoder.exe",
                "Recorder.Shared.dll",
                "MedalEncoder.exe.config",
            ]
            .iter()
            .all(|name| directory.join(name).is_file())
        })
        .collect::<Vec<_>>();
    candidates.sort_by_key(|path| {
        path.file_name().map(|name| {
            name.to_string_lossy()
                .split('-')
                .next_back()
                .unwrap_or_default()
                .split('.')
                .filter_map(|part| part.parse::<u64>().ok())
                .collect::<Vec<_>>()
        })
    });
    candidates
        .pop()
        .ok_or_else(|| "Your Medal installation does not include a compatible recorder.".to_owned())
}

#[cfg(windows)]
fn original_is_running() -> Result<bool, String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)
            .map_err(|error| format!("Could not check whether Medal is running: {error}"))?;
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = false;
        let mut next = Process32FirstW(snapshot, &mut entry);
        if let Err(error) = next {
            let _ = CloseHandle(snapshot);
            return Err(format!(
                "Could not check the list of Medal processes: {error}"
            ));
        }
        while next.is_ok() {
            let length = entry
                .szExeFile
                .iter()
                .position(|value| *value == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..length]);
            if name.eq_ignore_ascii_case("Medal.exe")
                || name.eq_ignore_ascii_case("MedalEncoder.exe")
            {
                found = true;
                break;
            }
            next = Process32NextW(snapshot, &mut entry);
        }
        let _ = CloseHandle(snapshot);
        Ok(found)
    }
}

#[cfg(not(windows))]
fn original_is_running() -> Result<bool, String> {
    Err("The Medal recording engine requires Windows.".into())
}

struct BridgeSession {
    child: Child,
    _job: CaptureJob,
    listener: TcpListener,
    socket: Option<WebSocket<TcpStream>>,
    token: Zeroizing<String>,
    protocol: Protocol,
    created: Instant,
}

fn recorder_command(directory: &Path, runtime: &Path) -> Result<Command, String> {
    let mut command = library::hidden_command(directory.join("MedalEncoder.exe"));
    command.current_dir(runtime);
    for (variable, name) in [
        ("APPDATA", "Roaming"),
        ("LOCALAPPDATA", "Local"),
        ("TEMP", "Temp"),
        ("TMP", "Temp"),
    ] {
        let path = runtime.join(name);
        library::validate_output_directory(&path)?;
        fs::create_dir_all(&path)
            .map_err(|error| format!("Could not set up the recorder folder: {error}"))?;
        command.env(variable, path);
    }
    Ok(command)
}

impl BridgeSession {
    fn start(start: BridgeStart) -> Result<Self, String> {
        start.capture.validate()?;
        ensure_original_closed(original_is_running()?)?;
        let directory = installed_recorder()?;
        fs::create_dir_all(&start.capture.output_directory)
            .map_err(|error| format!("Could not open the clips folder: {error}"))?;
        let output_directory = start
            .capture
            .output_directory
            .canonicalize()
            .map_err(|error| error.to_string())?;
        library::validate_output_directory(&output_directory)?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|error| error.to_string())?;
        listener
            .set_nonblocking(true)
            .map_err(|error| error.to_string())?;
        let port = listener
            .local_addr()
            .map_err(|error| error.to_string())?
            .port();
        let token = own_token()?;
        let session_id = own_token()?;
        let protocol = Protocol::new(start, output_directory, session_id.to_string());
        let mut command = recorder_command(&directory, &library::app_data_dir().join("Recorder"))?;
        command
            .args([
                "--electronPort",
                &port.to_string(),
                "--environment",
                "production",
                "--wsComms",
                "--token",
                token.as_str(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if original_is_running()? {
            return Err(
                "Medal is running. Close it before starting its recording engine in Kidal.".into(),
            );
        }
        let mut child = command
            .spawn()
            .map_err(|error| format!("Could not start the installed Medal recorder: {error}"))?;
        let job = match CaptureJob::attach(&child) {
            Ok(job) => job,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "Could not set the recorder to stop when Kidal closes: {error}"
                ));
            }
        };
        Ok(Self {
            child,
            _job: job,
            listener,
            socket: None,
            token,
            protocol,
            created: Instant::now(),
        })
    }

    fn send(&mut self, message: Value) -> Result<(), String> {
        let socket = self
            .socket
            .as_mut()
            .ok_or_else(|| "The Medal recording engine is not connected yet.".to_owned())?;
        socket
            .send(Message::Text(message.to_string().into()))
            .map_err(|error| format!("Could not send a command to the recorder: {error}"))
    }

    fn step(
        &mut self,
        events: &mpsc::Sender<BridgeEvent>,
        commands: &mpsc::Sender<BridgeCommand>,
        active: &AtomicBool,
        capturing: &AtomicBool,
    ) -> Result<(), String> {
        if let Some(status) = self.child.try_wait().map_err(|error| error.to_string())? {
            return Err(format!("The Medal recording engine stopped ({status})."));
        }
        if !self.protocol.ready && self.created.elapsed() > Duration::from_secs(45) {
            return Err("The Medal recorder did not finish connecting. Kidal may need an update to work with this version of Medal.".into());
        }
        if self.socket.is_none() {
            match self.listener.accept() {
                Ok((stream, address)) if address.ip().is_loopback() => {
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .map_err(|error| error.to_string())?;
                    stream
                        .set_write_timeout(Some(Duration::from_secs(2)))
                        .map_err(|error| error.to_string())?;
                    if let Ok(mut socket) = accept_owned_connection(stream, self.token.as_str()) {
                        socket
                            .get_mut()
                            .set_read_timeout(Some(Duration::from_millis(40)))
                            .map_err(|error| error.to_string())?;
                        socket.set_config(|config| {
                            config.max_message_size = Some(4 * 1024 * 1024);
                            config.max_frame_size = Some(4 * 1024 * 1024);
                        });
                        self.socket = Some(socket);
                    }
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => {
                    return Err(format!("Could not accept the recorder connection: {error}"));
                }
            }
            return Ok(());
        }
        for _ in 0..24 {
            let message = match self.socket.as_mut().expect("connected socket").read() {
                Ok(Message::Text(text)) => Some(text.as_bytes().to_vec()),
                Ok(Message::Binary(bytes)) => Some(bytes.to_vec()),
                Ok(Message::Ping(bytes)) => {
                    self.socket
                        .as_mut()
                        .expect("connected socket")
                        .send(Message::Pong(bytes))
                        .map_err(|error| error.to_string())?;
                    None
                }
                Ok(Message::Close(_)) => {
                    return Err("The Medal recorder closed the connection.".into());
                }
                Ok(_) => None,
                Err(tungstenite::Error::Io(error))
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    break;
                }
                Err(error) => {
                    return Err(format!("Lost connection to the recorder: {error}"));
                }
            };
            let Some(message) = message else {
                continue;
            };
            let value: Value = serde_json::from_slice(&message)
                .map_err(|_| "The recorder sent an unsupported message.".to_owned())?;
            let outcome = self.protocol.handle(value)?;
            capturing.store(self.protocol.capturing, Ordering::SeqCst);
            for event in outcome.events {
                if matches!(event, BridgeEvent::Ready) {
                    active.store(true, Ordering::SeqCst);
                }
                let _ = events.send(event);
            }
            for reply in outcome.messages {
                self.send(reply)?;
            }
            if let Some(hardware_id) = outcome.hardware_id
                && let Some(user) = self.protocol.user.clone()
            {
                let sender = commands.clone();
                let session_id = self.protocol.session_id.clone();
                thread::spawn(move || {
                    let result = crate::auth::fetch_recorder_capabilities(
                        &user.user_id,
                        &user.key,
                        &hardware_id,
                    );
                    let _ = sender.send(BridgeCommand::Capabilities { session_id, result });
                });
            }
        }
        for event in self.protocol.flush_content(Instant::now()) {
            let _ = events.send(event);
        }
        Ok(())
    }
}

fn ensure_original_closed(running: bool) -> Result<(), String> {
    if running {
        Err("Close Medal and its recorder before starting the Medal engine in Kidal. Kidal has not changed your Medal installation.".into())
    } else {
        Ok(())
    }
}

fn accept_owned_connection(
    stream: TcpStream,
    expected: &str,
) -> Result<WebSocket<TcpStream>, String> {
    tungstenite::accept_hdr(stream, |request: &Request, response: Response| {
        if request.headers().contains_key("origin")
            || request
                .headers()
                .get("medal-recorder-token")
                .and_then(|value| value.to_str().ok())
                != Some(expected)
        {
            Err(tungstenite::http::Response::builder()
                .status(403)
                .body(Some("Unauthorized".into()))
                .expect("valid HTTP status"))
        } else {
            Ok(response)
        }
    })
    .map_err(|error| error.to_string())
}

impl Drop for BridgeSession {
    fn drop(&mut self) {
        if let Some(socket) = self.socket.as_mut() {
            let _ = socket.send(Message::Text(
                json!({"jsonrpc":"2.0","method":"shutdown","params":{}})
                    .to_string()
                    .into(),
            ));
        }
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            if !matches!(self.child.try_wait(), Ok(None)) {
                break;
            }
            thread::sleep(Duration::from_millis(40));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn own_token() -> Result<Zeroizing<String>, String> {
    let mut bytes = Zeroizing::new([0_u8; 32]);
    getrandom::fill(bytes.as_mut())
        .map_err(|error| format!("Could not create a secure local session: {error}"))?;
    Ok(Zeroizing::new(
        bytes.iter().map(|byte| format!("{byte:02x}")).collect(),
    ))
}

fn bridge_worker(
    requests: mpsc::Receiver<BridgeCommand>,
    commands: mpsc::Sender<BridgeCommand>,
    events: mpsc::Sender<BridgeEvent>,
    active: Arc<AtomicBool>,
    capturing: Arc<AtomicBool>,
) {
    let mut session: Option<BridgeSession> = None;
    loop {
        match requests.recv_timeout(Duration::from_millis(30)) {
            Ok(BridgeCommand::Start(start)) => {
                if session.is_some() {
                    continue;
                }
                let _ = events.send(BridgeEvent::Starting);
                match BridgeSession::start(*start) {
                    Ok(new_session) => {
                        session = Some(new_session);
                    }
                    Err(error) => {
                        let _ = events.send(BridgeEvent::Disconnected(error));
                    }
                }
            }
            Ok(BridgeCommand::Stop) => {
                if let Some(mut stopping) = session.take() {
                    stopping.protocol.finish_pending(&events);
                }
                active.store(false, Ordering::SeqCst);
                capturing.store(false, Ordering::SeqCst);
                let _ = events.send(BridgeEvent::Stopped);
            }
            Ok(BridgeCommand::Save) => {
                let result = match session.as_mut() {
                    Some(session) if session.protocol.ready && session.protocol.capturing => session.send(json!({"jsonrpc":"2.0","method":"executeInputAction","params":{"data":{"action":format!("clip;length={}",session.protocol.duration_seconds),"source":"desktopApp"}},"id":"rust-manual-clip"})),
                    _ => Err("Open a game and wait for Medal to start recording before saving a clip.".into()),
                };
                if let Err(error) = result {
                    let _ = events.send(BridgeEvent::Error(error));
                }
            }
            Ok(BridgeCommand::Capabilities { session_id, result }) => {
                if let Some(session) = session
                    .as_mut()
                    .filter(|session| session.protocol.session_id == session_id)
                {
                    let result = result.and_then(|jwt| session.send(json!({"jsonrpc":"2.0","method":"settings","params":{"settings":[{"key":"JWT","value":jwt.as_str(),"categoryId":null}]}})));
                    if let Err(error) = result {
                        let _ = events.send(BridgeEvent::Error(format!("Could not check which recording features your account supports: {error}")));
                    }
                }
            }
            Ok(BridgeCommand::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if let Some(current) = session.as_mut()
            && let Err(error) = current.step(&events, &commands, &active, &capturing)
        {
            if let Some(mut failed) = session.take() {
                failed.protocol.finish_pending(&events);
            }
            active.store(false, Ordering::SeqCst);
            capturing.store(false, Ordering::SeqCst);
            let _ = events.send(BridgeEvent::Disconnected(error));
        }
    }
    session.take();
    active.store(false, Ordering::SeqCst);
    capturing.store(false, Ordering::SeqCst);
}

struct PendingClip {
    location: Option<PathBuf>,
    first_seen: Instant,
    next_check: Instant,
    observed_size: Option<u64>,
    probe: Option<mpsc::Receiver<bool>>,
}

impl PendingClip {
    fn new(now: Instant) -> Self {
        Self {
            location: None,
            first_seen: now,
            next_check: now,
            observed_size: None,
            probe: None,
        }
    }

    fn update(&mut self, data: &Value, now: Instant) {
        if let Some(path) = data["clipLocation"].as_str().filter(|s| !s.is_empty()) {
            let path = PathBuf::from(path);
            if self.location.as_ref() != Some(&path) {
                self.location = Some(path);
                self.observed_size = None;
                self.probe = None;
                self.next_check = now;
            }
        }
    }

    fn ready_path(&mut self, root: &Path, now: Instant, slots: &mut usize) -> Option<PathBuf> {
        if now < self.next_check {
            return None;
        }
        self.next_check = now + Duration::from_millis(300);
        let location = self.location.as_ref()?;
        if !location.is_absolute() || !library::is_video(location) {
            return None;
        }
        let path = location.canonicalize().ok()?;
        if !path.starts_with(root) || !library::is_video(&path) {
            return None;
        }
        let file = path.metadata().ok()?;
        if !file.is_file() || file.len() == 0 || !library::available_locally(&file) {
            return None;
        }
        if self.observed_size.replace(file.len()) != Some(file.len()) {
            self.probe = None;
            return None;
        }
        if let Some(result) = &self.probe {
            match result.try_recv() {
                Ok(true) => {
                    self.probe = None;
                    return Some(path);
                }
                Err(mpsc::TryRecvError::Empty) => return None,
                _ => {
                    self.probe = None;
                    self.next_check = now + Duration::from_secs(2);
                    return None;
                }
            }
        }
        if *slots > 0 {
            *slots -= 1;
            let (send, receive) = mpsc::channel();
            self.probe = Some(receive);
            thread::spawn(move || {
                let _ = send.send(library::read_video_info(&path).is_ok());
            });
        }
        None
    }
}

struct Protocol {
    settings: Value,
    push_to_talk: bool,
    output_directory: PathBuf,
    user: Option<BridgeUser>,
    duration_seconds: u32,
    session_id: String,
    ready: bool,
    capturing: bool,
    hardware_requested: bool,
    pending_content: HashMap<String, PendingClip>,
    completed_content: HashMap<String, Instant>,
    emitted: HashSet<PathBuf>,
}

struct ProtocolOutcome {
    messages: Vec<Value>,
    events: Vec<BridgeEvent>,
    hardware_id: Option<String>,
}

impl Protocol {
    fn new(start: BridgeStart, output_directory: PathBuf, session_id: String) -> Self {
        let settings = native_settings(&start.capture, &start.hotkey);
        Self {
            settings,
            push_to_talk: start.capture.microphone.mode == MicMode::PushToTalk,
            output_directory,
            user: start.user,
            duration_seconds: start.capture.duration_seconds,
            session_id,
            ready: false,
            capturing: false,
            hardware_requested: false,
            pending_content: HashMap::new(),
            completed_content: HashMap::new(),
            emitted: HashSet::new(),
        }
    }

    fn handle(&mut self, message: Value) -> Result<ProtocolOutcome, String> {
        let mut outcome = ProtocolOutcome {
            messages: Vec::new(),
            events: Vec::new(),
            hardware_id: None,
        };
        if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Err("The recorder uses an unsupported protocol version.".into());
        }
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            if message["id"] == "rust-hardware" {
                let result = &message["result"];
                let data = result.get("data").unwrap_or(result);
                if let Some(id) = data
                    .as_str()
                    .filter(|id| !id.is_empty() && id.len() <= 2048)
                {
                    outcome.hardware_id = Some(id.to_owned());
                }
            } else if message["id"] == "rust-manual-clip" {
                if let Some(error) = message.get("error") {
                    outcome.events.push(BridgeEvent::Error(
                        error["message"]
                            .as_str()
                            .unwrap_or("The recorder could not save the clip.")
                            .to_owned(),
                    ));
                }
                if message["result"]["result"] == "fail" {
                    outcome.events.push(BridgeEvent::Error(
                        message["result"]["errorMessage"]
                            .as_str()
                            .unwrap_or("The recorder could not save the clip.")
                            .to_owned(),
                    ));
                }
            }
            return Ok(outcome);
        };
        let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
        let mut data = json!({});
        let mut supported = true;
        match method {
            "handshake" => {
                let versions = params["supportedVersions"].as_array();
                let accepts_one = params["preferredVersion"] == 1 || versions.is_some_and(|versions| versions.iter().any(|version| version == 1));
                if !accepts_one { return Err("The installed recorder requires an unsupported protocol version.".into()); }
                data = json!({"version":1,"capabilities":[]});
                if self.user.is_some() && !self.hardware_requested {
                    self.hardware_requested = true;
                    outcome.messages.push(json!({"jsonrpc":"2.0","method":"hardwareId","params":{},"id":"rust-hardware"}));
                }
            }
            "ping" => data = json!("pong"),
            "user" => data = self.user.as_ref().map(|user| json!({"userId":user.user_id,"userName":user.user_name,"key":user.key.as_str()})).unwrap_or(Value::Null),
            "recordingSettings" => {
                data = self.settings.clone();
            }
            "customGameSettings" => data = json!([]),
            "ldFlag" => data = Value::Null,
            "recordingReady" => {
                if !self.ready {
                    self.ready = true;
                    outcome.events.push(BridgeEvent::Ready);
                    outcome.messages.push(json!({"jsonrpc":"2.0","method":"suspendHotkeys","params":{"suspended":!self.push_to_talk}}));
                }
            }
            "gameStarted" => outcome.events.push(BridgeEvent::GameStarted { category_id: params["categoryId"].as_str().unwrap_or_default().to_owned(), name: params["categoryName"].as_str().unwrap_or("Game detected").to_owned() }),
            "gameEnded" => { self.capturing = false; outcome.events.push(BridgeEvent::GameEnded); }
            "captureStarted" => self.capturing = true,
            "captureStopped" => self.capturing = false,
            "contentCreate" | "contentUpdate" => {
                if let Some(uuid) = params["uuid"].as_str().filter(|id| !id.is_empty() && id.len() <= 256) {
                    data = json!({"uuid":uuid,"contentId":null});
                    let now = Instant::now();
                    if self.pending_content.len() >= 512 && !self.pending_content.contains_key(uuid)
                        && let Some(oldest) = self.pending_content.iter().min_by_key(|(_, clip)| clip.first_seen).map(|(key, _)| key.clone()) {
                        self.pending_content.remove(&oldest);
                    }
                    if !self.completed_content.contains_key(uuid) {
                        let clip = self.pending_content.entry(uuid.to_owned()).or_insert_with(|| PendingClip::new(now));
                        clip.update(&params, now);
                    }
                    outcome.events.extend(self.flush_content(now));
                } else {
                    supported = false;
                }
            }
            "contentDelete" | "contentFailed" => {
                if let Some(uuid) = params["uuid"].as_str() {
                    self.pending_content.remove(uuid);
                    self.completed_content.insert(uuid.to_owned(), Instant::now());
                }
                if method == "contentFailed" {
                    outcome.events.push(BridgeEvent::Error(format!("Medal could not save a clip: {}",params["errorType"].as_str().unwrap_or("recording error"))));
                }
            }
            "recorderError" => outcome.events.push(BridgeEvent::Error(format!("Medal recording engine error: {}",params["type"].as_str().unwrap_or("recording error")))),
            "requestAdmin" => outcome.events.push(BridgeEvent::Error("Run Kidal as administrator to record this game with the Medal engine.".into())),
            "targetProcess" => { supported = false; }
            "setKV" | "diskSpace" | "contentUpdateDuration" | "gameServerStarted" | "gameMatchStarted" | "gameMatchEnded" | "subgameStarted" | "subgameEnded" | "fallbackEncoder" | "voiceCommandDetected" | "hotkeyCaptureState" | "hotkeyCaptured" | "hotkeyCaptureRejected" | "hotkeyCaptureCancelled" | "liveStreamingState" | "gameState" | "overlaySize" | "overlayEnabled" | "overlayShow" | "callback" | "steamGamesInLibrary" | "track" | "hardwareInfo" | "environment" | "gameAudioOnlyEnabled" | "overlayInjected" => {}
            _ => supported = false,
        }
        if let Some(id) = message.get("id") {
            let response = if supported {
                json!({"jsonrpc":"2.0","id":id,"result":{"result":"success","errorMessage":null,"data":data}})
            } else {
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"This client does not support the requested method"}})
            };
            outcome.messages.insert(0, response);
        }
        Ok(outcome)
    }

    fn finish_pending(&mut self, events: &mpsc::Sender<BridgeEvent>) {
        let until = Instant::now() + Duration::from_secs(3);
        while self
            .pending_content
            .values()
            .any(|clip| clip.location.is_some())
            && Instant::now() < until
        {
            for event in self.flush_content(Instant::now()) {
                let _ = events.send(event);
            }
            thread::sleep(Duration::from_millis(40));
        }
    }

    fn flush_content(&mut self, now: Instant) -> Vec<BridgeEvent> {
        let mut events = Vec::new();
        let mut slots = 2_usize.saturating_sub(
            self.pending_content
                .values()
                .filter(|clip| clip.probe.is_some())
                .count(),
        );
        self.completed_content.retain(|_, finished| {
            now.saturating_duration_since(*finished) < Duration::from_secs(300)
        });
        self.pending_content.retain(|uuid, clip| {
            if let Some(path) = clip.ready_path(&self.output_directory, now, &mut slots) {
                if self.emitted.insert(path.clone()) {
                    events.push(BridgeEvent::Saved { path });
                }
                self.completed_content.insert(uuid.clone(), now);
                return false;
            }
            now.duration_since(clip.first_seen) < Duration::from_secs(60)
        });
        while self.completed_content.len() > 1024 {
            if let Some(oldest) = self
                .completed_content
                .iter()
                .min_by_key(|(_, time)| *time)
                .map(|(key, _)| key.clone())
            {
                self.completed_content.remove(&oldest);
            }
        }
        events
    }
}

fn encoder_clip_folder<'a>(output: &'a Path, medal_clips: Option<&Path>) -> &'a Path {
    if Some(output) == medal_clips {
        output.parent().unwrap_or(output)
    } else {
        output
    }
}

fn native_settings(capture: &CaptureSettings, hotkey: &str) -> Value {
    let height = if capture.height == 0 {
        1080
    } else {
        capture.height
    };
    let width = height * 16 / 9 / 2 * 2;
    let hotkey = hotkey
        .replace("Mayús", "SHIFT")
        .replace("Mayus", "SHIFT")
        .to_uppercase();
    let microphone = &capture.microphone;
    let push_to_talk = microphone.mode == MicMode::PushToTalk;
    let binding = if push_to_talk {
        json!({"action":"ptt_hold", "device":"keyboard", "type":"hold",
               "inputs":microphone.hotkey.label().replace(" + ", "+").to_uppercase()})
    } else {
        json!({"action":format!("clip;length={}",capture.duration_seconds),"device":"keyboard","type":"short_press","inputs":hotkey})
    };
    let entries = [
        (
            "ClipFolder",
            json!(encoder_clip_folder(
                &capture.output_directory,
                library::medal_clip_directory().as_deref()
            )),
        ),
        ("Resolution", json!({"width":width,"height":height})),
        ("TargetFPS", json!(capture.fps)),
        ("Bitrate", json!(capture.bitrate_mbps)),
        ("Encoder", json!("GPU")),
        ("Codec", json!("H264")),
        ("SelectedGPUDevice", json!("Auto")),
        ("RecordingEnabled", json!(true)),
        ("FullSessionMode", json!(false)),
        ("InMemoryBuffer", json!(true)),
        ("ScreenCaptureEnabled", json!(false)),
        ("PreferGameCapture", json!(true)),
        ("ShowOverlay", json!(false)),
        ("ShowCursor", json!(false)),
        ("MicEnabled", json!(microphone.enabled())),
        (
            "SelectedMicDevice",
            json!(microphone.device.as_deref().unwrap_or("Auto")),
        ),
        ("MicSoundGain", json!(microphone.volume)),
        ("PushToTalkEnabled", json!(push_to_talk)),
        ("MultipleAudioTracks", json!(false)),
        ("GameAudioOnly", json!(false)),
        (
            "AudioModeConfig",
            json!({"type":"allPcAudio","micEnabled":microphone.enabled(),"pcAudioEnabled":capture.capture_audio,"volume":100,"devices":if capture.capture_audio {json!([{"name":"Auto","enabled":true}])} else {json!([])}}),
        ),
        (
            "SelectedAudioDevices",
            if capture.capture_audio {
                json!(["Auto"])
            } else {
                json!([])
            },
        ),
        ("Hotkeys", json!({"hotkeys":[binding]})),
        ("ICYMIEnabled", json!(false)),
        ("GlobalSoundAlerts", json!(false)),
        ("LiveStreamingEnabled", json!(false)),
        ("VoiceClippingEnabled", json!(false)),
        ("GameControlsCollectionEnabled", json!(false)),
        ("ProfileRecommendationServicesEnabled", json!(false)),
    ];
    Value::Array(
        entries
            .into_iter()
            .map(|(key, value)| json!({"key":key,"value":value,"categoryId":null}))
            .collect(),
    )
}
