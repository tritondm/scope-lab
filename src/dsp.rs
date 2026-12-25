//! Signal processing: FFT spectrum and scope trigger.

use rustfft::{num_complex::Complex, Fft, FftPlanner};
use std::sync::Arc;

/// Spectrum analyser: Hann window, FFT, magnitude in dBFS, smoothing (fast
/// Anstieg, langsames Abfallen).
pub struct Spectrum {
    n: usize,
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    win_sum: f32,
    scratch: Vec<Complex<f32>>,
    /// Smoothed levels in dBFS, `n / 2` bins (0 Hz up to Nyquist).
    pub db: Vec<f32>,
}

impl Spectrum {
    pub fn new(n: usize) -> Self {
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(n);
        let window: Vec<f32> = (0..n)
            .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / n as f32).cos())
            .collect();
        let win_sum = window.iter().sum();
        Self {
            n,
            fft,
            window,
            win_sum,
            scratch: vec![Complex::new(0.0, 0.0); n],
            db: vec![-120.0; n / 2],
        }
    }

    pub fn size(&self) -> usize {
        self.n
    }

    /// Processes the last `n` samples. `fall_db` is how many dB per call
    /// a bar may fall at most (0 = no smoothing).
    pub fn process(&mut self, samples: &[f32], fall_db: f32) {
        if samples.len() < self.n {
            return;
        }
        let tail = &samples[samples.len() - self.n..];
        for (i, s) in tail.iter().enumerate() {
            self.scratch[i] = Complex::new(s * self.window[i], 0.0);
        }
        self.fft.process(&mut self.scratch);
        for k in 0..self.n / 2 {
            // Ein Vollaussteuerungs-Sinus ergibt 0 dBFS.
            let amp = self.scratch[k].norm() * 2.0 / self.win_sum;
            let new_db = 20.0 * amp.max(1e-9).log10();
            let old = self.db[k];
            self.db[k] = if new_db > old { new_db } else { new_db.max(old - fall_db) };
        }
    }

    /// Loudest point (excluding DC) as (frequency in Hz, dB). The frequency
    /// is refined with a parabola through the peak and its neighbours, so
    /// it is more precise than the bin width.
    pub fn peak(&self, sample_rate: f32) -> (f32, f32) {
        let mut best = 1;
        for k in 1..self.db.len() {
            if self.db[k] > self.db[best] {
                best = k;
            }
        }
        let (mut offset, mut level) = (0.0, self.db[best]);
        if best > 1 && best + 1 < self.db.len() {
            let (a, b, c) = (self.db[best - 1], self.db[best], self.db[best + 1]);
            let denom = a - 2.0 * b + c;
            if denom.abs() > 1e-6 {
                offset = (0.5 * (a - c) / denom).clamp(-0.5, 0.5);
                level = b - 0.25 * (a - c) * offset;
            }
        }
        ((best as f32 + offset) * sample_rate / self.n as f32, level)
    }
}

/// Level of a frequency band given by its edges in (fractional) bins: the loudest
/// bin in it, or interpolated if the band is narrower than one bin.
pub fn band_level(bins: &[f32], b0: f32, b1: f32) -> f32 {
    if b1 - b0 < 1.0 {
        let c = (b0 + b1) / 2.0;
        let i = (c.floor() as usize).min(bins.len() - 2);
        let t = (c - i as f32).min(1.0);
        bins[i] * (1.0 - t) + bins[i + 1] * t
    } else {
        let lo = (b0.floor() as usize).min(bins.len() - 1);
        let hi = (b1.ceil() as usize).min(bins.len() - 1);
        bins[lo..=hi].iter().cloned().fold(f32::MIN, f32::max)
    }
}

/// Finds the scope's start point: a rising edge through `level`;
/// before it the signal must have dropped below `level - hysteresis`
/// (against noise). Returns 0 if there is no edge.
pub fn trigger_start(samples: &[f32], len: usize, level: f32, hysteresis: f32) -> usize {
    if samples.len() < len + 2 {
        return 0;
    }
    let last_start = samples.len() - len;
    let mut armed = false;
    for i in 0..last_start {
        if samples[i] < level - hysteresis {
            armed = true;
        }
        if armed && samples[i] < level && samples[i + 1] >= level {
            return i + 1;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, sr: f32, n: usize, amp: f32) -> Vec<f32> {
        (0..n)
            .map(|i| amp * (2.0 * std::f32::consts::PI * freq * i as f32 / sr).sin())
            .collect()
    }

    #[test]
    fn sine_1khz_peaks_at_1khz() {
        let sr = 48000.0;
        let mut sp = Spectrum::new(4096);
        sp.process(&sine(1000.0, sr, 4096, 0.5), 0.0);
        let (f, db) = sp.peak(sr);
        assert!((f - 1000.0).abs() < 2.0 * sr / 4096.0, "peak at {f} Hz");
        // Amplitude 0,5 entspricht etwa -6 dBFS
        assert!((db + 6.0).abs() < 1.5, "Pegel {db} dB");
    }

    #[test]
    fn peak_is_finer_than_one_bin() {
        let sr = 48000.0;
        let mut sp = Spectrum::new(4096);
        // 110 Hz liegt zwischen zwei Bins (Bin-Breite 11,7 Hz)
        sp.process(&sine(110.0, sr, 4096, 0.5), 0.0);
        let (f, _) = sp.peak(sr);
        assert!((f - 110.0).abs() < 1.5, "peak at {f} Hz");
    }

    #[test]
    fn full_scale_is_zero_dbfs() {
        let sr = 48000.0;
        let mut sp = Spectrum::new(4096);
        // frequency exactly on a bin so nothing smears
        let f = 100.0 * sr / 4096.0;
        sp.process(&sine(f, sr, 4096, 1.0), 0.0);
        let (_, db) = sp.peak(sr);
        assert!(db.abs() < 0.5, "Pegel {db} dB");
    }

    #[test]
    fn smoothing_lets_levels_fall_slowly() {
        let sr = 48000.0;
        let mut sp = Spectrum::new(2048);
        sp.process(&sine(1000.0, sr, 2048, 0.5), 3.0);
        let (_, vorher) = sp.peak(sr);
        sp.process(&vec![0.0; 2048], 3.0);
        let (_, nachher) = sp.peak(sr);
        assert!((vorher - nachher - 3.0).abs() < 0.01, "{vorher} -> {nachher}");
    }

    #[test]
    fn trigger_finds_rising_edge() {
        let sr = 48000.0;
        let s = sine(200.0, sr, 4000, 0.8);
        let start = trigger_start(&s, 1000, 0.0, 0.05);
        assert!(start > 0);
        assert!(s[start - 1] < 0.0 && s[start] >= 0.0);
        // after the trigger the curve must rise
        assert!(s[start + 5] > s[start]);
    }

    #[test]
    fn trigger_without_edge_returns_zero() {
        assert_eq!(trigger_start(&vec![0.5; 3000], 1000, 0.0, 0.05), 0);
        assert_eq!(trigger_start(&[0.0; 10], 1000, 0.0, 0.05), 0);
    }
}
