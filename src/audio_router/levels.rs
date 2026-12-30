const MAX_GAIN: f32 = 3.981_071_7;
const PEAK_LIMIT: f32 = 0.84;
const BOOST_CEILING: f32 = 0.72;
const RMS_TARGET: f32 = 0.18;
const ACTIVE_PEAK: f32 = 0.006;

#[derive(Clone)]
pub(crate) struct CaptureLevels {
    rate: usize,
    channels: usize,
    desktop_channels: usize,
    separate: bool,
    gain: f32,
    hold_frames: usize,
}

impl CaptureLevels {
    pub(crate) fn new(
        rate: usize,
        channels: usize,
        desktop_channels: usize,
        separate: bool,
    ) -> Self {
        Self {
            rate,
            channels,
            desktop_channels,
            separate,
            gain: 1.0,
            hold_frames: 0,
        }
    }

    fn frame_peak(&self, frame: &[f32]) -> f32 {
        if self.separate {
            let mut left = 0.0;
            let mut right = 0.0;
            let mut peak = 0.0_f32;
            for &[l, r] in frame.as_chunks::<2>().0 {
                peak = peak.max(l.abs()).max(r.abs());
                left += l;
                right += r;
            }
            return peak.max(left.abs()).max(right.abs());
        }
        let (desktop, mic) = frame.split_at(self.desktop_channels);
        let [l, r] = match desktop {
            [] => [0.0; 2],
            [mono] => [*mono; 2],
            [l, r] => [*l, *r],
            [l, r, surround @ ..] => {
                let extra = surround.iter().map(|s| s.abs()).sum::<f32>();
                let voice = mic.iter().fold(0.0_f32, |p, s| p.max(s.abs()));
                return l.abs().max(r.abs()) + extra + voice;
            }
        };
        let peak = l.abs().max(r.abs());
        if let [ml, mr] = mic {
            peak.max(ml.abs())
                .max(mr.abs())
                .max((l + ml).abs())
                .max((r + mr).abs())
        } else {
            peak
        }
    }

    fn measure(&self, samples: &[f32]) -> (f32, f32) {
        let mut peak = 0.0_f32;
        let mut power = 0.0;
        for frame in samples.chunks_exact(self.channels) {
            let level = self.frame_peak(frame);
            peak = peak.max(level);
            power += level * level;
        }
        (
            peak,
            (power / (samples.len() / self.channels).max(1) as f32).sqrt(),
        )
    }

    fn ceiling(peak: f32) -> f32 {
        if peak <= BOOST_CEILING / MAX_GAIN {
            MAX_GAIN
        } else {
            (PEAK_LIMIT / peak).min((BOOST_CEILING / peak).max(1.0))
        }
    }

    pub(crate) fn process(&mut self, current: &mut [f32], next: &[f32]) {
        let frames = current.len() / self.channels;
        if frames == 0 {
            return;
        }
        let (peak, rms) = self.measure(current);
        let (ahead, ahead_rms) = self.measure(next);
        let waking = self.hold_frames == 0 && peak.max(ahead) >= ACTIVE_PEAK;
        self.hold_frames = if peak.max(ahead) >= ACTIVE_PEAK {
            self.rate / 3
        } else {
            self.hold_frames.saturating_sub(frames)
        };
        let target = if self.hold_frames == 0 {
            1.0
        } else {
            (RMS_TARGET / rms.max(ahead_rms).max(0.001)).clamp(1.0, MAX_GAIN)
        };
        let start = self.gain.min(Self::ceiling(peak));
        let seconds = if waking && peak < ACTIVE_PEAK {
            0.004
        } else if target < start {
            0.045
        } else if waking {
            0.020
        } else {
            0.25
        };
        let decay = (-(frames as f32) / (seconds * self.rate as f32)).exp();
        self.gain = (target + (start - target) * decay).min(Self::ceiling(peak.max(ahead)));
        let step = (self.gain - start) / frames as f32;
        for (index, frame) in current.chunks_exact_mut(self.channels).enumerate() {
            let gain = start + step * (index + 1) as f32;
            for sample in frame {
                *sample *= gain;
            }
        }
    }
}
