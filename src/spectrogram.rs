//! Scrolling spectrogram: time to the right, frequency upwards, level as heat.
//!
//! Columns are spaced by a fixed number of samples, not by screen frames, so the
//! time axis is exact and short attacks do not depend on the frame rate.

use crate::audio::{RING_LEN, SharedRing};
use crate::dsp::{Spectrum, band_level};
use eframe::egui::{self, Color32, ColorImage, Pos2, Rect, TextureHandle, TextureOptions};

/// Columns of history and rows (frequency bands) of the picture.
pub const COLS: usize = 1024;
pub const ROWS: usize = 512;
pub const F_MIN: f32 = 20.0;
pub const F_MAX: f32 = 20_000.0;
/// Lowest level the history can hold.
const DB_MIN: f32 = -120.0;

pub struct Spectrogram {
    spectrum: Spectrum,
    span: f32,
    sample_rate: u32,
    /// Per row, from low to high: lower and upper edge in FFT bins.
    bands: Vec<(f32, f32)>,
    /// Levels as 0..=255 for -120..=0 dBFS, `ROWS` per column, columns in a circle.
    levels: Vec<u8>,
    /// Column written next, which is also the oldest one.
    head: usize,
    /// Columns not yet in the texture.
    dirty: usize,
    /// Position in the stream (samples) at which the next column ends.
    next_end: f64,
    samples: Vec<f32>,
    texture: Option<TextureHandle>,
    /// Floor and ceiling the texture was coloured with.
    coloured: (f32, f32),
}

impl Spectrogram {
    pub fn new(fft_size: usize, span: f32) -> Self {
        Self {
            spectrum: Spectrum::new(fft_size),
            span,
            sample_rate: 0,
            bands: Vec::new(),
            levels: vec![0; COLS * ROWS],
            head: 0,
            dirty: COLS,
            next_end: 0.0,
            samples: Vec::new(),
            texture: None,
            coloured: (0.0, 0.0),
        }
    }

    /// Forgets the history, for example after switching the source.
    pub fn reset(&mut self) {
        self.levels.fill(0);
        self.head = 0;
        self.dirty = COLS;
        self.next_end = 0.0;
    }

    /// Highest frequency shown at this sample rate.
    pub fn f_max(sample_rate: f32) -> f32 {
        F_MAX.min(sample_rate / 2.0)
    }

    /// Analyses everything that arrived in the ring since the last call.
    pub fn update(&mut self, ring: &SharedRing, fft_size: usize, span: f32) {
        let first_end;
        let total;
        let hop;
        {
            let ring = ring.lock().unwrap();
            if fft_size != self.spectrum.size() || span != self.span || ring.sample_rate != self.sample_rate {
                if fft_size != self.spectrum.size() {
                    self.spectrum = Spectrum::new(fft_size);
                }
                self.span = span;
                self.sample_rate = ring.sample_rate;
                let sr = self.sample_rate as f32;
                let (df, ratio) = (sr / fft_size as f32, Self::f_max(sr) / F_MIN);
                let edge = |row: usize| F_MIN * ratio.powf(row as f32 / ROWS as f32) / df;
                self.bands = (0..ROWS).map(|r| (edge(r), edge(r + 1))).collect();
                self.reset();
            }
            total = ring.total();
            hop = (self.span as f64 * self.sample_rate as f64 / COLS as f64).max(1.0);
            // The first column after a start or a long pause: continue with what the ring still holds.
            let oldest = total.saturating_sub((RING_LEN - fft_size) as u64) as f64;
            if self.next_end > total as f64 + hop {
                self.next_end = 0.0; // the ring was cleared
            }
            first_end = self.next_end.max(oldest).max(1.0);
            self.next_end = first_end;
            if first_end > total as f64 {
                return;
            }
            let need = (total - first_end as u64) as usize + fft_size;
            ring.latest(need, &mut self.samples);
        }
        while self.next_end <= total as f64 {
            let end = self.samples.len() - (total - self.next_end as u64) as usize;
            // No smoothing: the history itself shows how a sound decays.
            self.spectrum.process(&self.samples[end - fft_size..end], f32::INFINITY);
            let column = &mut self.levels[self.head * ROWS..(self.head + 1) * ROWS];
            for (level, (b0, b1)) in column.iter_mut().zip(&self.bands) {
                *level = quantise(band_level(&self.spectrum.db, *b0, *b1));
            }
            self.head = (self.head + 1) % COLS;
            self.dirty = (self.dirty + 1).min(COLS);
            self.next_end += hop;
        }
    }

    /// Level in dBFS; `x` 0 (oldest) to 1 (now), `y` 0 (lowest frequency) to 1.
    pub fn level_at(&self, x: f32, y: f32) -> f32 {
        let col = ((x * COLS as f32) as usize).min(COLS - 1);
        let row = ((y * ROWS as f32) as usize).min(ROWS - 1);
        let level = self.levels[(self.head + col) % COLS * ROWS + row];
        DB_MIN + level as f32 / 255.0 * -DB_MIN
    }

    /// Paints the history into `rect`; `floor` dB is dark, `ceiling` dB the hottest colour.
    pub fn paint(&mut self, painter: &egui::Painter, rect: Rect, floor: f32, ceiling: f32) {
        if self.coloured != (floor, ceiling) {
            self.coloured = (floor, ceiling);
            self.dirty = COLS;
        }
        let palette: Vec<Color32> = (0..=255u8)
            .map(|l| heat((DB_MIN + l as f32 / 255.0 * -DB_MIN - floor) / (ceiling - floor)))
            .collect();
        let options = TextureOptions::LINEAR;
        if self.texture.is_none() {
            let empty = ColorImage::filled([COLS, ROWS], Color32::TRANSPARENT);
            self.texture = Some(painter.ctx().load_texture("spectrogram", empty, options));
            self.dirty = COLS;
        }
        // Upload only the new columns: up to two pieces, because the history is a circle.
        let mut col = (self.head + COLS - self.dirty) % COLS;
        while self.dirty > 0 {
            let width = self.dirty.min(COLS - col);
            let image = self.image(col, width, &palette);
            if let Some(texture) = &mut self.texture {
                texture.set_partial([col, 0], image, options);
            }
            col = (col + width) % COLS;
            self.dirty -= width;
        }

        let Some(texture) = &self.texture else { return };
        // The oldest columns (from `head`) go left, the newest right. Half a texel of
        // inset keeps the filter from mixing the newest with the oldest column.
        let split = rect.left() + rect.width() * (COLS - self.head) as f32 / COLS as f32;
        let part = |x0: f32, x1: f32, c0: usize, c1: usize| {
            if c1 > c0 {
                let u = |c: f32| c / COLS as f32;
                painter.image(
                    texture.id(),
                    Rect::from_min_max(Pos2::new(x0, rect.top()), Pos2::new(x1, rect.bottom())),
                    Rect::from_min_max(Pos2::new(u(c0 as f32 + 0.5), 0.0), Pos2::new(u(c1 as f32 - 0.5), 1.0)),
                    Color32::WHITE,
                );
            }
        };
        part(rect.left(), split, self.head, COLS);
        part(split, rect.right(), 0, self.head);
    }

    /// Picture of `width` columns from `col` on, the highest frequency on top.
    fn image(&self, col: usize, width: usize, palette: &[Color32]) -> ColorImage {
        let mut pixels = Vec::with_capacity(width * ROWS);
        for row in (0..ROWS).rev() {
            for c in col..col + width {
                pixels.push(palette[self.levels[c * ROWS + row] as usize]);
            }
        }
        ColorImage::new([width, ROWS], pixels)
    }
}

fn quantise(db: f32) -> u8 {
    ((db - DB_MIN) / -DB_MIN * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Heat colour (the "inferno" scale) for 0..=1: violet, red, orange, pale yellow.
/// The quietest part fades out, so the window background shows through.
pub fn heat(t: f32) -> Color32 {
    const STOPS: [[f32; 3]; 9] = [
        [0.0, 0.0, 4.0],
        [33.0, 12.0, 74.0],
        [87.0, 16.0, 110.0],
        [138.0, 34.0, 106.0],
        [188.0, 55.0, 84.0],
        [228.0, 90.0, 49.0],
        [249.0, 142.0, 9.0],
        [249.0, 203.0, 53.0],
        [252.0, 255.0, 164.0],
    ];
    let t = t.clamp(0.0, 1.0);
    let pos = t * (STOPS.len() - 1) as f32;
    let i = (pos as usize).min(STOPS.len() - 2);
    let mix = |c: usize| (STOPS[i][c] + (STOPS[i + 1][c] - STOPS[i][c]) * (pos - i as f32)).round() as u8;
    let alpha = ((t * 8.0).min(1.0) * 255.0) as u8;
    Color32::from_rgba_unmultiplied(mix(0), mix(1), mix(2), alpha)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::Ring;
    use std::sync::{Arc, Mutex};

    const SR: u32 = 48_000;

    fn push_sine(ring: &SharedRing, freq: f32, n: usize) {
        let mut ring = ring.lock().unwrap();
        for i in 0..n {
            ring.push((std::f32::consts::TAU * freq * i as f32 / SR as f32).sin());
        }
    }

    fn loudest_freq(sg: &Spectrogram, x: f32) -> f32 {
        let y = |r: usize| (r as f32 + 0.5) / ROWS as f32;
        let best = (0..ROWS).max_by(|a, b| sg.level_at(x, y(*a)).total_cmp(&sg.level_at(x, y(*b)))).unwrap();
        F_MIN * (F_MAX / F_MIN).powf(y(best))
    }

    #[test]
    fn tone_lands_on_its_frequency() {
        let ring = Arc::new(Mutex::new(Ring::new(SR)));
        let mut sg = Spectrogram::new(4096, 4.0);
        push_sine(&ring, 1000.0, 24_000);
        sg.update(&ring, 4096, 4.0);
        let f = loudest_freq(&sg, 0.999);
        assert!((f - 1000.0).abs() < 25.0, "{f} Hz");
        assert!(sg.level_at(0.999, 0.566) > -3.0);
    }

    #[test]
    fn time_axis_does_not_depend_on_the_frame_rate() {
        // 1 s of audio in a 4 s window fills a quarter, in many or in few calls.
        for chunk in [100, 800, 12_000] {
            let ring = Arc::new(Mutex::new(Ring::new(SR)));
            let mut sg = Spectrogram::new(1024, 4.0);
            sg.update(&ring, 1024, 4.0);
            for _ in 0..SR as usize / chunk {
                push_sine(&ring, 1000.0, chunk);
                sg.update(&ring, 1024, 4.0);
            }
            assert!((sg.head as i32 - COLS as i32 / 4).abs() <= 1, "chunk {chunk}: {} columns", sg.head);
        }
    }

    #[test]
    fn survives_long_pauses_and_a_cleared_ring() {
        let ring = Arc::new(Mutex::new(Ring::new(SR)));
        let mut sg = Spectrogram::new(16_384, 2.0);
        push_sine(&ring, 440.0, RING_LEN * 3);
        sg.update(&ring, 16_384, 2.0);
        ring.lock().unwrap().clear(SR);
        push_sine(&ring, 440.0, 5000);
        let before = sg.head;
        sg.update(&ring, 16_384, 2.0);
        assert_ne!(sg.head, before);
    }

    #[test]
    fn heat_gets_brighter_with_level() {
        let sum = |c: Color32| c.r() as u32 + c.g() as u32 + c.b() as u32;
        assert_eq!(heat(-1.0).a(), 0);
        let steps: Vec<u32> = (0..=8).map(|i| sum(heat(i as f32 / 8.0))).collect();
        assert!(steps.windows(2).all(|w| w[0] < w[1]), "{steps:?}");
    }
}
