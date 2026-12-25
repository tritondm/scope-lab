//! Level and stereo meters: peak with hold, RMS, clipping, phase correlation.
//!
//! All times are counted in samples, so the readings do not depend on the frame rate.

/// Lowest level shown, in dBFS.
pub const DB_MIN: f32 = -60.0;
/// Averaging time of RMS and correlation.
const INTEGRATION_S: f32 = 0.3;
const PEAK_FALL_DB_PER_S: f32 = 20.0;
const HOLD_S: f32 = 2.0;
/// How fast the stereo picture zooms back in when the signal gets quieter.
const ZOOM_FALL_DB_PER_S: f32 = 6.0;

#[derive(Clone, Copy, Default)]
pub struct Channel {
    peak: f32,
    hold: f32,
    hold_left: f32,
    square: f32,
    /// A sample reached full scale since the last reset.
    pub clipped: bool,
}

impl Channel {
    pub fn peak_db(&self) -> f32 {
        db(self.peak)
    }
    /// Highest peak of the last two seconds.
    pub fn hold_db(&self) -> f32 {
        db(self.hold)
    }
    /// RMS level; like a peak meter it reads 3 dB less for a sine than its peak.
    pub fn rms_db(&self) -> f32 {
        db(self.square.sqrt())
    }
}

#[derive(Default)]
pub struct Meter {
    pub channels: [Channel; 2],
    product: f32,
    envelope: f32,
}

impl Meter {
    pub fn process(&mut self, frames: &[[f32; 2]], sample_rate: f32) {
        let smooth = 1.0 - (-1.0 / (INTEGRATION_S * sample_rate)).exp();
        let fall = |db_per_s: f32| 10.0_f32.powf(-db_per_s / 20.0 / sample_rate);
        let (peak_fall, zoom_fall) = (fall(PEAK_FALL_DB_PER_S), fall(ZOOM_FALL_DB_PER_S));
        for frame in frames {
            for (c, s) in self.channels.iter_mut().zip(frame) {
                let a = s.abs();
                c.peak = a.max(c.peak * peak_fall);
                c.hold_left -= 1.0;
                if a >= c.hold || c.hold_left <= 0.0 {
                    c.hold = c.peak;
                    c.hold_left = HOLD_S * sample_rate;
                }
                c.square += (s * s - c.square) * smooth;
                c.clipped |= a >= 1.0;
            }
            self.product += (frame[0] * frame[1] - self.product) * smooth;
            self.envelope = frame[0].abs().max(frame[1].abs()).max(self.envelope * zoom_fall);
        }
    }

    /// +1: both channels are the same (mono), 0: unrelated, −1: out of phase.
    /// `None` if a channel is silent, because then there is nothing to compare.
    pub fn correlation(&self) -> Option<f32> {
        let [l, r] = self.channels.map(|c| c.square);
        (l.min(r) > 1e-8).then(|| (self.product / (l * r).sqrt()).clamp(-1.0, 1.0))
    }

    /// Factor that makes the current signal fill the stereo picture, at most 40 dB.
    pub fn zoom(&self) -> f32 {
        1.0 / self.envelope.clamp(0.01, 1.0)
    }

    pub fn reset_clip(&mut self) {
        self.channels.iter_mut().for_each(|c| c.clipped = false);
    }
}

fn db(amplitude: f32) -> f32 {
    20.0 * amplitude.max(1e-6).log10()
}

/// Position of a frame in the stereo picture: mono is vertical, left leans to the left.
/// Both values stay within −1..=1 for signals up to full scale.
pub fn stereo_point([l, r]: [f32; 2]) -> (f32, f32) {
    ((r - l) / 2.0, (l + r) / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;

    fn stereo(n: usize, f: impl Fn(f32) -> [f32; 2]) -> Vec<[f32; 2]> {
        (0..n).map(|i| f(std::f32::consts::TAU * 1000.0 * i as f32 / SR)).collect()
    }

    fn measure(frames: &[[f32; 2]]) -> Meter {
        let mut m = Meter::default();
        m.process(frames, SR);
        m
    }

    #[test]
    fn sine_reads_its_peak_and_rms_per_channel() {
        let m = measure(&stereo(144_000, |p| [0.5 * p.sin(), 0.05 * p.sin()]));
        for (c, peak) in m.channels.iter().zip([-6.02, -26.02]) {
            assert!((c.peak_db() - peak).abs() < 0.1, "{}", c.peak_db());
            assert!((c.rms_db() - (peak - 3.01)).abs() < 0.1, "{}", c.rms_db());
        }
    }

    #[test]
    fn correlation_tells_mono_wide_and_inverted_apart() {
        let corr = |f: fn(f32) -> [f32; 2]| measure(&stereo(144_000, f)).correlation().unwrap();
        assert!(corr(|p| [p.sin(), p.sin() * 0.3]) > 0.99);
        assert!(corr(|p| [p.sin(), p.cos()]).abs() < 0.02);
        assert!(corr(|p| [p.sin(), -p.sin()]) < -0.99);
        assert_eq!(measure(&stereo(48_000, |p| [p.sin(), 0.0])).correlation(), None);
    }

    #[test]
    fn hold_outlasts_the_peak_and_then_lets_go() {
        let mut m = measure(&[[0.5; 2]]);
        m.process(&vec![[0.0; 2]; 48_000], SR);
        assert!((m.channels[0].hold_db() + 6.02).abs() < 0.1);
        assert!((m.channels[0].peak_db() + 26.02).abs() < 0.2, "{}", m.channels[0].peak_db());
        m.process(&vec![[0.0; 2]; 60_000], SR);
        assert!(m.channels[0].hold_db() < -40.0);
    }

    #[test]
    fn clipping_stays_until_reset() {
        let mut m = measure(&[[1.0, 0.9]]);
        m.process(&vec![[0.0; 2]; 48_000], SR);
        assert_eq!(m.channels.map(|c| c.clipped), [true, false]);
        m.reset_clip();
        assert!(!m.channels[0].clipped);
    }

    #[test]
    fn readings_do_not_depend_on_the_block_size() {
        let frames = stereo(48_000, |p| [0.7 * p.sin(), 0.4 * p.cos()]);
        let whole = measure(&frames);
        let mut parts = Meter::default();
        frames.chunks(777).for_each(|c| parts.process(c, SR));
        assert_eq!(whole.channels[0].rms_db(), parts.channels[0].rms_db());
        assert_eq!(whole.channels[1].hold_db(), parts.channels[1].hold_db());
    }

    #[test]
    fn stereo_picture_directions() {
        assert_eq!(stereo_point([1.0, 1.0]), (0.0, 1.0));
        assert_eq!(stereo_point([1.0, -1.0]), (-1.0, 0.0));
        assert!(stereo_point([1.0, 0.0]).0 < 0.0);
    }
}
