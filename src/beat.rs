//! Tempo in beats per minute, and hits in the lows, mids and highs.
//!
//! Every 5 ms the levels of all frequencies are compared with those shortly before. What got
//! louder is an onset. The tempo is the distance at which the onsets of the last seconds
//! repeat themselves. Time is counted in samples, so the frame rate does not matter.

use crate::dsp::Spectrum;
use std::collections::VecDeque;

pub const BANDS: usize = 3;
/// Upper limits of the lows and the mids in Hz.
const SPLIT: [f32; 2] = [160.0, 2500.0];
/// Onset values per second (roughly, the exact number depends on the sample rate).
const HOPS_PER_S: f32 = 200.0;
/// Onsets compare with the levels this many hops ago.
const LOOK_BACK: usize = 4;
/// Quieter components are treated as silence.
const FLOOR_DB: f32 = -75.0;
/// So are those this far below the loudest of their band; they mostly flutter.
const DEPTH_DB: f32 = 30.0;
/// Seconds of onsets the tempo is taken from, and how many are needed for a first result.
const WINDOW_S: f32 = 12.0;
const FIRST_S: f32 = 4.0;
/// Seconds that are enough to notice that somebody turns the tempo knob.
const RECENT_S: f32 = 3.5;
/// Seconds between two estimates.
const ESTIMATE_S: f32 = 0.25;
const BPM_MIN: f32 = 60.0;
const BPM_MAX: f32 = 200.0;
/// How alike the onsets must be one beat later, from 0 (unrelated) to 1 (the same).
const MIN_LIKENESS: f32 = 0.2;
/// Estimates in a row that must agree before another tempo replaces the one shown.
const AGREE: usize = 5;
/// dB each band must rise, on average, to count as a hit. The lows consist of few
/// components, so they waver more.
const HIT_DB: [f32; BANDS] = [6.0, 2.5, 2.5];
/// Seconds until the next hit of the same band can follow.
const HIT_GAP_S: f32 = 0.07;
/// Seconds in which the light of a hit fades to about a third.
const GLOW_S: f32 = 0.12;

/// One frequency range: finds its hits.
#[derive(Clone, Copy)]
struct Band {
    /// Loudest level of late in dB, sinking slowly.
    peak: f32,
    mean: f32,
    glow: f32,
    wait: f32,
}

impl Band {
    const SILENT: Self = Self { peak: FLOOR_DB, mean: 0.0, glow: 0.0, wait: 0.0 };
}

pub struct Beat {
    rate: f32,
    /// Samples between two onset values.
    hop: usize,
    buffer: Vec<f32>,
    spectrum: Spectrum,
    /// Levels of the last hops, oldest first.
    levels: VecDeque<Vec<f32>>,
    bands: [Band; BANDS],
    onsets: VecDeque<f32>,
    until_estimate: usize,
    /// Tempo shown, and estimates that differ from it.
    bpm: Option<f32>,
    others: Vec<f32>,
    /// What the last seconds alone said before, if it differs from the tempo shown.
    turned: Option<f32>,
    /// Whether the latest estimate found a tempo.
    live: bool,
}

impl Beat {
    pub fn new(rate: f32) -> Self {
        // About 43 ms: long enough to keep low notes steady.
        let size = ((rate / 24.0) as usize).next_power_of_two();
        Self {
            rate,
            hop: ((rate / HOPS_PER_S).round() as usize).max(1),
            buffer: Vec::new(),
            spectrum: Spectrum::new(size),
            levels: VecDeque::new(),
            bands: [Band::SILENT; BANDS],
            onsets: VecDeque::new(),
            until_estimate: 0,
            bpm: None,
            others: Vec::new(),
            turned: None,
            live: false,
        }
    }

    pub fn rate(&self) -> f32 {
        self.rate
    }

    /// The last tempo found. It stays when the music stops.
    pub fn bpm(&self) -> Option<f32> {
        self.bpm
    }

    /// Whether the tempo is being heard right now.
    pub fn live(&self) -> bool {
        self.live
    }

    /// Light of the lows, mids and highs: 1 at a hit, then fading to 0.
    pub fn glow(&self) -> [f32; BANDS] {
        self.bands.map(|b| b.glow)
    }

    /// Some sound was missed. The onsets before and after it do not fit together.
    pub fn skip(&mut self) {
        self.buffer.clear();
        self.levels.clear();
        self.onsets.clear();
        self.until_estimate = 0;
        self.live = false;
    }

    pub fn process(&mut self, frames: &[[f32; 2]]) {
        self.buffer.extend(frames.iter().map(|[l, r]| (l + r) / 2.0));
        let size = self.spectrum.size();
        let mut start = 0;
        while start + size <= self.buffer.len() {
            self.spectrum.process(&self.buffer[start..start + size], f32::INFINITY);
            self.step();
            start += self.hop;
        }
        self.buffer.drain(..start);
    }

    fn hops_per_s(&self) -> f32 {
        self.rate / self.hop as f32
    }

    /// Takes in the spectrum of one hop.
    fn step(&mut self) {
        let per_s = self.hops_per_s();
        let now: Vec<f32> = self.spectrum.db.iter().map(|db| db.max(FLOOR_DB)).collect();
        let mut rise = [0.0; BANDS];
        if self.levels.len() == LOOK_BACK {
            let before = self.levels.pop_front().unwrap();
            let bin = |hz: f32| ((hz * self.spectrum.size() as f32 / self.rate).round() as usize).min(now.len() - 1);
            let edges = [1, bin(SPLIT[0]) + 1, bin(SPLIT[1]) + 1, bin(16_000.0) + 1];
            for (band, rise) in rise.iter_mut().enumerate() {
                let (from, to) = (edges[band], edges[band + 1].min(now.len()));
                let b = &mut self.bands[band];
                b.peak = now[from..to].iter().copied().fold(b.peak - 10.0 / per_s, f32::max);
                let floor = (b.peak - DEPTH_DB).max(FLOOR_DB);
                let sum: f32 = (from..to).map(|k| (now[k] - before[k].max(floor)).max(0.0)).sum();
                *rise = sum / to.saturating_sub(from).max(1) as f32;
            }
        }
        self.levels.push_back(now);

        for ((b, rise), least) in self.bands.iter_mut().zip(rise).zip(HIT_DB) {
            b.glow *= (-1.0 / (GLOW_S * per_s)).exp();
            b.wait -= 1.0 / per_s;
            if rise > least.max(2.5 * b.mean) && b.wait <= 0.0 {
                b.glow = 1.0;
                b.wait = HIT_GAP_S;
            }
            b.mean += (rise - b.mean) / per_s;
        }

        self.onsets.push_back(rise.iter().sum());
        if self.onsets.len() > (WINDOW_S * per_s) as usize {
            self.onsets.pop_front();
        }
        if self.until_estimate > 0 {
            self.until_estimate -= 1;
        } else if self.onsets.len() >= (FIRST_S * per_s) as usize {
            self.until_estimate = (ESTIMATE_S * per_s) as usize;
            let recent = self.onsets.len() - (RECENT_S * per_s) as usize;
            let onsets = self.onsets.make_contiguous();
            let latest = tempo(&onsets[recent..], per_s);
            if self.knob_turned(latest) {
                // The older onsets still have the old tempo.
                self.onsets.drain(..recent);
                self.bpm = latest;
                self.live = true;
                self.others.clear();
            } else {
                let found = tempo(self.onsets.make_contiguous(), per_s);
                self.follow(found);
            }
        }
    }

    /// Whether the last seconds agree twice on a tempo somewhat off the one shown. Large jumps
    /// do not count: a short stretch of music is easily heard at 4/3 or twice its tempo.
    fn knob_turned(&mut self, latest: Option<f32>) -> bool {
        let before = self.turned.take();
        let (Some(new), Some(shown)) = (latest, self.bpm) else { return false };
        if !(0.02..0.24).contains(&(new / shown - 1.0).abs()) {
            return false;
        }
        self.turned = Some(new);
        before.is_some_and(|b| near(new, b))
    }

    /// Keeps the tempo steady: small changes glide, a different tempo has to prove itself.
    fn follow(&mut self, found: Option<f32>) {
        let was_live = std::mem::replace(&mut self.live, found.is_some());
        let Some(mut new) = found else {
            self.others.clear();
            return;
        };
        // Half and double the tempo fit the same music. Stay with one while it plays.
        if was_live && let Some(shown) = self.bpm {
            new = [new, new / 2.0, new * 2.0].into_iter().find(|&b| near(b, shown)).unwrap_or(new);
        }
        match self.bpm {
            None => self.bpm = Some(new),
            Some(old) if near(new, old) => {
                self.bpm = Some(old + (new - old) * 0.4);
                self.others.clear();
            }
            Some(_) => {
                if self.others.last().is_some_and(|&last| !near(new, last)) {
                    self.others.clear();
                }
                self.others.push(new);
                if self.others.len() >= AGREE {
                    self.bpm = Some(new);
                    self.others.clear();
                }
            }
        }
    }
}

fn near(a: f32, b: f32) -> bool {
    (a / b - 1.0).abs() < 0.02
}

/// Tempo of a row of onset values, or `None` without a clear beat.
fn tempo(onsets: &[f32], per_s: f32) -> Option<f32> {
    let n = onsets.len();
    let mean = onsets.iter().sum::<f32>() / n as f32;
    let x: Vec<f32> = onsets.iter().map(|o| o - mean).collect();
    let energy = x.iter().map(|v| v * v).sum::<f32>() / n as f32;
    // Noise gets louder somewhere all the time, but never much more than usual.
    if energy < 1e-2 || energy.sqrt() < 0.35 * mean {
        return None;
    }
    // How alike the onsets are to themselves `lag` hops later, up to 2/3 of the window.
    let likeness: Vec<f32> = (0..n * 2 / 3)
        .map(|lag| x[lag..].iter().zip(&x).map(|(a, b)| a * b).sum::<f32>() / (n - lag) as f32 / energy)
        .collect();
    let at = |lag: f32| {
        let i = lag as usize;
        match (likeness.get(i), likeness.get(i + 1)) {
            (Some(a), Some(b)) => a + (b - a) * lag.fract(),
            _ => 0.0,
        }
    };

    // Even steps repeat at every multiple of a step. The beat is the one that also splits
    // into halves and quarters and adds up to bars. Of those, a medium tempo wins.
    let score = |lag: f32| {
        let bpm = 60.0 * per_s / lag;
        let medium = (-0.5 * ((bpm / 120.0).log2() / 0.7).powi(2)).exp();
        let fit = at(lag) + 0.5 * (at(lag * 2.0) + at(lag / 2.0)) + 0.25 * (at(lag * 4.0) + at(lag / 4.0));
        fit * medium
    };
    let (shortest, longest) = (60.0 * per_s / BPM_MAX, 60.0 * per_s / BPM_MIN);
    let steps = ((longest - shortest) * 2.0) as usize;
    let best = (0..=steps)
        .map(|i| shortest + i as f32 / 2.0)
        .max_by(|a, b| score(*a).total_cmp(&score(*b)))?;
    // The highest point next to `lag`, between the hops.
    let refine = |lag: f32, reach: usize| -> Option<f32> {
        let mid = lag.round() as usize;
        let i = (mid.saturating_sub(reach).max(1)..=mid + reach)
            .filter(|&i| i + 1 < likeness.len())
            .max_by(|&a, &b| likeness[a].total_cmp(&likeness[b]))?;
        let (a, b, c) = (likeness[i - 1], likeness[i], likeness[i + 1]);
        let curve = a - 2.0 * b + c;
        let offset = if curve < -1e-6 { (0.5 * (a - c) / curve).clamp(-0.5, 0.5) } else { 0.0 };
        Some(i as f32 + offset)
    };
    let mut period = refine(best, 3)?;
    if at(period) < MIN_LIKENESS {
        return None;
    }
    // The same error of a fraction of a hop counts less the more beats it is spread over.
    let mut beats = 2.0;
    while let Some(lag) = refine(period * beats, 3) {
        if at(lag) < MIN_LIKENESS / 2.0 {
            break;
        }
        period = lag / beats;
        beats *= 2.0;
    }
    Some(60.0 * per_s / period)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decaying notes, `steps` per beat, with the frequency given by the number of the step.
    fn notes(rate: f32, bpm: f32, steps: f32, seconds: f32, hz: impl Fn(usize) -> f32) -> Vec<[f32; 2]> {
        let step = 60.0 / bpm / steps;
        (0..(seconds * rate) as usize)
            .map(|i| {
                let t = i as f32 / rate;
                let number = (t / step) as usize;
                let age = t - number as f32 * step;
                // A saw wave whose level falls, like a short synth note.
                let v = ((age * hz(number)).fract() - 0.5) * (-age * 14.0).exp() * (age * 1000.0).min(1.0);
                [v; 2]
            })
            .collect()
    }

    fn heard(rate: f32, sound: &[[f32; 2]]) -> Beat {
        let mut beat = Beat::new(rate);
        sound.chunks(800).for_each(|c| beat.process(c));
        beat
    }

    #[track_caller]
    fn assert_bpm(beat: &Beat, bpm: f32) {
        let found = beat.bpm().expect("no tempo found");
        assert!((found - bpm).abs() < 0.25, "{found} instead of {bpm}");
    }

    #[test]
    fn finds_the_tempo_of_a_sequence() {
        let line = [55.0, 55.0, 110.0, 65.4, 55.0, 82.4, 55.0, 98.0];
        for rate in [44_100.0, 48_000.0, 96_000.0] {
            for bpm in [87.0, 100.0, 124.5, 133.3, 150.0] {
                let sound = notes(rate, bpm, 4.0, 14.0, |i| line[i % 8]);
                assert_bpm(&heard(rate, &sound), bpm);
            }
        }
    }

    #[test]
    fn finds_the_tempo_of_even_steps() {
        for bpm in [96.0, 120.0, 140.0] {
            assert_bpm(&heard(48_000.0, &notes(48_000.0, bpm, 4.0, 14.0, |_| 110.0)), bpm);
        }
    }

    #[test]
    fn follows_a_new_tempo_and_keeps_it_after_the_music() {
        let mut beat = heard(48_000.0, &notes(48_000.0, 100.0, 2.0, 14.0, |_| 110.0));
        beat.process(&notes(48_000.0, 128.0, 2.0, 16.0, |_| 110.0));
        assert_bpm(&beat, 128.0);
        assert!(beat.live());
        beat.process(&vec![[0.0; 2]; 48_000 * 14]);
        assert_bpm(&beat, 128.0);
        assert!(!beat.live());
    }

    #[test]
    fn follows_the_tempo_knob_within_seconds() {
        for (from, to) in [(100.0, 112.0), (124.0, 119.0), (120.0, 140.0)] {
            let mut beat = heard(48_000.0, &notes(48_000.0, from, 4.0, 14.0, |i| [55.0, 110.0, 82.4, 65.4][i % 4]));
            beat.process(&notes(48_000.0, to, 4.0, 5.0, |i| [55.0, 110.0, 82.4, 65.4][i % 4]));
            let found = beat.bpm().unwrap();
            assert!((found - to).abs() < 1.0, "{found} instead of {to}");
        }
    }

    #[test]
    fn no_tempo_without_a_beat() {
        let mut seed = 1_u32;
        let noise: Vec<_> = (0..48_000 * 20)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                [seed as f32 / u32::MAX as f32 - 0.5; 2]
            })
            .collect();
        assert_eq!(heard(48_000.0, &noise).bpm(), None);
        let tone: Vec<_> = (0..48_000 * 20).map(|i| [(i as f32 * 0.0072).sin() * 0.5; 2]).collect();
        assert_eq!(heard(48_000.0, &tone).bpm(), None);
        assert_eq!(heard(48_000.0, &vec![[0.0; 2]; 48_000 * 20]).bpm(), None);
    }

    #[test]
    fn hits_light_up_their_own_band() {
        let burst = |hz: f32| {
            let mut sound = vec![[0.0; 2]; 24_000];
            sound.extend((0..3000).map(|i| {
                let t = i as f32 / 48_000.0;
                [(std::f32::consts::TAU * hz * t).sin() * 0.5 * (t * 100.0).min(1.0); 2]
            }));
            heard(48_000.0, &sound).glow()
        };
        let low = burst(60.0);
        assert!(low[0] > 0.3 && low[2] < 0.1, "{low:?}");
        let mut seed = 1_u32;
        let mut hat = vec![[0.0; 2]; 24_000];
        let mut last = 0.0;
        hat.extend((0..3000).map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let v = seed as f32 / u32::MAX as f32 - 0.5;
            let high = (v - last) * 0.1;
            last = v;
            [high; 2]
        }));
        let hat = heard(48_000.0, &hat).glow();
        assert!(hat[2] > 0.3, "{hat:?}");
    }
}
