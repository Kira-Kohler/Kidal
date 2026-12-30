use crate::editor::{MAX_TRACK_GAIN, limit_boosted_sample, valid_track_gains};
use crate::library::{self, ClipProbe};
use crate::recorder::CaptureJob;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use eframe::egui;
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Child, ChildStdout, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const REMOTE_FPS: f64 = 30.0;
const LOCAL_MAX_FPS: f64 = 60.0;
const HIGH_FRAME_RATE: f64 = 48.0;
const DECODE_TIMEOUT: Duration = Duration::from_secs(20);
const AUDIO_WAIT: Duration = Duration::from_secs(3);
const SLOW_AUDIO: &str = "Audio is taking longer to load. Playback will continue.";

#[derive(Clone)]
enum MediaSource {
    Local(PathBuf),
    Remote(String),
}

impl MediaSource {
    fn input(&self) -> &std::ffi::OsStr {
        match self {
            Self::Local(path) => path.as_os_str(),
            Self::Remote(url) => std::ffi::OsStr::new(url),
        }
    }

    fn probe(&self, stopped: &Receiver<()>) -> Result<ClipProbe, String> {
        match self {
            Self::Local(path) => library::probe_clip(path),
            Self::Remote(url) => library::probe_remote_clip(url, stopped),
        }
    }

    fn playback_fps(&self, info: Option<&ClipProbe>) -> f64 {
        match self {
            Self::Local(_) => info
                .map(|info| info.frame_rate)
                .filter(|rate| rate.is_finite() && *rate > 0.0)
                .unwrap_or(LOCAL_MAX_FPS)
                .clamp(1.0, LOCAL_MAX_FPS),
            Self::Remote(_) => REMOTE_FPS,
        }
    }

    fn preview_size(&self, info: &ClipProbe, ctx: &egui::Context) -> [usize; 2] {
        let bounds = match self {
            Self::Remote(_) => [1280, 720],
            Self::Local(_) => ctx.input(|input| {
                let size =
                    input.viewport().monitor_size.unwrap_or_default() * input.pixels_per_point;
                let width = size.x.max(size.y).round().clamp(1920.0, 3840.0) as usize;
                let height = size.x.min(size.y).round().clamp(1080.0, 2160.0) as usize;
                let mut bounds = [
                    width.min(input.max_texture_side),
                    height.min(input.max_texture_side),
                ];
                if info.height > info.width {
                    bounds.swap(0, 1);
                }
                bounds
            }),
        };
        preview_size(info, bounds)
    }
}

struct Clock {
    elapsed: Duration,
    started: Option<Instant>,
    gain: f32,
    tracks: Vec<f32>,
}

impl Clock {
    fn time(&self) -> Duration {
        self.elapsed + self.started.map(|t| t.elapsed()).unwrap_or_default()
    }

    fn run(&mut self, play: bool) {
        self.elapsed = self.time();
        self.started = play.then(Instant::now);
    }
}

type SharedClock = Arc<Mutex<Clock>>;

enum Event {
    Metadata(ClipProbe),
    AudioReady,
    Warning(String),
    Failed(String),
}

struct Session {
    clock: SharedClock,
    events: Receiver<Event>,
    frames: Receiver<(u64, Arc<egui::ColorImage>)>,
    _lifetime: Sender<()>,
    preview_only: Arc<AtomicBool>,
    next_frame: u64,
    ready: bool,
    first_open: bool,
    last_progress: Instant,
    eof: bool,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.preview_only.store(true, Ordering::Relaxed);
        self.clock.lock().unwrap().run(false);
    }
}

impl Session {
    fn start(
        source: MediaSource,
        metadata: Option<ClipProbe>,
        offset: f64,
        gain: f32,
        preview_only: bool,
        ctx: egui::Context,
    ) -> Self {
        let preview_only = Arc::new(AtomicBool::new(preview_only));
        let preview = preview_only.clone();
        let clock = Arc::new(Mutex::new(Clock {
            elapsed: Duration::ZERO,
            started: None,
            gain,
            tracks: Vec::new(),
        }));
        let (events_tx, events) = mpsc::channel();
        let (frames_tx, frames) = mpsc::sync_channel(2);
        let (lifetime, stopped) = mpsc::channel();
        let worker_clock = clock.clone();
        let first_open = metadata.is_none();
        thread::spawn(move || {
            let result = (|| {
                let mut metadata = metadata;
                let mut direct_mp4 = false;
                if let MediaSource::Local(path) = &source {
                    let file = path
                        .metadata()
                        .map_err(|error| format!("Could not read the clip. {error}"))?;
                    if !file.is_file() || !library::available_locally(&file) {
                        return Err("Download this video to your PC before playing it.".to_owned());
                    }
                    if metadata.is_none() {
                        metadata = Some(source.probe(&stopped)?);
                    }
                } else if let MediaSource::Remote(value) = &source {
                    let url = library::validated_remote_media_url(value)?;
                    direct_mp4 = url.host_str() != Some("api-v2.medal.tv");
                    metadata = metadata.or_else(|| library::cached_remote_probe(&url));
                }
                if matches!(stopped.try_recv(), Err(TryRecvError::Disconnected)) {
                    return Ok(());
                }
                let seek = metadata.as_ref().map_or(0.0, |info| {
                    offset.min((info.duration_seconds - 0.1).max(0.0))
                });
                let fps = source.playback_fps(metadata.as_ref());
                let dimensions = metadata
                    .as_ref()
                    .map(|info| source.preview_size(info, &ctx));
                let (_video, output) = Decoder::video(
                    &source,
                    seek,
                    dimensions,
                    fps,
                    preview.load(Ordering::Relaxed),
                )?;
                let repaint = ctx.clone();
                let video_clock = worker_clock.clone();
                thread::spawn(move || {
                    let mut output = BufReader::new(output);
                    let mut buffers: [Arc<egui::ColorImage>; 4] = Default::default();
                    for index in 0u64.. {
                        let size = match dimensions {
                            Some(size) => size,
                            None => match frame_size(&mut output) {
                                Some(size) => size,
                                None => break,
                            },
                        };
                        let slot = index as usize % buffers.len();
                        let frame = &mut buffers[slot];
                        if frame.size != size || Arc::get_mut(frame).is_none() {
                            *frame = Arc::new(egui::ColorImage::filled(
                                size,
                                egui::Color32::TRANSPARENT,
                            ));
                        }
                        if output
                            .read_exact(Arc::make_mut(frame).as_raw_mut())
                            .is_err()
                        {
                            break;
                        }
                        let due = video_clock.lock().unwrap().time().as_secs_f64() * fps;
                        if ((index + 2) as f64) < due && index % 6 != 0 {
                            continue;
                        }
                        if frames_tx.send((index, frame.clone())).is_err() {
                            return;
                        }
                        if index == 0 {
                            repaint.request_repaint();
                        }
                    }
                    repaint.request_repaint();
                });
                if matches!(stopped.try_recv(), Err(TryRecvError::Disconnected)) {
                    return Ok(());
                }
                let early_audio =
                    if direct_mp4 && metadata.is_none() && !preview.load(Ordering::Relaxed) {
                        EarlyAudio::start(&source, seek).ok()
                    } else {
                        None
                    };
                let info = match metadata {
                    Some(info) => info,
                    None => source.probe(&stopped)?,
                };
                if !info.duration_seconds.is_finite() || info.duration_seconds <= 0.0 {
                    return Err("Kidal couldn’t read the video length.".to_string());
                }
                if events_tx.send(Event::Metadata(info.clone())).is_err() {
                    return Ok(());
                }
                ctx.request_repaint();
                let _audio = if !preview.load(Ordering::Relaxed) && !info.audio_tracks.is_empty() {
                    match audio_output(
                        &source,
                        seek,
                        &info,
                        early_audio,
                        worker_clock.clone(),
                        events_tx.clone(),
                        ctx.clone(),
                    ) {
                        Ok(audio) => Some(audio),
                        Err(error) => {
                            let _ = events_tx.send(Event::Warning(error));
                            let _ = events_tx.send(Event::AudioReady);
                            ctx.request_repaint();
                            None
                        }
                    }
                } else {
                    drop(early_audio);
                    None
                };
                let _ = stopped.recv();
                Ok(())
            })();
            if let Err(message) = result {
                let _ = events_tx.send(Event::Failed(message));
                ctx.request_repaint();
            }
        });
        Self {
            clock,
            frames,
            events,
            _lifetime: lifetime,
            preview_only,
            next_frame: 0,
            ready: false,
            first_open,
            last_progress: Instant::now(),
            eof: false,
        }
    }
}

fn preview_size(info: &ClipProbe, [max_width, max_height]: [usize; 2]) -> [usize; 2] {
    let w = info.width.max(1) as f64;
    let h = info.height.max(1) as f64;
    let ratio = (max_width as f64 / w).min(max_height as f64 / h).min(1.0);
    [
        (w * ratio).round().max(1.0) as usize,
        (h * ratio).round().max(1.0) as usize,
    ]
}

fn frame_size(output: &mut impl BufRead) -> Option<[usize; 2]> {
    let mut header = output.take(256);
    let mut line = String::new();
    header.read_line(&mut line).ok()?;
    if line.trim_end() != "P7" {
        return None;
    }
    let (mut width, mut height) = (0usize, 0usize);
    let (mut rgba, mut depth, mut eight_bit) = (false, false, false);
    loop {
        line.clear();
        if header.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line == "ENDHDR" {
            break;
        }
        match line.split_once(' ')? {
            ("WIDTH", value) => width = value.parse().ok()?,
            ("HEIGHT", value) => height = value.parse().ok()?,
            ("DEPTH", "4") => depth = true,
            ("TUPLTYPE", "RGB_ALPHA") => rgba = true,
            ("MAXVAL", "255") => eight_bit = true,
            _ => return None,
        }
    }
    (rgba && depth && eight_bit && (1..=1280).contains(&width) && (1..=720).contains(&height))
        .then_some([width, height])
}

pub struct Player {
    source: MediaSource,
    ctx: egui::Context,
    info: Option<ClipProbe>,
    session: Option<Session>,
    texture: Option<egui::TextureHandle>,
    offset: f64,
    playing: bool,
    volume: f32,
    track_gains: Vec<f32>,
    saved_track_gains: Option<Vec<f32>>,
    error: Option<String>,
    warning: Option<String>,
}

impl Player {
    pub fn open(path: PathBuf, ctx: &egui::Context) -> Self {
        Self::open_source(MediaSource::Local(path), ctx)
    }

    pub fn open_remote(url: String, ctx: &egui::Context) -> Result<Self, String> {
        let url = library::validated_remote_media_url(&url)?;
        Ok(Self::open_source(MediaSource::Remote(url.into()), ctx))
    }

    fn open_source(source: MediaSource, ctx: &egui::Context) -> Self {
        let mut player = Self {
            source,
            ctx: ctx.clone(),
            info: None,
            session: None,
            texture: None,
            offset: 0.0,
            playing: true,
            volume: 0.8,
            track_gains: Vec::new(),
            saved_track_gains: None,
            error: None,
            warning: None,
        };
        player.seek(0.0);
        player
    }

    pub fn update(&mut self, ctx: &egui::Context) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        for event in session.events.try_iter() {
            match event {
                Event::Metadata(info) => {
                    session.ready = info.audio_tracks.is_empty();
                    if self.track_gains.len() != info.audio_tracks.len() {
                        self.track_gains = default_audio_mix(&info.audio_tracks);
                        if let MediaSource::Local(path) = &self.source {
                            match crate::editor::load_audio_mix(path, &info) {
                                Ok(Some(gains)) => {
                                    self.saved_track_gains = Some(gains.clone());
                                    self.track_gains = gains;
                                }
                                Ok(None) => {}
                                Err(error) => self.warning = Some(error),
                            }
                        }
                        exclude_duplicate_audio(&info.audio_tracks, &mut self.track_gains);
                    }
                    session
                        .clock
                        .lock()
                        .unwrap()
                        .tracks
                        .clone_from(&self.track_gains);
                    self.info = Some(info);
                }
                Event::AudioReady => {
                    session.ready = true;
                    if self.warning.as_deref() == Some(SLOW_AUDIO) {
                        self.warning = None;
                    }
                }
                Event::Warning(message) => self.warning = Some(message),
                Event::Failed(message) => self.error = Some(message),
            }
        }
        let elapsed = session.clock.lock().unwrap().time().as_secs_f64();
        let fps = self.source.playback_fps(self.info.as_ref());
        let high_frame_rate = fps >= HIGH_FRAME_RATE;
        let frame_time = elapsed * fps;
        let target = if high_frame_rate {
            frame_time.round() as u64
        } else {
            frame_time as u64
        };
        let mut image = None;
        for _ in 0..3 {
            if session.eof || session.next_frame > target || self.error.is_some() {
                break;
            }
            match session.frames.try_recv() {
                Ok((index, frame)) => {
                    session.last_progress = Instant::now();
                    session.next_frame = index + 1;
                    image = Some(frame);
                }
                Err(TryRecvError::Disconnected) => {
                    if session.first_open && session.next_frame == 0 {
                        if self.info.is_some() {
                            self.seek(self.offset);
                            return;
                        }
                        break;
                    }
                    session.eof = true;
                    if session.next_frame == 0 {
                        self.error = Some("FFmpeg couldn’t decode this video.".into());
                    } else if let Some(info) = &self.info
                        && self.offset + session.next_frame as f64 / fps + 0.5
                            < info.duration_seconds
                    {
                        self.error = Some("Playback stopped before the end of the video.".into());
                    }
                }
                Err(TryRecvError::Empty) => {
                    if session.last_progress.elapsed() >= DECODE_TIMEOUT {
                        self.error = Some("The video took too long to load.".into());
                    }
                    break;
                }
            }
        }
        if !session.ready
            && session.next_frame > 0
            && self.info.is_some()
            && session.last_progress.elapsed() >= AUDIO_WAIT
        {
            session.ready = true;
            self.warning.get_or_insert_with(|| SLOW_AUDIO.to_owned());
        }
        if session.next_frame > 0 && session.ready && self.playing {
            let mut clock = session.clock.lock().unwrap();
            if clock.started.is_none() {
                clock.run(true);
            }
        }
        if !session.ready && session.last_progress.elapsed() >= DECODE_TIMEOUT {
            self.error = Some("The video took too long to load.".into());
        }
        if let Some(frame) = image {
            let options = match self.source {
                MediaSource::Local(_) if !high_frame_rate => {
                    egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear))
                }
                _ => egui::TextureOptions::LINEAR,
            };
            match &mut self.texture {
                Some(texture) if texture.size() == frame.size => {
                    texture.set_partial([0, 0], frame, options);
                }
                Some(texture) => texture.set(frame, options),
                None => self.texture = Some(ctx.load_texture("Kidal playback", frame, options)),
            }
        }
        let duration = self.duration();
        let position = self.offset + elapsed;
        if self.error.is_none() {
            self.release_paused_frame();
        }
        if self.error.is_some() {
            self.offset = position;
            self.playing = false;
            self.session = None;
        } else if duration > 0.0 && position >= duration && !self.is_loading() {
            self.offset = duration;
            self.playing = false;
            self.session = None;
        } else if self.is_loading() {
            ctx.request_repaint_after(Duration::from_millis(100));
        } else if self.playing && high_frame_rate {
            ctx.request_repaint();
        } else if self.playing {
            let next = ((target + 1) as f64 / fps - elapsed).clamp(0.002, 0.033);
            ctx.request_repaint_after(Duration::from_secs_f64(next));
        }
    }

    pub fn texture(&self) -> Option<&egui::TextureHandle> {
        self.texture.as_ref()
    }

    pub fn position(&self) -> f64 {
        let elapsed = self
            .session
            .as_ref()
            .map(|session| session.clock.lock().unwrap().time().as_secs_f64())
            .unwrap_or_default();
        (self.offset + elapsed).min(self.duration())
    }

    pub fn duration(&self) -> f64 {
        self.info.as_ref().map_or(0.0, |info| info.duration_seconds)
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn pause(&mut self) {
        if self.playing {
            self.offset = self.position();
            self.playing = false;
            self.session = None;
        }
    }

    pub fn is_loading(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.next_frame == 0 || !session.ready)
    }

    fn release_paused_frame(&mut self) {
        if !self.playing
            && self.info.is_some()
            && self.texture.is_some()
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.next_frame > 0)
        {
            self.offset = self.position();
            self.session = None;
        }
    }

    pub fn toggle(&mut self) {
        if let Some(session) = self.session.as_mut()
            && !session.preview_only.load(Ordering::Relaxed)
        {
            self.playing = !self.playing;
            session.last_progress = Instant::now();
            session
                .clock
                .lock()
                .unwrap()
                .run(self.playing && session.next_frame > 0 && session.ready);
            if !self.playing {
                session.preview_only.store(true, Ordering::Relaxed);
                self.release_paused_frame();
            }
        } else {
            let resume = if self.error.is_none() && self.offset < self.duration() {
                self.offset
            } else {
                0.0
            };
            self.playing = true;
            self.seek(resume);
        }
        self.ctx.request_repaint();
    }

    pub fn seek(&mut self, seconds: f64) {
        if !seconds.is_finite() {
            return;
        }
        self.offset = seconds.clamp(0.0, self.duration());
        if self.duration() > 0.0 && self.offset == self.duration() {
            self.playing = false;
        }
        self.error = None;
        self.warning = None;
        self.session = Some(Session::start(
            self.source.clone(),
            self.info.clone(),
            self.offset,
            self.volume,
            !self.playing,
            self.ctx.clone(),
        ));
        self.ctx.request_repaint();
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    pub fn set_volume(&mut self, value: f32) {
        if value.is_finite() {
            self.volume = value.clamp(0.0, 1.0);
            if let Some(session) = &self.session {
                session.clock.lock().unwrap().gain = self.volume;
            }
        }
    }

    pub fn audio_tracks(&self) -> &[String] {
        self.info
            .as_ref()
            .map(|info| info.audio_tracks.as_slice())
            .unwrap_or_default()
    }

    pub fn track_volume(&self, index: usize) -> f32 {
        self.track_gains.get(index).copied().unwrap_or_default()
    }

    pub fn set_track_volume(&mut self, index: usize, value: f32) {
        if !value.is_finite() || index >= self.track_gains.len() {
            return;
        }
        if value > 0.0
            && let Some(combined) = combined_audio_track(self.audio_tracks())
        {
            if index == combined {
                self.track_gains.fill(0.0);
            } else {
                self.track_gains[combined] = 0.0;
            }
        }
        self.track_gains[index] = value.clamp(0.0, MAX_TRACK_GAIN);
        self.apply_audio_mix();
    }

    pub(crate) fn set_track_volumes(&mut self, gains: &[f32]) {
        if gains.len() != self.track_gains.len() || !valid_track_gains(gains) {
            return;
        }
        self.track_gains.copy_from_slice(gains);
        if let Some(info) = &self.info {
            exclude_duplicate_audio(&info.audio_tracks, &mut self.track_gains);
        }
        self.apply_audio_mix();
    }

    fn apply_audio_mix(&self) {
        if let Some(session) = &self.session {
            session
                .clock
                .lock()
                .unwrap()
                .tracks
                .clone_from(&self.track_gains);
        }
        self.ctx.request_repaint();
    }

    pub fn reset_audio_mix(&mut self) {
        self.track_gains = default_audio_mix(self.audio_tracks());
        self.apply_audio_mix();
    }

    pub fn has_combined_audio(&self) -> bool {
        combined_audio_track(self.audio_tracks()).is_some()
    }

    pub fn current_mix_is_saved(&self) -> bool {
        self.saved_track_gains.as_deref() == Some(self.track_gains.as_slice())
    }

    pub fn save_mix_on_original(&mut self) -> Result<(), String> {
        let MediaSource::Local(path) = &self.source else {
            return Err("Save a local clip to keep its audio mix in Kidal.".into());
        };
        let probe = self
            .info
            .as_ref()
            .ok_or_else(|| "Wait for the clip to load before saving its audio mix.".to_owned())?;
        crate::editor::save_audio_mix(path, probe, &self.track_gains)?;
        self.saved_track_gains = Some(self.track_gains.clone());
        Ok(())
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn warning(&self) -> Option<&str> {
        self.warning.as_deref()
    }
}

fn combined_audio_track(tracks: &[String]) -> Option<usize> {
    if tracks.len() < 2 {
        return None;
    }
    tracks
        .iter()
        .position(|name| name.trim().eq_ignore_ascii_case("All Audio"))
}

fn exclude_duplicate_audio(tracks: &[String], gains: &mut [f32]) {
    if let Some(combined) = combined_audio_track(tracks)
        && gains
            .iter()
            .enumerate()
            .any(|(i, gain)| i != combined && *gain > 0.0)
    {
        gains[combined] = 0.0;
    }
}

fn default_audio_mix(tracks: &[String]) -> Vec<f32> {
    let mut gains = vec![1.0; tracks.len()];
    if let Some(combined) = combined_audio_track(tracks) {
        gains[combined] = 0.0;
    }
    gains
}

struct Decoder {
    child: Child,
    _job: CaptureJob,
}

impl Decoder {
    fn video(
        source: &MediaSource,
        seek: f64,
        dimensions: Option<[usize; 2]>,
        fps: f64,
        preview_only: bool,
    ) -> Result<(Self, ChildStdout), String> {
        let (scale, codec, format) = if let Some([width, height]) = dimensions {
            (format!("{width}:{height}"), "rawvideo", "rawvideo")
        } else {
            (
                "w='max(1,round(min(min(iw,1280),min(ih,720)*dar)))':h='max(1,round(min(min(ih,720),min(iw,1280)/dar)))'".into(),
                "pam",
                "image2pipe",
            )
        };
        let scaler = match source {
            MediaSource::Local(_) => "bicubic",
            MediaSource::Remote(_) => "bilinear",
        };
        let filter = format!("fps={fps}:start_time=0:eof_action=pass,scale={scale}:flags={scaler}");
        let mut output = vec![
            "-map",
            "0:V:0",
            "-vf",
            &filter,
            "-pix_fmt",
            "rgba",
            "-threads:v",
            "1",
            "-c:v",
            codec,
            "-f",
            format,
        ];
        if preview_only {
            output.extend(["-frames:v", "1"]);
        }
        Self::spawn(source, seek, &output)
    }

    fn first_audio(
        source: &MediaSource,
        seek: f64,
        sample_rate: u32,
    ) -> Result<(Self, ChildStdout), String> {
        Self::spawn(
            source,
            seek,
            &[
                "-map",
                "0:a:0",
                "-af",
                &format!("aresample={sample_rate}:async=1:first_pts=0"),
                "-ac",
                "2",
                "-f",
                "f32le",
            ],
        )
    }

    fn audio(
        source: &MediaSource,
        seek: f64,
        info: &ClipProbe,
        sample_rate: usize,
    ) -> Result<(Self, ChildStdout), String> {
        let stream_indices = (0..info.audio_tracks.len())
            .map(|index| {
                info.audio_stream_indices
                    .get(index)
                    .copied()
                    .unwrap_or(u32::MAX)
            })
            .collect::<Vec<_>>();
        let filter = audio_filter(&stream_indices, sample_rate);
        Self::spawn(
            source,
            seek,
            &[
                "-filter_complex",
                &filter,
                "-map",
                "[tracks]",
                "-t",
                &format!("{:.6}", info.duration_seconds - seek),
                "-f",
                "f32le",
            ],
        )
    }

    fn spawn(
        source: &MediaSource,
        seek: f64,
        output: &[&str],
    ) -> Result<(Self, ChildStdout), String> {
        let mut command = library::hidden_command(library::ffmpeg_program());
        if let MediaSource::Remote(url) = source {
            command.args(library::remote_media_input_arguments(url)?);
        }
        command.args(["-nostdin", "-v", "error"]);
        if seek > 0.0 {
            command.args(["-ss", &format!("{seek:.6}")]);
        }
        let mut child = command
            .args(["-threads", "3", "-i"])
            .arg(source.input())
            .args(output)
            .arg("pipe:1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("Couldn’t start FFmpeg. {error}"))?;
        let job = CaptureJob::attach(&child).map_err(|error| {
            let _ = child.kill();
            let _ = child.wait();
            format!("Couldn’t monitor the video decoder. {error}")
        })?;
        let stdout = child.stdout.take().unwrap();
        Ok((Self { child, _job: job }, stdout))
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn output_device() -> Result<(cpal::Device, cpal::SupportedStreamConfig), String> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or("Connect an audio device to hear this video.")?;
    let supported = device
        .default_output_config()
        .map_err(|error| format!("Couldn’t configure audio playback. {error}"))?;
    Ok((device, supported))
}

struct EarlyAudio {
    device: cpal::Device,
    supported: cpal::SupportedStreamConfig,
    decoder: Decoder,
    output: ChildStdout,
}

impl EarlyAudio {
    fn start(source: &MediaSource, seek: f64) -> Result<Self, String> {
        let (device, supported) = output_device()?;
        let (decoder, output) = Decoder::first_audio(source, seek, supported.sample_rate().0)?;
        Ok(Self {
            device,
            supported,
            decoder,
            output,
        })
    }
}

fn audio_output(
    source: &MediaSource,
    seek: f64,
    info: &ClipProbe,
    early: Option<EarlyAudio>,
    clock: SharedClock,
    events: Sender<Event>,
    ctx: egui::Context,
) -> Result<(cpal::Stream, Decoder), String> {
    let (device, supported, decoder, mut output) =
        if let Some(early) = early.filter(|_| info.audio_tracks.len() == 1) {
            (early.device, early.supported, early.decoder, early.output)
        } else {
            let (device, supported) = output_device()?;
            let (decoder, output) =
                Decoder::audio(source, seek, info, supported.sample_rate().0 as usize)?;
            (device, supported, decoder, output)
        };
    let config = supported.config();
    let sample_rate = config.sample_rate.0 as usize;
    let channels = config.channels as usize;
    let tracks = info.audio_tracks.len();
    let (tx, packets) = mpsc::sync_channel(24);
    let errors = events.clone();
    thread::spawn(move || {
        let mut bytes = vec![0; (sample_rate / 100).max(1) * tracks * 2 * 4];
        let mut received = false;
        while output.read_exact(&mut bytes).is_ok() {
            let samples = bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect();
            if tx.send(samples).is_err() {
                return;
            }
            if !received {
                received = true;
                let _ = errors.send(Event::AudioReady);
                ctx.request_repaint();
            }
        }
        if !received {
            let _ = errors.send(Event::Warning(
                "Couldn’t decode the audio in this video.".into(),
            ));
            let _ = errors.send(Event::AudioReady);
            ctx.request_repaint();
        }
    });
    let audio = Samples {
        packets,
        current: Vec::new().into_iter(),
        consumed: 0,
        sample_rate,
        channels,
        gains: vec![1.0; tracks],
        clock,
    };
    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => audio.stream::<f32>(&device, &config, events),
        cpal::SampleFormat::I16 => audio.stream::<i16>(&device, &config, events),
        cpal::SampleFormat::I32 => audio.stream::<i32>(&device, &config, events),
        cpal::SampleFormat::F64 => audio.stream::<f64>(&device, &config, events),
        cpal::SampleFormat::U16 => audio.stream::<u16>(&device, &config, events),
        _ => return Err("This audio device uses an unsupported format.".into()),
    }?;
    stream
        .play()
        .map_err(|error| format!("Couldn’t start audio playback. {error}"))?;
    Ok((stream, decoder))
}

fn audio_filter(stream_indices: &[u32], sample_rate: usize) -> String {
    let mut filter = String::new();
    let mut inputs = String::new();
    for (index, stream_index) in stream_indices.iter().enumerate() {
        let source = if *stream_index == u32::MAX {
            format!("0:a:{index}")
        } else {
            format!("0:{stream_index}")
        };
        filter.push_str(&format!(
            "[{source}]aresample={sample_rate}:async=1:first_pts=0,aformat=sample_fmts=flt:channel_layouts=stereo,apad[t{index}];"
        ));
        inputs.push_str(&format!("[t{index}]"));
    }
    format!(
        "{filter}{inputs}amerge=inputs={}[tracks]",
        stream_indices.len()
    )
}

struct Samples {
    packets: Receiver<Vec<f32>>,
    current: std::vec::IntoIter<f32>,
    consumed: usize,
    sample_rate: usize,
    channels: usize,
    gains: Vec<f32>,
    clock: SharedClock,
}

impl Samples {
    fn stream<T>(
        mut self,
        device: &cpal::Device,
        config: &cpal::StreamConfig,
        events: Sender<Event>,
    ) -> Result<cpal::Stream, String>
    where
        T: cpal::SizedSample + cpal::FromSample<f32>,
    {
        device
            .build_output_stream::<T, _, _>(
                config,
                move |data, _| self.render(data),
                move |error| {
                    let _ = events.send(Event::Warning(format!("Audio playback stopped. {error}")));
                },
                None,
            )
            .map_err(|error| format!("Couldn’t open the audio device. {error}"))
    }

    fn render<T: cpal::Sample + cpal::FromSample<f32>>(&mut self, data: &mut [T]) {
        data.fill(T::EQUILIBRIUM);
        let Ok(clock) = self.clock.try_lock() else {
            return;
        };
        if clock.started.is_none() || clock.tracks.len() != self.gains.len() {
            return;
        }
        let time = clock.time().as_secs_f64();
        let gain = clock.gain;
        self.gains.copy_from_slice(&clock.tracks);
        drop(clock);
        let boosted = self.gains.iter().any(|volume| *volume > 1.0);
        let target = (time * self.sample_rate as f64) as usize;
        let tolerance = self.sample_rate / 25;
        if self.consumed > target + tolerance {
            return;
        }
        let mut skip = if target > self.consumed + tolerance {
            target - self.consumed
        } else {
            0
        };
        let stride = self.gains.len() * 2;
        let mut remaining = data;
        while !remaining.is_empty() {
            if self.current.len() == 0 {
                let Ok(packet) = self.packets.try_recv() else {
                    return;
                };
                self.current = packet.into_iter();
            }
            if skip > 0 {
                let count = skip.min(self.current.len() / stride);
                self.current.nth(count * stride - 1);
                self.consumed += count;
                skip -= count;
                continue;
            }
            let count = (self.current.len() / stride).min(remaining.len() / self.channels);
            if count == 0 {
                return;
            }
            let (output, tail) = remaining.split_at_mut(count * self.channels);
            for (input, frame) in self
                .current
                .as_slice()
                .chunks_exact(stride)
                .zip(output.chunks_exact_mut(self.channels))
            {
                let (mut left, mut right) = (0.0, 0.0);
                for (stereo, volume) in input.as_chunks::<2>().0.iter().zip(&self.gains) {
                    left += stereo[0] * volume;
                    right += stereo[1] * volume;
                }
                if boosted {
                    left = limit_boosted_sample(left);
                    right = limit_boosted_sample(right);
                }
                let sample = |value: f32| T::from_sample((value * gain).clamp(-1.0, 1.0));
                if frame.len() == 1 {
                    frame[0] = sample((left + right) * 0.5);
                } else {
                    frame[0] = sample(left);
                    frame[1] = sample(right);
                }
            }
            self.current.nth(count * stride - 1);
            self.consumed += count;
            remaining = tail;
        }
    }
}
