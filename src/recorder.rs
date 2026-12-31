#[cfg(windows)]
mod embedded;

use crate::audio_router::{AudioBuffer, CAPTURE_STALL};
use crate::audio_sources::{AudioSource, default_sources, track_labels, validate_sources};
use crate::library::{ffmpeg_program, hidden_command, publish_clip, run_media_command};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const AUDIO_SUPPORTED: bool = true;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureDisplay {
    left: i32,
    top: i32,
    pub width: u32,
    pub height: u32,
}

#[cfg(windows)]
pub fn capture_displays() -> Vec<CaptureDisplay> {
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
    use windows::core::BOOL;

    unsafe extern "system" fn collect_display(
        _: HMONITOR,
        _: HDC,
        rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let displays = unsafe { &mut *(data.0 as *mut Vec<CaptureDisplay>) };
        let rect = unsafe { *rect };
        if rect.right > rect.left && rect.bottom > rect.top {
            displays.push(CaptureDisplay {
                left: rect.left,
                top: rect.top,
                width: rect.right.abs_diff(rect.left),
                height: rect.bottom.abs_diff(rect.top),
            });
        }
        BOOL(1)
    }

    let mut displays = Vec::<CaptureDisplay>::new();
    let data = LPARAM((&mut displays as *mut Vec<CaptureDisplay>) as isize);
    if !unsafe { EnumDisplayMonitors(None, None, Some(collect_display), data) }.as_bool() {
        return Vec::new();
    }
    displays.sort_by_key(|display| {
        (
            display.left != 0 || display.top != 0,
            display.left,
            display.top,
        )
    });
    displays.dedup();
    displays
}

#[cfg(not(windows))]
pub fn capture_displays() -> Vec<CaptureDisplay> {
    Vec::new()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptureSettings {
    pub output_directory: PathBuf,
    pub duration_seconds: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_mbps: u32,
    pub display_index: u32,
    pub capture_audio: bool,
    pub separate_audio: bool,
    pub audio_sources: Vec<AudioSource>,
    pub microphone: crate::microphone::MicrophoneSettings,
}

impl Default for CaptureSettings {
    fn default() -> Self {
        Self {
            output_directory: crate::library::default_clip_directory(),
            duration_seconds: Self::DEFAULT_DURATION,
            height: Self::DEFAULT_HEIGHT,
            fps: Self::DEFAULT_FPS,
            bitrate_mbps: Self::DEFAULT_BITRATE,
            display_index: 0,
            capture_audio: true,
            separate_audio: true,
            audio_sources: default_sources(),
            microphone: Default::default(),
        }
    }
}

impl CaptureSettings {
    pub(crate) const DEFAULT_DURATION: u32 = 30;
    pub(crate) const DEFAULT_HEIGHT: u32 = 720;
    pub(crate) const DEFAULT_FPS: u32 = 30;
    pub(crate) const DEFAULT_BITRATE: u32 = 25;
    pub(crate) const DURATIONS: [u32; 4] = [15, 30, 60, 120];

    pub(crate) fn has_audio(&self) -> bool {
        self.capture_audio || self.microphone.enabled()
    }

    fn separate_tracks(&self) -> bool {
        self.capture_audio && self.separate_audio
    }

    pub(crate) fn audio_labels(&self) -> Vec<String> {
        if self.separate_tracks() {
            let mut labels = track_labels(&self.audio_sources);
            if self.microphone.enabled() {
                labels.push("Microphone".into());
            }
            labels
        } else if self.microphone.enabled() {
            vec![
                if self.capture_audio {
                    "System + Microphone"
                } else {
                    "Microphone"
                }
                .into(),
            ]
        } else {
            Vec::new()
        }
    }

    pub(crate) fn recommended_bitrate(height: u32, fps: u32) -> u32 {
        match (height, fps) {
            (0..=1080, _) => Self::DEFAULT_BITRATE,
            (1081..=1440, 30) => 40,
            (1081..=1440, _) => 60,
            (_, 30) => 60,
            _ => 80,
        }
    }

    pub(crate) fn peak_bitrate(&self) -> u32 {
        (self.bitrate_mbps * 3 / 2).min(80)
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        if !Self::DURATIONS.contains(&self.duration_seconds) {
            return Err("Choose a clip length of 15, 30, 60, or 120 seconds.".into());
        }
        if ![0, 720, 1080, 1440, 2160].contains(&self.height) {
            return Err("Choose a supported resolution.".into());
        }
        if ![30, 60].contains(&self.fps) {
            return Err("Choose 30 or 60 FPS.".into());
        }
        if !(2..=80).contains(&self.bitrate_mbps) {
            return Err("Bitrate must be between 2 and 80 Mbps.".into());
        }
        self.microphone.validate()?;
        if self.separate_tracks() {
            validate_sources(&self.audio_sources)?;
        }
        crate::library::validate_output_directory(&self.output_directory)
    }
}

#[derive(Debug)]
pub enum RecorderEvent {
    Starting,
    Recovering {
        delay_seconds: u64,
        encoder_error: Option<String>,
    },
    Started {
        encoder: String,
    },
    Stopped,
    Saved(PathBuf),
    Error(String),
}

const MAX_SAVES: u32 = 4;

enum RecorderCommand {
    Start(CaptureSettings),
    Stop,
    Save(Instant),
    QueueFull,
    Shutdown,
}

pub struct Recorder {
    commands: mpsc::Sender<RecorderCommand>,
    events: mpsc::Receiver<RecorderEvent>,
    active: Arc<AtomicBool>,
    saving: Arc<AtomicU32>,
    buffered: Arc<AtomicU32>,
    worker: Option<JoinHandle<()>>,
}

impl Default for Recorder {
    fn default() -> Self {
        Self::new()
    }
}

impl Recorder {
    pub fn new() -> Self {
        let (commands_tx, commands_rx) = mpsc::channel();
        let (events_tx, events_rx) = mpsc::channel();
        let active = Arc::new(AtomicBool::new(false));
        let saving = Arc::new(AtomicU32::new(0));
        let buffered = Arc::new(AtomicU32::new(0));
        let worker_active = active.clone();
        let worker_saving = saving.clone();
        let worker_buffered = buffered.clone();
        let worker = thread::spawn(move || {
            recording_worker(
                commands_rx,
                events_tx,
                worker_active,
                worker_saving,
                worker_buffered,
            );
        });
        Self {
            commands: commands_tx,
            events: events_rx,
            active,
            saving,
            buffered,
            worker: Some(worker),
        }
    }

    pub fn start(&self, settings: CaptureSettings) {
        let _ = self.commands.send(RecorderCommand::Start(settings));
    }

    pub fn stop(&self) {
        let _ = self.commands.send(RecorderCommand::Stop);
    }

    fn queue_save(commands: &mpsc::Sender<RecorderCommand>, saving: &AtomicU32) -> bool {
        let triggered_at = Instant::now();
        if saving
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < MAX_SAVES).then_some(n + 1)
            })
            .is_err()
        {
            let _ = commands.send(RecorderCommand::QueueFull);
            return false;
        }
        if commands.send(RecorderCommand::Save(triggered_at)).is_err() {
            saving.fetch_sub(1, Ordering::SeqCst);
            return false;
        }
        true
    }

    pub fn save_clip(&self) -> bool {
        let active = self.is_active();
        Self::queue_save(&self.commands, &self.saving) && active
    }

    pub fn save_trigger(&self) -> Box<dyn Fn() -> bool + Send> {
        let commands = self.commands.clone();
        let saving = self.saving.clone();
        let active = self.active.clone();
        Box::new(move || {
            let recording = active.load(Ordering::SeqCst);
            Self::queue_save(&commands, &saving) && recording
        })
    }

    pub fn can_queue_save(&self) -> bool {
        self.saving.load(Ordering::SeqCst) < MAX_SAVES
    }

    pub fn poll_events(&self) -> Vec<RecorderEvent> {
        self.events.try_iter().collect()
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    pub fn is_saving(&self) -> bool {
        self.saving.load(Ordering::SeqCst) != 0
    }

    pub fn buffered_seconds(&self) -> u32 {
        self.buffered.load(Ordering::SeqCst)
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.commands.send(RecorderCommand::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct ActiveExport {
    first_segment: u64,
    worker: JoinHandle<()>,
}

enum CaptureBackend {
    Process {
        child: Child,
        _job: CaptureJob,
    },
    #[cfg(windows)]
    Embedded(embedded::Session),
}

struct CaptureSession {
    backend: CaptureBackend,
    audio: Option<AudioCapture>,
    directory: PathBuf,
    ffmpeg: PathBuf,
    settings: CaptureSettings,
    encoder: String,
    export: Option<ActiveExport>,
    started_at: Instant,
}

enum BufferHealth {
    Ready(u32),
    Recover { encoder_error: Option<String> },
}

struct PendingRestart {
    at: Instant,
    settings: CaptureSettings,
    reduce_load: bool,
}

struct AudioSpec {
    device: cpal::Device,
    config: cpal::SupportedStreamConfig,
}

struct AudioCapture {
    stop: Arc<AtomicBool>,
    buffer: Arc<AudioBuffer>,
    error: Arc<Mutex<Option<String>>>,
    thread: Option<JoinHandle<()>>,
}

impl AudioSpec {
    fn system_output() -> Result<Self, String> {
        use cpal::traits::{DeviceTrait, HostTrait};
        let host = cpal::default_host();
        let device = host.default_output_device().ok_or_else(|| {
            "No audio output device found. Turn off audio to record video only.".to_owned()
        })?;
        let config = device
            .default_output_config()
            .map_err(|error| format!("Could not read the system audio settings: {error}"))?;
        Ok(Self { device, config })
    }
}

#[derive(Clone, Copy, Debug)]
struct AudioLayout {
    rate: u32,
    desktop_channels: usize,
    microphone: bool,
    separate: bool,
}

impl AudioLayout {
    fn new(settings: &CaptureSettings, system: Option<(u32, usize)>) -> Self {
        let (rate, desktop_channels) = if settings.separate_tracks() {
            (
                crate::process_audio::SAMPLE_RATE,
                (settings.audio_sources.len() + 1) * 2,
            )
        } else {
            system.unwrap_or((crate::process_audio::SAMPLE_RATE, 0))
        };
        Self {
            rate,
            desktop_channels,
            microphone: settings.microphone.enabled(),
            separate: settings.separate_tracks(),
        }
    }

    fn channels(self) -> usize {
        self.desktop_channels + if self.microphone { 2 } else { 0 }
    }
}

impl AudioSpec {
    fn start_loopback(
        &self,
        buffer: Arc<AudioBuffer>,
        error: Arc<Mutex<Option<String>>>,
    ) -> Result<cpal::Stream, String> {
        use cpal::traits::StreamTrait;
        let config = self.config.config();
        let stream = match self.config.sample_format() {
            cpal::SampleFormat::F32 => build_loopback::<f32>(&self.device, &config, buffer, error),
            cpal::SampleFormat::I16 => build_loopback::<i16>(&self.device, &config, buffer, error),
            cpal::SampleFormat::I32 => build_loopback::<i32>(&self.device, &config, buffer, error),
            cpal::SampleFormat::F64 => build_loopback::<f64>(&self.device, &config, buffer, error),
            other => Err(format!("Unsupported audio format: {other:?}.")),
        }?;
        stream
            .play()
            .map_err(|error| format!("Could not start system audio capture: {error}"))?;
        Ok(stream)
    }
}

impl AudioCapture {
    fn start(
        spec: Option<AudioSpec>,
        layout: AudioLayout,
        settings: &CaptureSettings,
        mut stdin: impl Write + Send + 'static,
        started_at: Instant,
    ) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let error = Arc::new(Mutex::new(None));
        let worker_stop = stop.clone();
        let worker_error = error.clone();
        let microphone = settings.microphone.clone();
        let sources = settings.audio_sources.clone();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let timeline = Arc::new(
            AudioBuffer::at(layout.rate as usize, layout.channels(), started_at)
                .with_capture_levels(layout.desktop_channels, layout.separate),
        );
        let buffer = timeline.clone();
        let thread = thread::Builder::new()
            .name("kidal-audio".into())
            .spawn(move || {
                let streams = (|| {
                    let mic = if layout.microphone {
                        Some(crate::microphone::start(
                            &microphone,
                            buffer.clone(),
                            layout.desktop_channels,
                            layout.rate,
                            worker_error.clone(),
                        )?)
                    } else {
                        None
                    };
                    let desktop = spec
                        .as_ref()
                        .map(|spec| spec.start_loopback(buffer.clone(), worker_error.clone()))
                        .transpose()?;
                    Ok((desktop, mic))
                })();
                let _streams = match streams {
                    Ok(streams) => streams,
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                        return;
                    }
                };
                if ready_tx.send(Ok(())).is_err() {
                    return;
                }
                let result = if layout.separate {
                    crate::audio_router::record(stdin, worker_stop, buffer, sources)
                } else {
                    buffer.write_to(&mut stdin, &worker_stop, || Ok(()))
                };
                if let Err(message) = result {
                    set_audio_error(&worker_error, message);
                }
            })
            .map_err(|error| format!("Could not start audio capture: {error}"))?;
        match ready_rx.recv_timeout(Duration::from_secs(4)) {
            Ok(Ok(())) => Ok(Self {
                stop,
                buffer: timeline,
                error,
                thread: Some(thread),
            }),
            Ok(Err(error)) => {
                stop.store(true, Ordering::SeqCst);
                let _ = thread.join();
                Err(error)
            }
            Err(error) => {
                stop.store(true, Ordering::SeqCst);
                Err(format!("The audio device is not responding: {error}"))
            }
        }
    }

    fn take_error(&self) -> Option<String> {
        self.error.lock().ok().and_then(|mut error| error.take())
    }
}

impl Drop for AudioCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn set_audio_error(target: &Arc<Mutex<Option<String>>>, error: String) {
    if let Ok(mut slot) = target.lock()
        && slot.is_none()
    {
        *slot = Some(error);
    }
}

fn build_loopback<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    buffer: Arc<AudioBuffer>,
    error: Arc<Mutex<Option<String>>>,
) -> Result<cpal::Stream, String>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    use cpal::traits::DeviceTrait;
    let channels = config.channels as usize;
    let rate = u64::from(config.sample_rate.0);
    device
        .build_input_stream::<T, _, _>(
            config,
            move |data, info| {
                let timestamp = info
                    .timestamp()
                    .capture
                    .duration_since(&cpal::StreamInstant::new(0, 0))
                    .filter(|value| !value.is_zero())
                    .map(|value| (value.as_nanos() / 100) as u64)
                    .unwrap_or_else(|| {
                        let frames = (data.len() / channels) as u64;
                        crate::process_audio::qpc_100ns()
                            .saturating_sub(frames * crate::process_audio::TICKS_PER_SECOND / rate)
                    });
                buffer.mix(timestamp, 0, channels, data);
            },
            move |stream_error| {
                set_audio_error(
                    &error,
                    format!("The audio device disconnected: {stream_error}"),
                );
            },
            None,
        )
        .map_err(|error| format!("Could not capture system audio with WASAPI: {error}"))
}

#[cfg(windows)]
pub(crate) struct CaptureJob(windows::Win32::Foundation::HANDLE);

#[cfg(not(windows))]
pub(crate) struct CaptureJob;

impl CaptureJob {
    pub(crate) fn attach(child: &Child) -> Result<Self, String> {
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows::Win32::Foundation::HANDLE;
            use windows::Win32::System::JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject,
            };
            unsafe {
                let job = Self(
                    CreateJobObjectW(None, windows::core::PCWSTR::null())
                        .map_err(|error| error.to_string())?,
                );
                let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    &limits as *const _ as *const std::ffi::c_void,
                    std::mem::size_of_val(&limits) as u32,
                )
                .map_err(|error| error.to_string())?;
                AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle()))
                    .map_err(|error| error.to_string())?;
                Ok(job)
            }
        }
        #[cfg(not(windows))]
        {
            let _ = child;
            Ok(Self)
        }
    }
}

#[cfg(windows)]
impl Drop for CaptureJob {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

impl Drop for CaptureSession {
    fn drop(&mut self) {
        if let Some(audio) = self.audio.as_ref() {
            audio.stop.store(true, Ordering::SeqCst);
        }
        match &mut self.backend {
            #[cfg(windows)]
            CaptureBackend::Embedded(capture) => capture.shutdown(),
            CaptureBackend::Process { child, .. } => {
                if self.audio.is_some() {
                    let _ = child.kill();
                } else if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(b"q\n");
                }
                let until = Instant::now() + Duration::from_secs(2);
                loop {
                    match child.try_wait() {
                        Ok(Some(_)) | Err(_) => break,
                        Ok(None) if Instant::now() < until => {
                            thread::sleep(Duration::from_millis(40))
                        }
                        Ok(None) => {
                            let _ = child.kill();
                            break;
                        }
                    }
                }
                let _ = child.wait();
            }
        }
        self.audio.take();
        if let Some(export) = self.export.take() {
            let _ = export.worker.join();
        }
        remove_owned_session(&self.directory);
    }
}

impl CaptureSession {
    fn update_buffer(&mut self, saving: bool) -> Result<BufferHealth, String> {
        match &mut self.backend {
            #[cfg(windows)]
            CaptureBackend::Embedded(capture) => {
                if let Err(message) = capture.check() {
                    return Ok(BufferHealth::Recover {
                        encoder_error: Some(message),
                    });
                }
            }
            CaptureBackend::Process { child, .. } => {
                if let Some(status) = child
                    .try_wait()
                    .map_err(|error| format!("Could not check the recorder status: {error}"))?
                {
                    let detail = last_error(&self.directory.join("capture.log"));
                    return Err(format!("Recording stopped ({status}). {detail}"));
                }
            }
        }
        if let Some(audio) = &self.audio {
            if let Some(error) = audio.take_error() {
                return Err(error);
            }
            if audio.buffer.is_stalled() {
                return Ok(BufferHealth::Recover {
                    encoder_error: None,
                });
            }
        }
        let segments = completed_segments(&self.directory, false)?;
        if replay_is_behind(&segments, self.started_at.elapsed()) {
            return Ok(BufferHealth::Recover {
                encoder_error: None,
            });
        }
        let limit = self.settings.duration_seconds;
        let keep = limit as usize + 3;
        let protected = self
            .export
            .as_ref()
            .filter(|_| saving)
            .map(|job| job.first_segment);
        for path in segments.iter().take(segments.len().saturating_sub(keep)) {
            if protected.is_some_and(|first| segment_number(path).is_some_and(|id| id >= first)) {
                break;
            }
            if let Err(error) = fs::remove_file(path)
                && error.kind() != std::io::ErrorKind::NotFound
                && segments.len() > keep + 10
            {
                return Err(format!("Could not free up replay buffer space: {error}"));
            }
        }
        Ok(BufferHealth::Ready(
            continuous_tail(&segments, limit as usize).len() as u32,
        ))
    }

    fn save_clip(
        &mut self,
        triggered_at: Instant,
        events: mpsc::Sender<RecorderEvent>,
        saving: Arc<AtomicU32>,
    ) -> Result<(), String> {
        let name = format!(
            "Clip {}.mp4",
            (chrono::Local::now() - triggered_at.elapsed()).format("%Y-%m-%d %H-%M-%S-%6f")
        );
        let destination = self.settings.output_directory.join(name);
        let elapsed = triggered_at
            .checked_duration_since(self.started_at)
            .ok_or_else(|| "Capture was restarting when you saved. Please try again.".to_owned())?;
        let window = ReplayWindow::at(elapsed, self.settings.duration_seconds, self.settings.fps)?;
        let segments = window.wait_for_segments(&self.directory, elapsed)?;
        let ffmpeg = self.ffmpeg.clone();
        let directory = self.directory.clone();
        let labels = self.settings.audio_labels();
        if let Some(previous) = self.export.take() {
            let _ = previous.worker.join();
        }
        let export = thread::Builder::new()
            .name("kidal-clip-export".into())
            .spawn(move || {
                let event = match export_segments(
                    &ffmpeg,
                    &directory,
                    &segments,
                    &destination,
                    &labels,
                    window,
                ) {
                    Ok(()) => RecorderEvent::Saved(destination),
                    Err(error) => RecorderEvent::Error(error),
                };
                saving.fetch_sub(1, Ordering::SeqCst);
                let _ = events.send(event);
            })
            .map_err(|error| format!("Could not start saving the clip: {error}"))?;
        self.export = Some(ActiveExport {
            first_segment: window.first_segment,
            worker: export,
        });
        Ok(())
    }
}

fn recording_worker(
    commands: mpsc::Receiver<RecorderCommand>,
    events: mpsc::Sender<RecorderEvent>,
    active: Arc<AtomicBool>,
    saving: Arc<AtomicU32>,
    buffered: Arc<AtomicU32>,
) {
    let mut session: Option<CaptureSession> = None;
    let mut restart: Option<PendingRestart> = None;
    let mut retry_delay = 0u64;
    let start = |settings, reduce_load| {
        let _ = events.send(RecorderEvent::Starting);
        match start_session(settings, reduce_load) {
            Ok(new_session) => {
                active.store(true, Ordering::SeqCst);
                let _ = events.send(RecorderEvent::Started {
                    encoder: new_session.encoder.clone(),
                });
                Some(new_session)
            }
            Err(error) => {
                let _ = events.send(RecorderEvent::Error(error));
                None
            }
        }
    };
    loop {
        match commands.recv_timeout(Duration::from_millis(150)) {
            Ok(RecorderCommand::Start(settings)) => {
                if session.is_some() {
                    continue;
                }
                restart = None;
                retry_delay = 0;
                session = start(settings, false);
            }
            Ok(RecorderCommand::Stop) => {
                restart = None;
                active.store(false, Ordering::SeqCst);
                buffered.store(0, Ordering::SeqCst);
                session.take();
                let _ = events.send(RecorderEvent::Stopped);
            }
            Ok(RecorderCommand::Save(_)) if restart.is_some() => {
                saving.fetch_sub(1, Ordering::SeqCst);
            }
            Ok(RecorderCommand::Save(triggered_at)) => {
                let result = session
                    .as_mut()
                    .ok_or_else(|| "Start recording before saving a clip.".to_owned())
                    .and_then(|current| {
                        current.save_clip(triggered_at, events.clone(), saving.clone())
                    });
                if let Err(error) = result {
                    saving.fetch_sub(1, Ordering::SeqCst);
                    let _ = events.send(RecorderEvent::Error(error));
                }
            }
            Ok(RecorderCommand::QueueFull) => {
                let _ = events.send(RecorderEvent::Error(
                    "Four clips are already saving. Wait a moment and try again.".into(),
                ));
            }
            Ok(RecorderCommand::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if restart
            .as_ref()
            .is_some_and(|pending| Instant::now() >= pending.at)
            && let Some(pending) = restart.take()
        {
            session = start(pending.settings, pending.reduce_load);
        }
        if let Some(current) = session.as_mut() {
            match current.update_buffer(saving.load(Ordering::SeqCst) != 0) {
                Ok(BufferHealth::Ready(seconds)) => buffered.store(seconds, Ordering::SeqCst),
                Ok(BufferHealth::Recover { encoder_error }) => {
                    let settings = current.settings.clone();
                    if current.started_at.elapsed() >= Duration::from_secs(30) {
                        retry_delay = 0;
                    }
                    active.store(false, Ordering::SeqCst);
                    buffered.store(0, Ordering::SeqCst);
                    restart = Some(PendingRestart {
                        at: Instant::now() + Duration::from_secs(retry_delay),
                        settings,
                        reduce_load: encoder_error.is_some() || retry_delay > 0,
                    });
                    let _ = events.send(RecorderEvent::Recovering {
                        delay_seconds: retry_delay,
                        encoder_error,
                    });
                    retry_delay = (retry_delay * 2).clamp(1, 15);
                    session.take();
                }
                Err(error) => {
                    active.store(false, Ordering::SeqCst);
                    buffered.store(0, Ordering::SeqCst);
                    let _ = events.send(RecorderEvent::Error(error));
                    session.take();
                }
            }
        }
    }
    session.take();
    active.store(false, Ordering::SeqCst);
    saving.store(0, Ordering::SeqCst);
}

fn new_session_directory() -> Result<PathBuf, String> {
    let root = std::env::temp_dir().join("MedalRust");
    fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_nanos();
    let directory = root.join(format!("replay-{}-{nanos}", std::process::id()));
    fs::create_dir(&directory).map_err(|error| error.to_string())?;
    Ok(directory)
}

fn remove_owned_session(directory: &Path) {
    let expected_parent = std::env::temp_dir().join("MedalRust");
    let Ok(parent) = expected_parent.canonicalize() else {
        return;
    };
    let Ok(resolved) = directory.canonicalize() else {
        return;
    };
    if resolved.parent() != Some(parent.as_path())
        || !resolved
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("replay-"))
    {
        return;
    }
    if let Ok(entries) = fs::read_dir(&resolved) {
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_file()) {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if is_segment_name(&name)
                    || ["capture.log", "concat.ffconcat"].contains(&name.as_ref())
                {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }
    let _ = fs::remove_dir(&resolved);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CaptureMode {
    Nvenc,
    NvencBasic,
    NvencGdi,
    Software,
}

impl CaptureMode {
    fn desktop_duplication(self) -> bool {
        matches!(self, Self::Nvenc | Self::NvencBasic)
    }

    fn input_rate(self, fps: u32) -> u32 {
        if self == Self::Nvenc { fps * 2 } else { fps }
    }

    fn frame_filter(self, fps: u32) -> Option<String> {
        (self == Self::Nvenc).then(|| format!("fps=fps={fps}:round=near"))
    }
}

fn capture_audio_layout(
    settings: &CaptureSettings,
) -> Result<(Option<AudioSpec>, AudioLayout), String> {
    let spec = if settings.capture_audio && !settings.separate_audio {
        Some(AudioSpec::system_output()?)
    } else {
        None
    };
    let layout = AudioLayout::new(
        settings,
        spec.as_ref().map(|spec| {
            (
                spec.config.sample_rate().0,
                usize::from(spec.config.channels()),
            )
        }),
    );
    Ok((spec, layout))
}

#[cfg(windows)]
fn start_embedded(settings: &CaptureSettings, runtime: &Path) -> Result<CaptureSession, String> {
    let (spec, layout) = capture_audio_layout(settings)?;
    let directory = new_session_directory()?;
    let result = (|| {
        let (capture, sink, started_at) =
            embedded::Session::start(runtime, &directory, settings, layout)?;
        let audio = if settings.has_audio() {
            Some(AudioCapture::start(
                spec, layout, settings, sink, started_at,
            )?)
        } else {
            None
        };
        let mut session = CaptureSession {
            backend: CaptureBackend::Embedded(capture),
            audio,
            directory: directory.clone(),
            ffmpeg: ffmpeg_program(),
            settings: settings.clone(),
            encoder: "NVIDIA NVENC · In-app capture".into(),
            export: None,
            started_at,
        };
        let until = Instant::now() + CAPTURE_STALL;
        while Instant::now() < until {
            match session.update_buffer(false)? {
                BufferHealth::Ready(0) => thread::sleep(Duration::from_millis(50)),
                BufferHealth::Ready(_) => return Ok(session),
                BufferHealth::Recover {
                    encoder_error: Some(error),
                } => return Err(error),
                BufferHealth::Recover {
                    encoder_error: None,
                } => break,
            }
        }
        Err("The internal recorder did not produce video in time.".into())
    })();
    if result.is_err() {
        remove_owned_session(&directory);
    }
    result
}

fn start_session(settings: CaptureSettings, reduce_load: bool) -> Result<CaptureSession, String> {
    settings.validate()?;
    let ffmpeg = ffmpeg_program();
    let displays = capture_displays();
    let display = displays
        .get(settings.display_index as usize)
        .ok_or_else(|| "The selected display is unavailable. Choose another display.".to_owned())?;
    fs::create_dir_all(&settings.output_directory)
        .map_err(|error| format!("Could not open the clips folder: {error}"))?;
    let mut failures = Vec::new();
    #[cfg(windows)]
    if !reduce_load
        && settings.display_index == 0
        && display.width.is_multiple_of(2)
        && display.height.is_multiple_of(2)
        && let Ok(exe) = std::env::current_exe()
        && let Some(base) = exe.parent()
    {
        let runtime = base.join("capture").join("kidal_capture.dll");
        if runtime.is_file() {
            match start_embedded(&settings, &runtime) {
                Ok(session) => return Ok(session),
                Err(message) => failures.push(message),
            }
        }
    }
    for mode in [
        CaptureMode::Nvenc,
        CaptureMode::NvencBasic,
        CaptureMode::NvencGdi,
        CaptureMode::Software,
    ] {
        if reduce_load && mode == CaptureMode::Nvenc {
            continue;
        }
        if mode.desktop_duplication() && settings.display_index != 0 {
            continue;
        }
        let (audio_spec, layout) = capture_audio_layout(&settings)?;
        let directory = new_session_directory()?;
        match spawn_capture(&ffmpeg, &directory, &settings, *display, mode, layout) {
            Ok(mut child) => {
                let job = match CaptureJob::attach(&child) {
                    Ok(job) => job,
                    Err(error) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        remove_owned_session(&directory);
                        return Err(format!(
                            "Could not set the recorder to stop when Kidal closes: {error}"
                        ));
                    }
                };
                let started_at = match capture_origin(&mut child, &directory) {
                    Ok(time) => time,
                    Err(error) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        failures.push(error);
                        remove_owned_session(&directory);
                        continue;
                    }
                };
                let audio = if settings.has_audio() {
                    let result = match child.stdin.take() {
                        Some(stdin) => {
                            AudioCapture::start(audio_spec, layout, &settings, stdin, started_at)
                        }
                        None => Err("Could not open the recorder’s audio input.".to_owned()),
                    };
                    match result {
                        Ok(audio) => Some(audio),
                        Err(error) => {
                            let _ = child.kill();
                            let _ = child.wait();
                            remove_owned_session(&directory);
                            return Err(error);
                        }
                    }
                } else {
                    None
                };
                let until = Instant::now() + Duration::from_secs(4);
                let mut ready = false;
                let mut audio_failure = None;
                while Instant::now() < until {
                    if let Some(message) = audio.as_ref().and_then(AudioCapture::take_error) {
                        audio_failure = Some(message);
                        break;
                    }
                    match child.try_wait() {
                        Ok(Some(_)) | Err(_) => break,
                        Ok(None) => {
                            if completed_segments(&directory, false)
                                .is_ok_and(|segments| !segments.is_empty())
                            {
                                ready = true;
                                break;
                            }
                        }
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                if ready {
                    let encoder = match mode {
                        CaptureMode::Nvenc => "NVIDIA NVENC · External FFmpeg",
                        CaptureMode::NvencBasic => "NVIDIA NVENC · Desktop Duplication",
                        CaptureMode::NvencGdi => "NVIDIA NVENC · Compatibility mode",
                        CaptureMode::Software => "H.264 CPU · Compatibility mode",
                    };
                    return Ok(CaptureSession {
                        backend: CaptureBackend::Process { child, _job: job },
                        audio,
                        directory,
                        ffmpeg,
                        settings,
                        encoder: encoder.into(),
                        export: None,
                        started_at,
                    });
                }
                let _ = child.kill();
                let _ = child.wait();
                drop(audio);
                let details = last_error(&directory.join("capture.log"));
                if details.is_empty()
                    && let Some(message) = audio_failure
                {
                    remove_owned_session(&directory);
                    return Err(message);
                }
                failures.push(details);
            }
            Err(error) => failures.push(error),
        }
        remove_owned_session(&directory);
    }
    let detail = failures
        .into_iter()
        .rev()
        .find(|error| !error.is_empty())
        .unwrap_or_default();
    Err(format!(
        "Could not start recording. Check FFmpeg and the selected display. {detail}"
    ))
}

fn video_origin(line: &str) -> Option<Instant> {
    let (_, timing) = line.split_once("Duration:")?;
    let (_, start) = timing.split_once("start: ")?;
    let seconds = start.split(',').next()?.trim().parse::<f64>().ok()?;
    let timestamp = Duration::try_from_secs_f64(seconds).ok()?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    if now.abs_diff(timestamp) > Duration::from_secs(4) {
        return None;
    }
    Instant::now().checked_sub(now.saturating_sub(timestamp))
}

fn capture_origin(child: &mut Child, directory: &Path) -> Result<Instant, String> {
    let stderr = child
        .stderr
        .take()
        .ok_or("Could not read the capture clock.")?;
    let mut log = File::create(directory.join("capture.log")).map_err(|error| error.to_string())?;
    let (tx, rx) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("kidal-capture-clock".into())
        .spawn(move || {
            let mut clock = Some(tx);
            let mut errors = 0;
            for bytes in BufReader::new(stderr).split(b'\n').map_while(Result::ok) {
                let line = String::from_utf8_lossy(&bytes);
                if clock.is_some()
                    && let Some(started_at) = video_origin(&line)
                    && let Some(sender) = clock.take()
                {
                    let _ = sender.send(started_at);
                }
                if errors < 8 && (line.contains("[error]") || line.contains("[fatal]")) {
                    let _ = writeln!(log, "{line}");
                    errors += 1;
                }
            }
        })
        .map_err(|error| format!("Could not monitor the capture clock: {error}"))?;
    rx.recv_timeout(Duration::from_secs(4)).map_err(|_| {
        let detail = last_error(&directory.join("capture.log"));
        format!("Could not read the first video timestamp. {detail}")
    })
}

const CAPTURE_TIMESTAMPS: &str =
    "settb=AVTB,setpts='PTS-STARTPTS+if(eq(N,0),st(0,round(time(0)/TB)),ld(0))'";

fn spawn_capture(
    ffmpeg: &Path,
    directory: &Path,
    settings: &CaptureSettings,
    display: CaptureDisplay,
    mode: CaptureMode,
    audio: AudioLayout,
) -> Result<Child, String> {
    let mut command = hidden_command(ffmpeg);
    command.args(["-hide_banner", "-loglevel", "level+info", "-nostats", "-y"]);
    let scale = if settings.height == 0 {
        "scale=trunc(iw/2)*2:trunc(ih/2)*2".to_owned()
    } else {
        format!("scale=-2:trunc(min(ih\\,{})/2)*2", settings.height)
    };
    let scale = format!("{scale}:flags=lanczos+accurate_rnd:out_color_matrix=bt709:out_range=tv");
    let mut video_filters = Vec::new();
    if let Some(filter) = mode.frame_filter(settings.fps) {
        video_filters.push(filter);
    }
    let convert_pixels = !mode.desktop_duplication()
        || (settings.height > 0 && display.height > settings.height)
        || !display.width.is_multiple_of(2)
        || !display.height.is_multiple_of(2);
    if mode.desktop_duplication() {
        command.args([
            "-f",
            "lavfi",
            "-i",
            &format!(
                "ddagrab=framerate={}:output_idx={}:draw_mouse=1,{CAPTURE_TIMESTAMPS}",
                mode.input_rate(settings.fps),
                settings.display_index
            ),
        ]);
        if convert_pixels {
            video_filters.push(format!("hwdownload,format=bgra,{scale},format=nv12"));
        }
    } else {
        command.args([
            "-f",
            "gdigrab",
            "-offset_x",
            &display.left.to_string(),
            "-offset_y",
            &display.top.to_string(),
            "-video_size",
            &format!("{}x{}", display.width, display.height),
            "-framerate",
            &settings.fps.to_string(),
            "-draw_mouse",
            "1",
            "-i",
            "desktop",
        ]);
        video_filters.push(format!("{scale},format=yuv420p"));
    }
    map_audio_tracks(&mut command, audio);
    if !video_filters.is_empty() {
        command.args(["-vf", &video_filters.join(","), "-filter_threads", "2"]);
    }
    if convert_pixels {
        command.args(["-colorspace", "bt709"]);
    }
    configure_segments(&mut command, settings, mode, directory);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("Could not run FFmpeg: {error}"))
}

fn map_audio_tracks(command: &mut Command, layout: AudioLayout) {
    let channels = layout.channels();
    if channels == 0 {
        command.arg("-an");
        return;
    }
    command.args([
        "-nostdin",
        "-probesize",
        "32",
        "-analyzeduration",
        "0",
        "-f",
        "f32le",
        "-ar",
        &layout.rate.to_string(),
        "-ac",
        &channels.to_string(),
    ]);
    if layout.separate || (layout.microphone && layout.desktop_channels > 0) {
        command.args(["-channel_layout", &format!("{channels}C")]);
    }
    command.args(["-i", "pipe:0", "-map", "0:v:0"]);
    const AUDIO_SCHEDULING_LEAD: &str = "0.25/TB";
    let audio_clock = format!("asetpts=PTS+{AUDIO_SCHEDULING_LEAD}");
    if layout.separate {
        let tracks = channels / 2;
        let mut filter = format!("[1:a]{audio_clock},asplit={tracks}");
        for index in 0..tracks {
            filter.push_str(&format!("[pair{index}]"));
        }
        for index in 0..tracks {
            let left = index * 2;
            let right = left + 1;
            filter.push_str(&format!(
                ";[pair{index}]pan=stereo|c0=c{left}|c1=c{right}[track{index}]"
            ));
        }
        command.args(["-filter_complex_threads", "1", "-filter_complex", &filter]);
        for index in 0..tracks {
            command.args(["-map", &format!("[track{index}]")]);
        }
    } else if layout.microphone && layout.desktop_channels > 0 {
        let n = layout.desktop_channels;
        let mut filter = format!("[1:a]asplit=2[system][mic];[system]pan={n}c");
        for index in 0..n {
            filter.push_str(&format!("|c{index}=c{index}"));
        }
        filter.push_str(&format!(
            ",aformat=channel_layouts=stereo[pc];[mic]pan=stereo|c0=c{n}|c1=c{}[voice];[pc][voice]amix=inputs=2:normalize=0,alimiter=limit=0.98:level=0:latency=1,{audio_clock}[mixed]",
            n + 1
        ));
        command.args([
            "-filter_complex_threads",
            "1",
            "-filter_complex",
            &filter,
            "-map",
            "[mixed]",
        ]);
    } else {
        command.args([
            "-map",
            "1:a:0",
            "-ac",
            "2",
            "-af",
            &format!("aresample=async=1:first_pts=0,{audio_clock}"),
        ]);
    }
    command.args([
        "-c:a",
        "aac",
        "-b:a",
        "160k",
        "-bsf:a",
        &format!("setts=ts=TS-{AUDIO_SCHEDULING_LEAD}"),
    ]);
}

fn configure_segments(
    command: &mut Command,
    settings: &CaptureSettings,
    mode: CaptureMode,
    directory: &Path,
) {
    command.arg("-c:v");
    if mode == CaptureMode::Software {
        command.args([
            "libx264",
            "-preset",
            "superfast",
            "-tune",
            "zerolatency",
            "-threads",
            "4",
        ]);
    } else {
        let preset = if mode == CaptureMode::Nvenc {
            "p5"
        } else {
            "p4"
        };
        command.args([
            "h264_nvenc",
            "-preset",
            preset,
            "-tune",
            "hq",
            "-rc",
            "vbr",
            "-forced-idr",
            "1",
        ]);
        if mode == CaptureMode::Nvenc {
            command.args(["-spatial-aq", "1", "-aq-strength", "4"]);
        }
    }
    command.args([
        "-fps_mode",
        "cfr",
        "-r",
        &settings.fps.to_string(),
        "-b:v",
        &format!("{}M", settings.bitrate_mbps),
        "-maxrate",
        &format!("{}M", settings.peak_bitrate()),
        "-bufsize",
        &format!("{}M", settings.bitrate_mbps * 2),
        "-g",
        &settings.fps.to_string(),
        "-bf",
        "0",
        "-force_key_frames",
        "expr:gte(t,n_forced*1)",
        "-f",
        "segment",
        "-segment_time",
        "1",
        "-reset_timestamps",
        "0",
        "-segment_format",
        "mpegts",
        "-segment_format_options",
        "mpegts_flags=+initial_discontinuity",
    ]);
    command.arg(directory.join("segment-%09d.ts"));
}

fn last_error(path: &Path) -> String {
    let text = fs::read_to_string(path).unwrap_or_default();
    text.lines().take(4).collect::<Vec<_>>().join(" ")
}

fn is_segment_name(name: &str) -> bool {
    name.strip_prefix("segment-")
        .and_then(|value| value.strip_suffix(".ts"))
        .is_some_and(|number| number.len() == 9 && number.bytes().all(|byte| byte.is_ascii_digit()))
}

fn completed_segments(directory: &Path, include_last: bool) -> Result<Vec<PathBuf>, String> {
    let mut files = fs::read_dir(directory)
        .map_err(|error| error.to_string())?
        .filter_map(Result::ok)
        .filter(|entry| is_segment_name(&entry.file_name().to_string_lossy()))
        .filter_map(|entry| {
            let metadata = entry.metadata().ok()?;
            metadata.is_file().then(|| (entry.path(), metadata.len()))
        })
        .collect::<Vec<_>>();
    files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    if !include_last {
        files.pop();
    }
    Ok(files
        .into_iter()
        .filter_map(|(path, length)| (length > 0).then_some(path))
        .collect())
}

fn segment_number(path: &Path) -> Option<u64> {
    path.file_stem()?
        .to_str()?
        .strip_prefix("segment-")?
        .parse()
        .ok()
}

fn closed_seconds(segments: &[PathBuf]) -> u64 {
    segments
        .last()
        .and_then(|path| segment_number(path))
        .map_or(0, |index| index + 1)
}

fn replay_is_behind(segments: &[PathBuf], elapsed: Duration) -> bool {
    elapsed.abs_diff(Duration::from_secs(closed_seconds(segments))) >= CAPTURE_STALL
}

fn continuous_tail(segments: &[PathBuf], count: usize) -> &[PathBuf] {
    let end = closed_seconds(segments);
    let len = segments
        .iter()
        .rev()
        .take(count)
        .zip((0..end).rev())
        .take_while(|(path, index)| segment_number(path) == Some(*index))
        .count();
    &segments[segments.len() - len..]
}

#[derive(Clone, Copy, Debug)]
struct ReplayWindow {
    first_segment: u64,
    end_segment: u64,
    skip_frames: u32,
    frames: u32,
    fps: u32,
}

impl ReplayWindow {
    fn at(elapsed: Duration, seconds: u32, fps: u32) -> Result<Self, String> {
        let rate = u64::from(fps);
        let end = elapsed.as_secs() * rate
            + (u64::from(elapsed.subsec_nanos()) * rate).div_ceil(1_000_000_000);
        if end == 0 {
            return Err("The replay buffer is still empty.".into());
        }
        let start = end.saturating_sub(u64::from(seconds) * rate);
        Ok(Self {
            first_segment: start / rate,
            end_segment: end.div_ceil(rate),
            skip_frames: (start % rate) as u32,
            frames: (end - start) as u32,
            fps,
        })
    }

    fn select(self, segments: &[PathBuf]) -> Result<Option<&[PathBuf]>, String> {
        if closed_seconds(segments) < self.end_segment {
            return Ok(None);
        }
        let end =
            segments.partition_point(|p| segment_number(p).is_some_and(|id| id < self.end_segment));
        let count = (self.end_segment - self.first_segment) as usize;
        let selected = continuous_tail(&segments[..end], count);
        if selected.len() != count || closed_seconds(selected) != self.end_segment {
            return Err(
                "The replay is missing part of the recording. Wait for the buffer to refill."
                    .into(),
            );
        }
        Ok(Some(selected))
    }

    fn wait_for_segments(
        self,
        directory: &Path,
        triggered_at: Duration,
    ) -> Result<Vec<PathBuf>, String> {
        let deadline = Instant::now() + CAPTURE_STALL;
        loop {
            let segments = completed_segments(directory, false)?;
            if let Some(selected) = self.select(&segments)? {
                return Ok(selected.to_vec());
            }
            if replay_is_behind(&segments, triggered_at) || Instant::now() >= deadline {
                return Err(
                    "Capture hasn't reached the time you pressed Save. No outdated clip was saved."
                        .into(),
                );
            }
            thread::sleep(Duration::from_millis(25));
        }
    }
}

fn export_segments(
    ffmpeg: &Path,
    work_directory: &Path,
    segments: &[PathBuf],
    destination: &Path,
    labels: &[String],
    window: ReplayWindow,
) -> Result<(), String> {
    if segments.is_empty() {
        return Err(
            "The replay buffer is still empty. Wait at least two seconds and try again.".into(),
        );
    }
    let mut input = String::from("concat:");
    for (index, segment) in segments.iter().enumerate() {
        let name = segment
            .file_name()
            .ok_or_else(|| "Invalid segment name.".to_owned())?
            .to_string_lossy();
        if !is_segment_name(&name) {
            return Err("This segment name is not allowed.".into());
        }
        if index > 0 {
            input.push('|');
        }
        input.push_str(&name);
    }
    let temporary = std::path::absolute(destination.with_extension("mp4.partial"))
        .map_err(|error| error.to_string())?;
    let mut command = hidden_command(ffmpeg);
    let offset = f64::from(window.skip_frames) / f64::from(window.fps);
    let duration = f64::from(window.frames) / f64::from(window.fps);
    let frame_ticks = 90_000 / window.fps;
    let video_timing = format!(
        "setts=ts=(N-{})*{frame_ticks}:duration={frame_ticks}:time_base=1/90000",
        window.skip_frames
    );
    let priming = if window.first_segment == 0 {
        "setts=ts=PTS-DURATION,"
    } else {
        ""
    };
    let audio_timing = format!(
        "aac_adtstoasc,{priming}noise=drop='gte(pts,round({duration:.9}/tb))',setts=duration='min(DURATION,max(1,{duration:.9}/TB-PTS))'"
    );
    command
        .current_dir(work_directory)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-y",
            "-fflags",
            "+genpts",
            "-f",
            "mpegts",
            "-itsoffset",
            &format!("-{offset:.9}"),
            "-i",
        ])
        .arg(input)
        .args(["-map", "0:v:0"]);
    if labels.is_empty() {
        command.args(["-map", "0:a?"]);
    } else {
        for index in 0..labels.len() {
            command.args(["-map", &format!("0:a:{index}")]);
        }
    }
    command.args([
        "-c",
        "copy",
        "-frames:v",
        &(window.skip_frames + window.frames).to_string(),
        "-bsf:v",
        &video_timing,
        "-bsf:a",
        &audio_timing,
        "-video_track_timescale",
        "90000",
        "-movie_timescale",
        "90000",
        "-avoid_negative_ts",
        "disabled",
        "-use_editlist",
        "1",
        "-movflags",
        "+faststart",
    ]);
    for (index, label) in labels.iter().enumerate() {
        for key in ["title", "handler_name"] {
            command
                .arg(format!("-metadata:s:a:{index}"))
                .arg(format!("{key}={label}"));
        }
        command
            .arg(format!("-disposition:a:{index}"))
            .arg(if index == 0 { "default" } else { "0" });
    }
    command
        .args(["-f", "mp4"])
        .arg(&temporary)
        .stdin(Stdio::null());
    File::create_new(&temporary)
        .map_err(|error| format!("Could not create the clip file: {error}"))?;
    let result = run_media_command(command, Duration::from_secs(60)).and_then(|output| {
        if !output.status.success()
            || !temporary
                .metadata()
                .is_ok_and(|metadata| metadata.len() > 0)
        {
            return Err(format!(
                "Could not save the clip: {}",
                String::from_utf8_lossy(&output.stderr)
                    .lines()
                    .take(3)
                    .collect::<Vec<_>>()
                    .join(" ")
            ));
        }
        publish_clip(&temporary, destination)
            .map_err(|error| format!("Could not finish saving the clip: {error}"))
    });
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}
