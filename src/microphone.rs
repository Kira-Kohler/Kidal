use crate::audio_router::AudioBuffer;
use crate::platform::Hotkey;
use crate::process_audio::{TICKS_PER_SECOND, qpc_100ns};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_MENU, VK_SHIFT,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum MicMode {
    #[default]
    Off,
    Open,
    PushToTalk,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct MicrophoneSettings {
    pub mode: MicMode,
    pub hotkey: Hotkey,
    pub device: Option<String>,
    pub volume: u32,
}

impl Default for MicrophoneSettings {
    fn default() -> Self {
        Self {
            mode: MicMode::Off,
            hotkey: Hotkey {
                key: u32::from(b'F'),
                ctrl: false,
                shift: false,
                alt: false,
            },
            device: None,
            volume: 100,
        }
    }
}

impl MicrophoneSettings {
    pub(crate) fn enabled(&self) -> bool {
        self.mode != MicMode::Off
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        if !self.enabled() {
            return Ok(());
        }
        if self.volume > 200 {
            return Err("Choose a microphone volume between 0 and 200%.".into());
        }
        if self
            .device
            .as_deref()
            .is_some_and(|name| name.trim().is_empty() || name.contains('\0'))
        {
            return Err("Select a microphone or choose the Windows default.".into());
        }
        if self.mode == MicMode::PushToTalk && self.hotkey.validate().is_err() {
            return Err("Choose a valid push-to-talk key.".into());
        }
        Ok(())
    }

    pub(crate) fn held(&self) -> bool {
        self.active_with(|key| unsafe { GetAsyncKeyState(key) < 0 })
    }

    fn active_with(&self, down: impl Fn(i32) -> bool) -> bool {
        match self.mode {
            MicMode::Off => false,
            MicMode::Open => true,
            MicMode::PushToTalk => {
                let key = &self.hotkey;
                key.validate().is_ok()
                    && down(key.key as i32)
                    && (!key.ctrl || down(i32::from(VK_CONTROL.0)))
                    && (!key.alt || down(i32::from(VK_MENU.0)))
                    && (!key.shift || down(i32::from(VK_SHIFT.0)))
            }
        }
    }
}

pub(crate) fn input_devices() -> Vec<String> {
    let Ok(devices) = cpal::default_host().input_devices() else {
        return Vec::new();
    };
    let mut names = devices
        .filter_map(|device| device.name().ok())
        .collect::<Vec<_>>();
    names.sort_unstable();
    names.dedup();
    names
}

fn input_device(selected: Option<&str>) -> Result<cpal::Device, String> {
    let host = cpal::default_host();
    let Some(name) = selected else {
        return host.default_input_device().ok_or_else(|| {
            "No default microphone found. Choose an input or turn the microphone off.".into()
        });
    };
    let mut matches = host
        .input_devices()
        .map_err(|error| format!("Could not list microphones: {error}"))?
        .filter(|device| {
            device
                .name()
                .is_ok_and(|value| value.eq_ignore_ascii_case(name))
        });
    let device = matches.next().ok_or_else(|| {
        format!("Microphone unavailable: {name}. Reconnect it or choose another input.")
    })?;
    if matches.next().is_some() {
        return Err(format!(
            "Multiple microphones are named {name}. Rename one in Windows or choose the default input."
        ));
    }
    Ok(device)
}

pub(crate) fn start(
    settings: &MicrophoneSettings,
    buffer: Arc<AudioBuffer>,
    first_channel: usize,
    target_rate: u32,
    error: Arc<Mutex<Option<String>>>,
) -> Result<cpal::Stream, String> {
    settings.validate()?;
    if !settings.enabled() {
        return Err("The microphone is turned off.".into());
    }
    let device = input_device(settings.device.as_deref())?;
    let supported = device.default_input_config().map_err(|error| {
        format!("Could not read the microphone format. Check Windows microphone access. {error}")
    })?;
    let config = supported.config();
    if config.channels == 0 || config.sample_rate.0 == 0 || target_rate == 0 {
        return Err("The microphone reported an invalid audio format.".into());
    }
    let input = Input {
        settings: settings.clone(),
        buffer,
        first_channel,
        packet: Packet::new(settings, &config, target_rate),
        error,
    };
    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => input.build::<f32>(&device, &config),
        cpal::SampleFormat::I16 => input.build::<i16>(&device, &config),
        cpal::SampleFormat::I32 => input.build::<i32>(&device, &config),
        cpal::SampleFormat::I64 => input.build::<i64>(&device, &config),
        cpal::SampleFormat::U8 => input.build::<u8>(&device, &config),
        other => return Err(format!("Unsupported microphone format: {other:?}.")),
    }
    .map_err(|error| {
        format!("Could not open the microphone. Check Windows microphone access. {error}")
    })?;
    stream
        .play()
        .map_err(|error| format!("Could not start the microphone: {error}"))?;
    Ok(stream)
}

struct Input {
    settings: MicrophoneSettings,
    buffer: Arc<AudioBuffer>,
    first_channel: usize,
    packet: Packet,
    error: Arc<Mutex<Option<String>>>,
}

impl Input {
    fn build<T>(
        self,
        device: &cpal::Device,
        config: &cpal::StreamConfig,
    ) -> Result<cpal::Stream, cpal::BuildStreamError>
    where
        T: cpal::SizedSample,
        f32: cpal::FromSample<T>,
    {
        let Self {
            settings,
            buffer,
            first_channel,
            mut packet,
            error,
        } = self;
        device.build_input_stream(
            config,
            move |data: &[T], info| {
                let held = settings.held();
                let now = qpc_100ns();
                let timestamp = info
                    .timestamp()
                    .capture
                    .duration_since(&cpal::StreamInstant::new(0, 0))
                    .map(|value| (value.as_nanos() / 100) as u64)
                    .filter(|&value| value > 0 && value <= now)
                    .unwrap_or_else(|| {
                        let frames = (data.len() / packet.channels) as u64;
                        now.saturating_sub(frames * TICKS_PER_SECOND / packet.input_rate)
                    });
                if let Some((at, stereo)) = packet.convert(data, timestamp, now, held) {
                    buffer.mix::<f32>(at, first_channel, 2, stereo);
                }
            },
            move |message| {
                if let Ok(mut slot) = error.lock()
                    && slot.is_none()
                {
                    *slot = Some(format!("Microphone disconnected: {message}"));
                }
            },
            None,
        )
    }
}

struct Packet {
    input_rate: u64,
    output_rate: u64,
    channels: usize,
    gain: f32,
    push_to_talk: bool,
    pressed_at: Option<u64>,
    stereo: Vec<f32>,
}

impl Packet {
    fn new(settings: &MicrophoneSettings, config: &cpal::StreamConfig, target_rate: u32) -> Self {
        Self {
            input_rate: u64::from(config.sample_rate.0),
            output_rate: u64::from(target_rate),
            channels: usize::from(config.channels),
            gain: settings.volume as f32 * 0.01,
            push_to_talk: settings.mode == MicMode::PushToTalk,
            pressed_at: None,
            stereo: Vec::with_capacity(target_rate as usize / 10),
        }
    }

    fn convert<T>(
        &mut self,
        data: &[T],
        timestamp: u64,
        now: u64,
        held: bool,
    ) -> Option<(u64, &[f32])>
    where
        T: cpal::Sample,
        f32: cpal::FromSample<T>,
    {
        if !held {
            self.pressed_at = None;
            return None;
        }
        let frames = (data.len() / self.channels) as u64;
        let skip = if self.push_to_talk {
            let since = *self.pressed_at.get_or_insert(now);
            (since
                .saturating_sub(timestamp)
                .saturating_mul(self.input_rate))
            .div_ceil(TICKS_PER_SECOND)
        } else {
            0
        };
        if skip >= frames {
            return None;
        }
        let first = timestamp + (skip * TICKS_PER_SECOND).div_ceil(self.input_rate);
        let count = ((frames - skip) * self.output_rate + self.input_rate / 2) / self.input_rate;
        let right = usize::from(self.channels > 1);
        let sample = |frame: u64, channel: usize| {
            let value = data[frame as usize * self.channels + channel].to_sample::<f32>();
            if value.is_finite() { value } else { 0.0 }
        };
        self.stereo.clear();
        for index in 0..count {
            let position = index * self.input_rate;
            let source = skip + position / self.output_rate;
            let next = (source + 1).min(frames - 1);
            let weight = (position % self.output_rate) as f32 / self.output_rate as f32;
            for channel in [0, right] {
                let a = sample(source, channel);
                let b = sample(next, channel);
                self.stereo
                    .push(((a + (b - a) * weight) * self.gain).clamp(-1.0, 1.0));
            }
        }
        Some((first, &self.stereo))
    }
}
