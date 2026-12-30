use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::time::Duration;

const WAV: &[u8] = include_bytes!("../../assets/ClipSaved.wav");
const SAMPLE_RATE: u32 = 44_100;
const PCM: &[[u8; 6]] = WAV.split_at(44).1.as_chunks::<6>().0;

#[derive(Clone)]
pub(crate) struct ClipSound {
    requests: SyncSender<u8>,
    volume: Arc<AtomicU8>,
    failed: Arc<AtomicBool>,
}

impl ClipSound {
    pub(crate) fn new(volume: u8) -> Self {
        let (requests, receiver) = mpsc::sync_channel(1);
        let failed = Arc::new(AtomicBool::new(false));
        let worker_failed = failed.clone();
        let _ = std::thread::Builder::new()
            .name("clip-sound".into())
            .spawn(move || {
                let duration = Duration::from_secs_f64(PCM.len() as f64 / SAMPLE_RATE as f64)
                    + Duration::from_millis(200);
                while let Ok(mut volume) = receiver.recv() {
                    loop {
                        let Ok(_stream) = start_output(volume, worker_failed.clone()) else {
                            worker_failed.store(true, Ordering::Relaxed);
                            break;
                        };
                        let Ok(next) = receiver.recv_timeout(duration) else {
                            break;
                        };
                        volume = next;
                    }
                }
            });
        Self {
            requests,
            volume: Arc::new(AtomicU8::new(volume.clamp(1, 100))),
            failed,
        }
    }

    pub(crate) fn set_volume(&self, volume: u8) {
        self.volume.store(volume.clamp(1, 100), Ordering::Relaxed);
    }

    pub(crate) fn play(&self) {
        let volume = self.volume.load(Ordering::Relaxed);
        if let Err(TrySendError::Disconnected(_)) = self.requests.try_send(volume) {
            self.failed.store(true, Ordering::Relaxed);
        }
    }

    pub(crate) fn take_error(&self) -> bool {
        self.failed.swap(false, Ordering::Relaxed)
    }
}

fn start_output(volume: u8, failed: Arc<AtomicBool>) -> Result<cpal::Stream, ()> {
    let device = cpal::default_host().default_output_device().ok_or(())?;
    let supported = device.default_output_config().map_err(|_| ())?;
    let config = supported.config();
    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => output_stream::<f32>(&device, &config, volume, failed),
        cpal::SampleFormat::I16 => output_stream::<i16>(&device, &config, volume, failed),
        cpal::SampleFormat::I32 => output_stream::<i32>(&device, &config, volume, failed),
        cpal::SampleFormat::U16 => output_stream::<u16>(&device, &config, volume, failed),
        cpal::SampleFormat::F64 => output_stream::<f64>(&device, &config, volume, failed),
        _ => return Err(()),
    }
    .map_err(|_| ())?;
    stream.play().map_err(|_| ())?;
    Ok(stream)
}

fn output_stream<T: cpal::SizedSample + cpal::FromSample<f32>>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    volume: u8,
    failed: Arc<AtomicBool>,
) -> Result<cpal::Stream, cpal::BuildStreamError> {
    let channels = usize::from(config.channels);
    let step = SAMPLE_RATE as f64 / config.sample_rate.0 as f64;
    let mut position = 0.0;
    device.build_output_stream(
        config,
        move |output: &mut [T], _| render(output, channels, &mut position, step, volume),
        move |_| failed.store(true, Ordering::Relaxed),
        None,
    )
}

fn stereo_sample(frame: &[u8; 6]) -> [f32; 2] {
    let [a, b, c, d, e, f] = *frame;
    [
        i32::from_le_bytes([0, a, b, c]),
        i32::from_le_bytes([0, d, e, f]),
    ]
    .map(|value| value as f32 / 2_147_483_648.0)
}

fn render<T: cpal::SizedSample + cpal::FromSample<f32>>(
    output: &mut [T],
    channels: usize,
    position: &mut f64,
    step: f64,
    volume: u8,
) {
    output.fill(T::from_sample(0.0));
    let gain = f32::from(volume.min(100)) / 100.0;
    for frame in output.chunks_exact_mut(channels) {
        let index = *position as usize;
        let Some(current) = PCM.get(index) else { break };
        let [left, right] = stereo_sample(current);
        let [next_left, next_right] = stereo_sample(PCM.get(index + 1).unwrap_or(&[0; 6]));
        let fraction = position.fract() as f32;
        let left = (left + (next_left - left) * fraction) * gain;
        let right = (right + (next_right - right) * fraction) * gain;
        if channels == 1 {
            frame[0] = T::from_sample((left + right) * 0.5);
        } else {
            frame[0] = T::from_sample(left);
            frame[1] = T::from_sample(right);
        }
        *position += step;
    }
}
