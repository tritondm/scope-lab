//! The visualizer picture: a disc of lines that ripples with the bass, a ring of spectrum
//! bars around it, the waveform, and an optional logo and title.
//!
//! It is drawn on the CPU into plain RGB pixels, so the window and the video show the same
//! picture, and a video can be computed without a window. `Analysis` counts time in samples.

use crate::dsp::{Spectrum, band_level, trigger_start};
use crate::style::Style;
use ab_glyph::{Font, FontArc, PxScale, ScaleFont, point};
use std::collections::VecDeque;

const FFT: usize = 4096;
const WAVE_LEN: usize = 1600;
/// Spectrum bars from the bottom of the ring to its top, mirrored on the other side.
const BARS: usize = 48;
/// Envelope values per second.
const ENV_RATE: f32 = 240.0;
/// Seconds a kick takes from the centre of the disc to its edge, and a sound in the middle
/// range from the centre to the sides.
const LOW_TRAVEL: f32 = 0.48;
const MID_TRAVEL: f32 = 0.96;
const HISTORY: usize = 256;
/// Lines in the disc.
const LINES: f32 = 62.0;

type Rgb = [f32; 3];

/// Loudness of one frequency range over the last second, scaled to 0..=1 by its own
/// recent minimum and maximum, so quiet and loud music move the picture alike.
struct Band {
    square: f32,
    level: f32,
    floor: f32,
    peak: f32,
    /// Newest first.
    history: VecDeque<f32>,
}

impl Band {
    fn new() -> Self {
        Self { square: 0.0, level: 0.0, floor: 0.0, peak: 0.0, history: VecDeque::from(vec![0.0; HISTORY]) }
    }

    fn step(&mut self, count: f32) {
        let now = (self.square / count).sqrt();
        self.square = 0.0;
        self.level += (now - self.level) * if now > self.level { 0.6 } else { 0.08 };
        let slow = 1.0 / (10.0 * ENV_RATE);
        self.peak = self.level.max(self.peak - self.peak * slow);
        self.floor = self.level.min(self.floor + (self.level - self.floor) * slow);
        let value = (self.level - self.floor) / (self.peak - self.floor).max(0.01);
        self.history.pop_back();
        self.history.push_front(value.clamp(0.0, 1.0));
    }

    /// Value `ago` seconds back.
    fn at(&self, ago: f32) -> f32 {
        let pos = (ago * ENV_RATE).clamp(0.0, (HISTORY - 2) as f32);
        let i = pos as usize;
        let t = pos - i as f32;
        self.history[i] * (1.0 - t) + self.history[i + 1] * t
    }
}

/// What the picture needs to know about the sound up to now.
pub struct Analysis {
    rate: f32,
    recent: Vec<f32>,
    spectrum: Spectrum,
    bars: [f32; BARS],
    low: Band,
    mid: Band,
    /// One-pole filters: two for the bass, then the lower and the upper limit of the middle.
    poles: [f32; 4],
    /// Samples since the last envelope value.
    count: f32,
    wave_peak: f32,
}

impl Analysis {
    pub fn new(rate: f32) -> Self {
        Self {
            rate,
            recent: vec![0.0; FFT],
            spectrum: Spectrum::new(FFT),
            bars: [0.0; BARS],
            low: Band::new(),
            mid: Band::new(),
            poles: [0.0; 4],
            count: 0.0,
            wave_peak: 0.0,
        }
    }

    pub fn rate(&self) -> f32 {
        self.rate
    }

    /// Takes in the sound since the last picture.
    pub fn advance(&mut self, frames: &[[f32; 2]]) {
        if frames.is_empty() {
            return;
        }
        let pole = |hz: f32| 1.0 - (-std::f32::consts::TAU * hz / self.rate).exp();
        let k = [pole(120.0), pole(120.0), pole(250.0), pole(5000.0)];
        let step = self.rate / ENV_RATE;
        let wave_fall = (-1.0 / (4.0 * self.rate)).exp();
        for [l, r] in frames {
            let x = (l + r) / 2.0;
            self.recent.push(x);
            self.wave_peak = x.abs().max(self.wave_peak * wave_fall);
            let p = &mut self.poles;
            p[0] += (x - p[0]) * k[0];
            p[1] += (p[0] - p[1]) * k[1];
            p[2] += (x - p[2]) * k[2];
            p[3] += (x - p[2] - p[3]) * k[3];
            self.low.square += p[1] * p[1];
            self.mid.square += p[3] * p[3];
            self.count += 1.0;
            if self.count >= step {
                self.low.step(step);
                self.mid.step(step);
                self.count -= step;
            }
        }
        self.recent.drain(..self.recent.len() - FFT);

        self.spectrum.process(&self.recent, f32::INFINITY);
        let df = self.rate / FFT as f32;
        let edge = |i: usize| 40.0 * 350.0_f32.powf(i as f32 / BARS as f32);
        let fall = 1.8 * frames.len() as f32 / self.rate;
        for (i, bar) in self.bars.iter_mut().enumerate() {
            let (f0, f1) = (edge(i), edge(i + 1));
            // Music gets quieter towards the treble; 3 dB per octave evens that out.
            let db = band_level(&self.spectrum.db, f0 / df, f1 / df) + 3.0 * (f0 / 1000.0).log2();
            let level = ((db + 65.0) / 50.0).clamp(0.0, 1.0);
            *bar = level.max(*bar - fall);
        }
    }

    /// The waveform, held still by the trigger and scaled up when it is quiet.
    fn wave(&self) -> (&[f32], f32) {
        let start = trigger_start(&self.recent, WAVE_LEN, 0.0, 0.1 * self.wave_peak);
        (&self.recent[start..start + WAVE_LEN], 0.95 / self.wave_peak.max(0.05))
    }
}

/// A pixel of the ring of bars.
struct RingPixel {
    at: u32,
    bar: u8,
    /// 0 at the inner end of a bar, 1 at the outer.
    along: f32,
    cover: f32,
}

/// Draws pictures of one size and style.
pub struct Picture {
    pub width: usize,
    pub height: usize,
    /// Everything that does not move.
    base: Vec<u8>,
    pub rgb: Vec<u8>,
    ring: Vec<RingPixel>,
    ring_len: f32,
    /// Centre and radius of the disc.
    disc: (f32, f32, f32),
    /// Left, right, middle and height of the waveform.
    wave: (f32, f32, f32, f32),
    scale: f32,
    line: Rgb,
    accent: Rgb,
}

impl Picture {
    pub fn new(width: usize, height: usize, style: &Style) -> Self {
        let rgb = |c: eframe::egui::Color32| [c.r() as f32, c.g() as f32, c.b() as f32];
        let wide = width > height;
        let s = width.min(height) as f32 / 1080.0;
        let (w, h) = (width as f32, height as f32);
        // Upright, the lower fifth stays free: apps cover it with their buttons.
        let disc = if wide { (w - 640.0 * s, h / 2.0, 370.0 * s) } else { (w / 2.0, h * 0.34, 370.0 * s) };
        let wave = if wide { (130.0 * s, w - 1260.0 * s, h / 2.0, 130.0 * s) } else { (110.0 * s, w - 110.0 * s, h * 0.665, 75.0 * s) };
        let background = rgb(style.background);
        let mut picture = Self {
            width,
            height,
            base: background.map(|c| c as u8).repeat(width * height),
            rgb: Vec::new(),
            ring: Vec::new(),
            ring_len: 118.0 * s,
            disc,
            wave,
            scale: s,
            line: rgb(style.line),
            accent: rgb(style.accent),
        };
        picture.plan_ring();
        picture.draw_name(style, wide);
        picture.rgb = picture.base.clone();
        picture
    }

    fn plan_ring(&mut self) {
        let (cx, cy, radius) = self.disc;
        let (inner, outer) = (radius + 18.0 * self.scale, radius + 18.0 * self.scale + self.ring_len);
        for y in (cy - outer).max(0.0) as usize..((cy + outer) as usize + 1).min(self.height) {
            for x in (cx - outer).max(0.0) as usize..((cx + outer) as usize + 1).min(self.width) {
                let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
                let r = dx.hypot(dy);
                if r < inner - 1.0 || r > outer {
                    continue;
                }
                // 0 at the bottom, 1 at the top.
                let pos = dx.abs().atan2(dy) / std::f32::consts::PI * BARS as f32;
                let bar = (pos as usize).min(BARS - 1);
                let off = (pos - bar as f32 - 0.5).abs() * std::f32::consts::PI * r / BARS as f32;
                let half = 0.32 * std::f32::consts::PI * inner / BARS as f32;
                let cover = (half - off + 0.5).clamp(0.0, 1.0) * (r - inner + 0.5).clamp(0.0, 1.0);
                if cover > 0.0 {
                    let along = (r - inner) / self.ring_len;
                    self.ring.push(RingPixel { at: (y * self.width + x) as u32, bar: bar as u8, along, cover });
                }
            }
        }
    }

    /// Logo and title: one above the other in wide pictures, side by side in upright ones.
    fn draw_name(&mut self, style: &Style, wide: bool) {
        let s = self.scale;
        let (left, right) = (self.wave.0, self.wave.1);
        let baseline = if wide { self.height as f32 - 90.0 * s } else { self.height as f32 * 0.785 };
        let mut title_left = left;
        let mut has_logo = false;
        if let Some(logo) = style.logo_image() {
            let (room_w, room_h) = (430.0 * s, 170.0 * s);
            let zoom = (room_w / logo.width() as f32).min(room_h / logo.height() as f32);
            let (w, h) = ((logo.width() as f32 * zoom) as u32, (logo.height() as f32 * zoom) as u32);
            let logo = image::imageops::resize(&logo, w.max(1), h.max(1), image::imageops::FilterType::Lanczos3);
            let bottom = if wide { baseline - 85.0 * s } else { baseline };
            let top = bottom - logo.height() as f32;
            for (x, y, p) in logo.enumerate_pixels() {
                let [r, g, b, a] = p.0;
                let at = (left as usize + x as usize, top.max(0.0) as usize + y as usize);
                blend(&mut self.base, self.width, at, [r as f32, g as f32, b as f32], a as f32 / 255.0);
            }
            has_logo = true;
            if !wide {
                title_left = left + w as f32 + 40.0 * s;
            }
        }
        let title = style.title.trim();
        if title.is_empty() {
            return;
        }
        let font = style.font();
        let size = |px: f32| PxScale::from(px);
        let width_of = |px: f32| text_width(&font, size(px), title);
        let mut px = if has_logo { 74.0 } else { 100.0 } * s;
        px *= ((right - title_left) / width_of(px)).min(1.0);
        let x = match (wide, has_logo) {
            (true, _) => left,
            (false, true) => right - width_of(px),
            (false, false) => (left + right - width_of(px)) / 2.0,
        };
        self.draw_text(&font, size(px), title, x, baseline);
    }

    fn draw_text(&mut self, font: &FontArc, size: PxScale, text: &str, mut x: f32, baseline: f32) {
        let scaled = font.as_scaled(size);
        let mut last = None;
        for c in text.chars() {
            let id = scaled.glyph_id(c);
            x += last.map_or(0.0, |l| scaled.kern(l, id));
            if let Some(shape) = font.outline_glyph(id.with_scale_and_position(size, point(x, baseline))) {
                let at = shape.px_bounds().min;
                shape.draw(|px, py, cover| {
                    let (px, py) = (at.x + px as f32, at.y + py as f32);
                    if px >= 0.0 && py >= 0.0 {
                        blend(&mut self.base, self.width, (px as usize, py as usize), self.accent, cover.min(1.0));
                    }
                });
            }
            x += scaled.h_advance(id);
            last = Some(id);
        }
    }

    /// Draws the picture for the current state of the sound into `rgb`.
    pub fn draw(&mut self, sound: &Analysis) {
        self.rgb.copy_from_slice(&self.base);
        self.draw_disc(sound);
        for p in &self.ring {
            // A short stub always stays, so the ring is complete in silence too.
            let length = 0.03 + 0.97 * sound.bars[p.bar as usize];
            let cover = p.cover * ((length - p.along) * self.ring_len + 0.5).clamp(0.0, 1.0);
            if cover > 0.0 {
                let color = mix(self.line, self.accent, p.along);
                blend_at(&mut self.rgb, p.at as usize * 3, color, cover);
            }
        }
        self.draw_wave(sound);
    }

    fn draw_disc(&mut self, sound: &Analysis) {
        let (cx, cy, radius) = self.disc;
        let pitch = 2.0 * radius / LINES;
        // Values by distance from the centre, 256 steps to the edge.
        let table = |f: &dyn Fn(f32) -> f32| -> Vec<f32> { (0..=257).map(|i| f(i as f32 / 256.0)).collect() };
        let low = table(&|d| sound.low.at(d * LOW_TRAVEL));
        let swell = table(&|d| 0.33 * sound.low.at(d * LOW_TRAVEL).powf(1.3));
        let mid = table(&|d| 0.10 * sound.mid.at(d * MID_TRAVEL));
        let first = (cy - radius).max(0.0) as usize;
        let last = ((cy + radius) as usize + 1).min(self.height);
        for y in first..last {
            let dy = y as f32 + 0.5 - cy;
            let line = -radius + (((dy + radius) / pitch).floor() + 0.5) * pitch;
            let off = (dy - line).abs();
            let half = (radius * radius - dy * dy).max(0.0).sqrt() + 1.0;
            for x in (cx - half).max(0.0) as usize..((cx + half) as usize + 1).min(self.width) {
                let dx = x as f32 + 0.5 - cx;
                let edge = (radius - dx.hypot(dy) + 0.5).clamp(0.0, 1.0);
                let d = (dx.hypot(line) / radius).min(1.0);
                let i = (d * 256.0) as usize;
                let thick = pitch * (0.07 + swell[i] + mid[(dx.abs() / radius * 256.0).min(256.0) as usize]);
                let cover = (thick - off + 0.5).clamp(0.0, 1.0) * edge;
                if cover > 0.0 {
                    // A fresh kick lights up the middle.
                    let glow = ((low[i] - 0.35).max(0.0) * (1.0 - d / 0.75).max(0.0) * 1.5).min(1.0);
                    blend_at(&mut self.rgb, (y * self.width + x) * 3, mix(self.line, self.accent, glow), cover);
                }
            }
        }
    }

    fn draw_wave(&mut self, sound: &Analysis) {
        let (left, right, middle, height) = self.wave;
        let (samples, gain) = sound.wave();
        let width = right - left;
        let y_at = |x: f32| {
            let t = ((x - left) / width).clamp(0.0, 1.0);
            let pos = t * (WAVE_LEN - 2) as f32;
            let i = pos as usize;
            let v = samples[i] + (samples[i + 1] - samples[i]) * (pos - i as f32);
            // Runs out to a flat line at both ends.
            let fade = (t.min(1.0 - t) * 6.0).min(1.0);
            middle - (v * gain).clamp(-1.0, 1.0) * fade * fade * (3.0 - 2.0 * fade) * height
        };
        let half = 2.0 * self.scale.max(0.4);
        for x in left as usize..(right as usize).min(self.width) {
            let ys = [0.0, 0.25, 0.5, 0.75, 1.0].map(|d| y_at(x as f32 + d));
            let (top, bottom) = (ys.iter().fold(f32::MAX, |a, b| a.min(*b)), ys.iter().fold(f32::MIN, |a, b| a.max(*b)));
            // A steep line needs more height to look equally thick; the span already holds part of it.
            let slope = bottom - top;
            let reach = (half * slope.hypot(1.0) - slope / 2.0).clamp(half, 4.0 * half);
            let (top, bottom) = (top - reach, bottom + reach);
            for y in top.max(0.0) as usize..(bottom as usize + 1).min(self.height) {
                let cover = (bottom.min(y as f32 + 1.0) - top.max(y as f32)).clamp(0.0, 1.0);
                blend_at(&mut self.rgb, (y * self.width + x) * 3, self.accent, cover);
            }
        }
    }

    #[cfg(test)]
    fn pixel(&self, x: usize, y: usize) -> [u8; 3] {
        let i = (y * self.width + x) * 3;
        [self.rgb[i], self.rgb[i + 1], self.rgb[i + 2]]
    }

    #[cfg(test)]
    fn background(&self) -> [u8; 3] {
        [self.base[0], self.base[1], self.base[2]]
    }
}

fn text_width(font: &FontArc, size: PxScale, text: &str) -> f32 {
    let scaled = font.as_scaled(size);
    text.chars().map(|c| scaled.h_advance(scaled.glyph_id(c))).sum::<f32>().max(1.0)
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn blend(pixels: &mut [u8], width: usize, (x, y): (usize, usize), color: Rgb, cover: f32) {
    if x < width && (y * width + x) * 3 < pixels.len() {
        blend_at(pixels, (y * width + x) * 3, color, cover);
    }
}

fn blend_at(pixels: &mut [u8], at: usize, color: Rgb, cover: f32) {
    for (p, c) in pixels[at..at + 3].iter_mut().zip(color) {
        *p = (*p as f32 + (c - *p as f32) * cover + 0.5) as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Palette;

    fn tone(hz: f32, seconds: f32, amp: f32) -> Vec<[f32; 2]> {
        (0..(seconds * 48_000.0) as usize)
            .map(|i| [amp * (std::f32::consts::TAU * hz * i as f32 / 48_000.0).sin(); 2])
            .collect()
    }

    fn lit(p: &Picture) -> usize {
        p.rgb.chunks(3).filter(|c| **c != p.background()).count()
    }

    #[test]
    fn bass_moves_the_disc_and_treble_does_not() {
        let mut sound = Analysis::new(48_000.0);
        sound.advance(&tone(8000.0, 0.5, 0.5));
        assert!(sound.low.at(0.0) < 0.1, "{}", sound.low.at(0.0));
        sound.advance(&tone(50.0, 0.1, 0.5));
        assert!(sound.low.at(0.0) > 0.8, "{}", sound.low.at(0.0));
        // The kick has not reached the edge of the disc yet.
        assert!(sound.low.at(LOW_TRAVEL) < 0.1);
    }

    #[test]
    fn the_chunk_size_does_not_change_the_envelope() {
        let sound = tone(60.0, 0.5, 0.4);
        let (mut a, mut b) = (Analysis::new(48_000.0), Analysis::new(48_000.0));
        a.advance(&sound);
        sound.chunks(777).for_each(|c| b.advance(c));
        assert_eq!(a.low.history, b.low.history);
    }

    #[test]
    fn draws_every_size_and_reacts_to_sound() {
        let mut style = Style::from_palette(&Palette::fallback());
        style.title = "Tr\u{e4}ck 1".into();
        for (w, h) in [(1920, 1080), (1080, 1920), (320, 180), (90, 160), (17, 9)] {
            let mut picture = Picture::new(w, h, &style);
            let mut sound = Analysis::new(48_000.0);
            picture.draw(&sound);
            let quiet = lit(&picture);
            sound.advance(&tone(55.0, 0.4, 0.5));
            picture.draw(&sound);
            assert_eq!(picture.rgb.len(), w * h * 3);
            if w > 100 {
                assert!(lit(&picture) > quiet, "{w}x{h}");
                assert_eq!(picture.pixel(0, 0), picture.background());
            }
        }
    }
}
