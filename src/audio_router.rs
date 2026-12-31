mod levels;

use crate::audio_sources::{AudioSource, track_labels, validate_sources};
use crate::process_audio::{self, ProcessAudio, TICKS_PER_SECOND, qpc_100ns};
use levels::CaptureLevels;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2,
    IMMDeviceEnumerator, MMDeviceEnumerator, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_core::Interface;

pub(crate) const CAPTURE_STALL: Duration = Duration::from_secs(4);
const MIX_DELAY: u64 = TICKS_PER_SECOND / 10;

struct Process {
    parent: u32,
    name: String,
}

fn processes() -> Result<HashMap<u32, Process>, String> {
    let mut list = HashMap::new();
    unsafe {
        let handle = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).map_err(|e| e.to_string())?;
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(handle, &mut entry).is_ok() {
            loop {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|&n| n == 0)
                    .unwrap_or(entry.szExeFile.len());
                list.insert(
                    entry.th32ProcessID,
                    Process {
                        parent: entry.th32ParentProcessID,
                        name: String::from_utf16_lossy(&entry.szExeFile[..end]).to_lowercase(),
                    },
                );
                if Process32NextW(handle, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(handle);
    }
    Ok(list)
}

fn audio_sessions(devices: &IMMDeviceEnumerator) -> windows_core::Result<HashSet<u32>> {
    let mut pids = HashSet::new();
    unsafe {
        let outputs = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for n in 0..outputs.GetCount()? {
            let Ok(device) = outputs.Item(n) else {
                continue;
            };
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                continue;
            };
            let Ok(sessions) = manager.GetSessionEnumerator() else {
                continue;
            };
            for index in 0..sessions.GetCount()? {
                if let Ok(session) = sessions.GetSession(index)
                    && session
                        .GetState()
                        .is_ok_and(|s| s == AudioSessionStateActive)
                    && let Ok(details) = session.cast::<IAudioSessionControl2>()
                    && let Ok(pid) = details.GetProcessId()
                    && pid != 0
                {
                    pids.insert(pid);
                }
            }
        }
    }
    Ok(pids)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Route {
    track: usize,
    parent_track: Option<usize>,
}

fn ancestors(list: &HashMap<u32, Process>, pid: u32) -> impl Iterator<Item = (u32, &Process)> {
    let mut cursor = pid;
    std::iter::from_fn(move || {
        cursor = list.get(&cursor)?.parent;
        if cursor == 0 || cursor == pid {
            return None;
        }
        Some((cursor, list.get(&cursor)?))
    })
    .take(32)
}

fn is_helper(name: &str) -> bool {
    name.ends_with("helper.exe")
        || name.ends_with("subprocess.exe")
        || matches!(
            name,
            "msedgewebview2.exe" | "webviewhost.exe" | "renderer.exe" | "cef.exe" | "audio.exe"
        )
}

fn routes(
    list: &HashMap<u32, Process>,
    sessions: &HashSet<u32>,
    sources: &[AudioSource],
) -> HashMap<u32, Route> {
    let mut owners = HashMap::new();
    for &pid in sessions {
        let Some(process) = list.get(&pid).filter(|_| pid != 0) else {
            continue;
        };
        if process.name == "explorer.exe" && list.values().any(|entry| entry.parent == pid) {
            continue;
        }
        let mut candidate = pid;
        let mut track = AudioSource::track(&process.name, sources);
        if track.is_some() || is_helper(&process.name) {
            for (parent_pid, parent) in ancestors(list, pid) {
                if parent.name == "explorer.exe" {
                    break;
                }
                match AudioSource::track(&parent.name, sources) {
                    Some(group) if group != 0 && track.is_none_or(|t| group == t) => {
                        candidate = parent_pid;
                        track = Some(group);
                    }
                    None if is_helper(&parent.name) => continue,
                    _ => break,
                }
            }
        }
        owners.insert(candidate, track.unwrap_or(0));
    }
    owners
        .iter()
        .filter_map(|(&pid, &track)| {
            let parent_track = ancestors(list, pid).find_map(|(id, _)| owners.get(&id).copied());
            (parent_track != Some(track)).then_some((
                pid,
                Route {
                    track,
                    parent_track,
                },
            ))
        })
        .collect()
}

fn monitor(
    buffer: Arc<AudioBuffer>,
    stop: &AtomicBool,
    sources: &[AudioSource],
) -> Result<(), String> {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map_err(|e| e.to_string())?;
    }
    let _apartment = Apartment;
    let devices: IMMDeviceEnumerator = unsafe {
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.to_string())?
    };
    let labels = track_labels(sources);
    let mut workers: HashMap<u32, (ProcessAudio, Arc<Mutex<Route>>)> = HashMap::new();
    let mut last_sessions = HashSet::new();
    let mut active = HashMap::new();
    let mut last_scan = Instant::now();
    while !stop.load(Ordering::Acquire) {
        let sessions = audio_sessions(&devices)
            .map_err(|e| format!("Windows could not list audio sessions: {e}"))?;
        if sessions.is_empty() {
            last_sessions.clear();
            active.clear();
            workers.clear();
        } else if sessions != last_sessions || last_scan.elapsed() >= Duration::from_secs(2) {
            active = routes(&processes()?, &sessions, sources);
            workers.retain(|pid, _| active.contains_key(pid));
            last_sessions = sessions;
            last_scan = Instant::now();
        }
        for (&pid, &route) in &active {
            if stop.load(Ordering::Acquire) {
                break;
            }
            let label = &labels[route.track];
            if let Some((stream, target)) = workers.get(&pid) {
                if let Some(error) = stream.take_error() {
                    return Err(format!("Audio error on the {label} track: {error}"));
                }
                *target
                    .lock()
                    .map_err(|_| "The app audio route stopped.".to_owned())? = route;
            } else {
                let output = buffer.clone();
                let target = Arc::new(Mutex::new(route));
                let current = target.clone();
                match process_audio::start(pid, false, move |timestamp, samples| {
                    if let Ok(route) = current.lock().map(|value| *value) {
                        output.mix_route(timestamp, route, samples);
                    }
                }) {
                    Ok(stream) => {
                        workers.insert(pid, (stream, target));
                    }
                    Err(error) if processes()?.contains_key(&pid) => {
                        return Err(format!(
                            "Could not isolate audio for {label}. {error} Choose the system mix to record a single track."
                        ));
                    }
                    Err(_) => last_sessions.clear(),
                }
            }
        }
        for _ in 0..4 {
            if stop.load(Ordering::Acquire) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    Ok(())
}

struct Timeline {
    samples: Vec<f32>,
    emitted: u64,
}

pub(crate) struct AudioBuffer {
    epoch: OnceLock<u64>,
    rate: usize,
    channels: usize,
    levels: Option<CaptureLevels>,
    timeline: Mutex<Timeline>,
}

impl AudioBuffer {
    pub(crate) fn new(rate: usize, channels: usize) -> Self {
        Self {
            epoch: OnceLock::new(),
            rate,
            channels,
            levels: None,
            timeline: Mutex::new(Timeline {
                samples: vec![0.0; rate * channels * (CAPTURE_STALL.as_secs() as usize + 1)],
                emitted: 0,
            }),
        }
    }

    pub(crate) fn at(rate: usize, channels: usize, started_at: Instant) -> Self {
        let buffer = Self::new(rate, channels);
        let elapsed = (started_at.elapsed().as_nanos() / 100) as u64;
        let _ = buffer.epoch.set(qpc_100ns().saturating_sub(elapsed));
        buffer
    }

    pub(crate) fn with_capture_levels(mut self, desktop_channels: usize, separate: bool) -> Self {
        self.levels = Some(CaptureLevels::new(
            self.rate,
            self.channels,
            desktop_channels,
            separate,
        ));
        self
    }

    fn epoch(&self) -> u64 {
        *self.epoch.get_or_init(qpc_100ns)
    }

    fn due_at(&self, frames: u64) -> u64 {
        self.epoch() + MIX_DELAY + frames * TICKS_PER_SECOND / self.rate as u64
    }

    pub(crate) fn is_stalled(&self) -> bool {
        self.timeline.lock().is_ok_and(|timeline| {
            qpc_100ns().saturating_sub(self.due_at(timeline.emitted))
                >= CAPTURE_STALL.as_secs() * TICKS_PER_SECOND
        })
    }

    pub(crate) fn mix<T>(
        &self,
        timestamp: u64,
        first_channel: usize,
        input_channels: usize,
        data: &[T],
    ) where
        T: cpal::Sample,
        f32: cpal::FromSample<T>,
    {
        self.mix_channels(timestamp, first_channel, input_channels, data, None);
    }

    fn mix_route(&self, timestamp: u64, route: Route, samples: &[f32]) {
        self.mix_channels(
            timestamp,
            route.track * 2,
            2,
            samples,
            route.parent_track.map(|index| index * 2),
        );
    }

    fn mix_channels<T>(
        &self,
        timestamp: u64,
        first_channel: usize,
        input_channels: usize,
        data: &[T],
        parent_channel: Option<usize>,
    ) where
        T: cpal::Sample,
        f32: cpal::FromSample<T>,
    {
        let ticks = timestamp as i128 - self.epoch() as i128;
        let first = (ticks * self.rate as i128 + i128::from(TICKS_PER_SECOND / 2))
            .div_euclid(i128::from(TICKS_PER_SECOND));
        let Ok(mut timeline) = self.timeline.lock() else {
            return;
        };
        let offset = first - i128::from(timeline.emitted);
        let capacity = timeline.samples.len() / self.channels;
        let frames = data.len() / input_channels;
        if offset >= capacity as i128 || offset + frames as i128 <= 0 {
            return;
        }
        let skip = (-offset).max(0) as usize;
        let start = offset.max(0) as usize;
        let mut frame = (timeline.emitted as usize + start) % capacity;
        for input in data
            .chunks_exact(input_channels)
            .skip(skip)
            .take(capacity - start)
        {
            let base = frame * self.channels;
            for (index, sample) in input.iter().enumerate() {
                let value = sample.to_sample::<f32>();
                if value.is_finite() {
                    timeline.samples[base + first_channel + index] += value;
                    if let Some(parent) = parent_channel {
                        timeline.samples[base + parent + index] -= value;
                    }
                }
            }
            frame = (frame + 1) % capacity;
        }
    }

    fn read_block(&self, current: &mut [f32], next: &mut [f32]) -> Result<u64, String> {
        let mut timeline = self
            .timeline
            .lock()
            .map_err(|_| "The audio mixer stopped unexpectedly.".to_owned())?;
        let capacity = timeline.samples.len();
        let mut index = (timeline.emitted as usize * self.channels) % capacity;
        for sample in &mut *current {
            *sample = std::mem::take(&mut timeline.samples[index]);
            index = (index + 1) % capacity;
        }
        for sample in next {
            *sample = timeline.samples[index];
            index = (index + 1) % capacity;
        }
        timeline.emitted += (current.len() / self.channels) as u64;
        Ok(timeline.emitted)
    }

    fn write_samples(samples: &[f32], bytes: &mut [u8]) {
        for (sample, dest) in samples.iter().zip(bytes.as_chunks_mut::<4>().0) {
            *dest = sample.clamp(-1.0, 1.0).to_le_bytes();
        }
    }

    pub(crate) fn write_to(
        &self,
        sink: &mut impl Write,
        stop: &AtomicBool,
        mut check: impl FnMut() -> Result<(), String>,
    ) -> Result<(), String> {
        let block = (self.rate / 100).max(1);
        let mut levels = self.levels.clone();
        let mut current = vec![0.0; block * self.channels];
        let mut next = vec![0.0; if levels.is_some() { current.len() } else { 0 }];
        let mut bytes = vec![0; current.len() * 4];
        let mut emitted = 0;
        while !stop.load(Ordering::Acquire) {
            check()?;
            let due = self.due_at(emitted);
            let now = qpc_100ns();
            if now < due {
                std::thread::sleep(Duration::from_nanos((due - now).min(100_000) * 100));
                continue;
            }
            emitted = self.read_block(&mut current, &mut next)?;
            if let Some(levels) = &mut levels {
                levels.process(&mut current, &next);
            }
            Self::write_samples(&current, &mut bytes);
            if let Err(error) = sink.write_all(&bytes) {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                return Err(format!("Audio capture was interrupted: {error}"));
            }
        }
        Ok(())
    }
}

pub fn record(
    mut stdin: impl Write,
    stop: Arc<AtomicBool>,
    buffer: Arc<AudioBuffer>,
    sources: Vec<AudioSource>,
) -> Result<(), String> {
    validate_sources(&sources)?;
    let (errors_tx, errors) = mpsc::channel();
    let worker_stop = stop.clone();
    let output = buffer.clone();
    let worker = std::thread::Builder::new()
        .name("audio-sessions".into())
        .spawn(move || {
            if let Err(message) = monitor(output, &worker_stop, &sources) {
                let _ = errors_tx.send(message);
            }
        })
        .map_err(|e| format!("Could not start the audio mixer: {e}"))?;
    let result = buffer.write_to(&mut stdin, &stop, || match errors.try_recv() {
        Ok(error) => Err(error),
        Err(mpsc::TryRecvError::Disconnected) if !stop.load(Ordering::Acquire) => {
            Err("The app audio mixer stopped.".to_owned())
        }
        _ => Ok(()),
    });
    stop.store(true, Ordering::Release);
    let _ = worker.join();
    result
}
