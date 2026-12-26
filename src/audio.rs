//! Audio input (cpal) and a demo test signal that needs no hardware.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use std::sync::{Arc, Mutex};

pub const RING_LEN: usize = 1 << 16;

/// Ring buffer holding the most recently heard samples as left/right frames.
pub struct Ring {
    data: Vec<[f32; 2]>,
    pos: usize,
    filled: usize,
    total: u64,
    pub sample_rate: u32,
    /// Which pair of input channels is heard (0 = channels 1 and 2), or all of them.
    pub pair: Option<usize>,
    /// While recording: every frame, until the recorder fetches it.
    pub tap: Option<Vec<[f32; 2]>>,
}

impl Ring {
    pub fn new(sample_rate: u32) -> Self {
        Self { data: vec![[0.0; 2]; RING_LEN], pos: 0, filled: 0, total: 0, sample_rate, pair: None, tap: None }
    }

    /// Adds a mono sample.
    #[cfg(test)]
    pub fn push(&mut self, s: f32) {
        self.push_frame([s, s]);
    }

    pub fn push_frame(&mut self, frame: [f32; 2]) {
        self.data[self.pos] = frame;
        self.pos = (self.pos + 1) % RING_LEN;
        self.filled = (self.filled + 1).min(RING_LEN);
        self.total += 1;
        if let Some(tap) = &mut self.tap {
            tap.push(frame);
        }
    }

    /// Frames pushed since the last `clear`, including those already overwritten.
    pub fn total(&self) -> u64 {
        self.total
    }

    pub fn clear(&mut self, sample_rate: u32) {
        self.data.iter_mut().for_each(|x| *x = [0.0; 2]);
        self.pos = 0;
        self.filled = 0;
        self.total = 0;
        self.sample_rate = sample_rate;
    }

    /// Copies the last `n` samples (oldest first, mono mix) into `out`. Missing
    /// samples at the start are padded with silence.
    pub fn latest(&self, n: usize, out: &mut Vec<f32>) {
        out.clear();
        let n = n.min(RING_LEN);
        let have = n.min(self.filled);
        out.resize(n - have, 0.0);
        let start = (self.pos + RING_LEN - have) % RING_LEN;
        for i in 0..have {
            let [l, r] = self.data[(start + i) % RING_LEN];
            out.push((l + r) / 2.0);
        }
    }

    /// Copies the last `n` frames (oldest first) into `out`, fewer if there are not as many.
    pub fn latest_frames(&self, n: usize, out: &mut Vec<[f32; 2]>) {
        out.clear();
        let have = n.min(self.filled);
        let start = (self.pos + RING_LEN - have) % RING_LEN;
        out.extend((0..have).map(|i| self.data[(start + i) % RING_LEN]));
    }
}

pub type SharedRing = Arc<Mutex<Ring>>;

/// One selectable input.
#[derive(Clone)]
pub struct InputInfo {
    pub id: String,
    pub label: String,
}

/// Prefers the PipeWire host (every device selectable on its own), else ALSA.
#[cfg(target_os = "linux")]
fn host() -> cpal::Host {
    cpal::host_from_id(cpal::HostId::PipeWire).unwrap_or_else(|_| cpal::default_host())
}

#[cfg(not(target_os = "linux"))]
fn host() -> cpal::Host {
    cpal::default_host()
}

fn device_name(device: &cpal::Device, id: &str) -> String {
    device.description().map(|d| d.to_string()).unwrap_or_else(|_| id.to_string())
}

#[cfg(target_os = "linux")]
pub fn list_inputs() -> Vec<InputInfo> {
    let host = host();
    let mut out: Vec<(u8, InputInfo)> = Vec::new();
    if let Ok(devs) = host.input_devices() {
        for d in devs {
            let Ok(id) = d.id() else { continue };
            let id = id.to_string();
            if is_plugin_noise(&id) {
                continue;
            }
            let (rank, label) = classify(&id, &device_name(&d, &id));
            out.push((rank, InputInfo { id, label }));
        }
    }
    out.sort_by_key(|(rank, _)| *rank);
    out.into_iter().map(|(_, i)| i).collect()
}

/// Inputs first, then the outputs as "Monitor": Windows records an output that is
/// opened as an input (loopback). The default device comes first in each group.
#[cfg(not(target_os = "linux"))]
pub fn list_inputs() -> Vec<InputInfo> {
    let host = host();
    let mut out: Vec<(u8, InputInfo)> = Vec::new();
    let mut add = |device: cpal::Device, default: &Option<String>, rank: u8, kind: &str| {
        let Ok(id) = device.id() else { return };
        let id = id.to_string();
        let is_default = default.as_ref() == Some(&id);
        let label = format!("{kind}: {}", device_name(&device, &id));
        out.push((if is_default { rank } else { rank + 1 }, InputInfo { id, label }));
    };
    let id_of = |d: Option<cpal::Device>| d.and_then(|d| d.id().ok()).map(|id| id.to_string());
    let default_in = id_of(host.default_input_device());
    host.input_devices().into_iter().flatten().for_each(|d| add(d, &default_in, 0, "Input"));
    let default_out = id_of(host.default_output_device());
    host.output_devices().into_iter().flatten().for_each(|d| add(d, &default_out, 2, "Monitor"));
    out.sort_by_key(|(rank, _)| *rank);
    out.into_iter().map(|(_, i)| i).collect()
}

/// Ordering and readable names: real inputs first, outputs after them as
/// "Monitor" (listens to what the computer plays there).
#[cfg(target_os = "linux")]
fn classify(id: &str, raw: &str) -> (u8, String) {
    if id.ends_with(":input_default") {
        (0, "Default input (PipeWire)".to_string())
    } else if id.ends_with(":sink_default") {
        (3, "Monitor: default output (what the computer plays)".to_string())
    } else if id.contains("alsa_output") || id.contains(":sink") {
        (4, format!("Monitor: {raw}"))
    } else if id.contains("alsa_input") {
        (1, format!("Input: {raw}"))
    } else if id.ends_with(":pipewire") {
        (5, raw.to_string())
    } else {
        (2, raw.to_string())
    }
}

/// ALSA plugins such as "null" or the sample-rate converters are not inputs
/// worth measuring.
#[cfg(target_os = "linux")]
fn is_plugin_noise(id: &str) -> bool {
    const PLUGINS: [&str; 9] =
        ["null", "lavrate", "samplerate", "speexrate", "oss", "speex", "upmix", "vdownmix", "usbstream"];
    let name = id.strip_prefix("alsa:").unwrap_or(id);
    PLUGINS.iter().any(|p| name == *p || name.starts_with(&format!("{p}:")))
}

/// Runs as long as the object lives; dropping it stops the stream.
pub struct Capture {
    _stream: cpal::Stream,
    pub sample_rate: u32,
    pub channels: u16,
    pub format: String,
}

pub fn open_input(id: &str, ring: SharedRing) -> Result<Capture, String> {
    let host = host();
    let dev_id = id.parse().map_err(|e| format!("Invalid device id: {e}"))?;
    let device = host.device_by_id(&dev_id).ok_or("Device not found")?;
    let config = device
        .default_input_config()
        // An output on Windows, opened to hear what it plays.
        .or_else(|e| device.default_output_config().map_err(|_| e))
        .map_err(|e| format!("No input configuration: {e}"))?;
    let sample_rate = config.sample_rate();
    let channels = config.channels();
    let format = config.sample_format();
    ring.lock().unwrap().clear(sample_rate);

    let cfg = config.into();
    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, &cfg, channels, ring)?,
        SampleFormat::I16 => build::<i16>(&device, &cfg, channels, ring)?,
        SampleFormat::I32 => build::<i32>(&device, &cfg, channels, ring)?,
        SampleFormat::U16 => build::<u16>(&device, &cfg, channels, ring)?,
        other => return Err(format!("Sample format {other} is not supported yet")),
    };
    stream.play().map_err(|e| format!("Could not start the stream: {e}"))?;
    Ok(Capture { _stream: stream, sample_rate, channels, format: format.to_string() })
}

fn build<T>(
    device: &cpal::Device,
    cfg: &cpal::StreamConfig,
    channels: u16,
    ring: SharedRing,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + Send + 'static,
    f32: FromSample<T>,
{
    let ch = channels.max(1) as usize;
    device
        .build_input_stream(
            *cfg,
            move |data: &[T], _: &_| {
                let Ok(mut ring) = ring.lock() else { return };
                for frame in data.chunks(ch) {
                    let stereo = to_stereo(frame.len(), ring.pair, |i| frame[i].to_sample::<f32>());
                    ring.push_frame(stereo);
                }
            },
            |e| eprintln!("Audio error: {e}"),
            None,
        )
        .map_err(|e| format!("Could not build the stream: {e}"))
}

/// Left and right from a frame of `channels` samples: the chosen pair, or without a
/// choice the mean of the odd-numbered channels (left) and of the even-numbered (right).
fn to_stereo(channels: usize, pair: Option<usize>, sample: impl Fn(usize) -> f32) -> [f32; 2] {
    match pair {
        _ if channels == 1 => [sample(0); 2],
        // A last channel without a partner is heard on both sides.
        Some(p) if 2 * p < channels => [sample(2 * p), sample((2 * p + 1).min(channels - 1))],
        _ => [0, 1].map(|side| {
            let count = (channels - side).div_ceil(2);
            (side..channels).step_by(2).map(&sample).sum::<f32>() / count as f32
        }),
    }
}

/// Test signal: a 110 Hz sawtooth built from harmonics whose cutoff slowly
/// opens and closes. The spectrum shows the harmonics coming and going. The stereo
/// width changes too; it only sits in the difference, so the mono mix stays clean.
pub struct Demo {
    phase: f32,
    t: f32,
    carry: f32,
    table: Vec<f32>,
}

pub const DEMO_RATE: u32 = 48_000;
const DEMO_F0: f32 = 110.0;
const TABLE_LEN: usize = 1024;

impl Demo {
    pub fn new() -> Self {
        Self { phase: 0.0, t: 0.0, carry: 0.0, table: vec![0.0; TABLE_LEN] }
    }

    fn rebuild_table(&mut self, cutoff: f32) {
        let max_h = ((DEMO_RATE as f32 / 2.0 / DEMO_F0) as usize).min(120);
        self.table.iter_mut().for_each(|x| *x = 0.0);
        for k in 1..=max_h {
            let fk = DEMO_F0 * k as f32;
            let amp = (1.0 / k as f32) / (1.0 + (fk / cutoff).powi(4)).sqrt();
            if amp < 1e-4 {
                continue;
            }
            for (i, x) in self.table.iter_mut().enumerate() {
                let ph = std::f32::consts::TAU * k as f32 * i as f32 / TABLE_LEN as f32;
                *x += amp * ph.sin();
            }
        }
        let peak = self.table.iter().fold(1e-6_f32, |a, b| a.max(b.abs()));
        self.table.iter_mut().for_each(|x| *x = *x / peak * 0.8);
    }

    /// The wave at `phase` (0..1), interpolated.
    fn read(&self, phase: f32) -> f32 {
        let pos = phase * TABLE_LEN as f32;
        let i0 = pos as usize % TABLE_LEN;
        let i1 = (i0 + 1) % TABLE_LEN;
        let frac = pos - pos.floor();
        self.table[i0] * (1.0 - frac) + self.table[i1] * frac
    }

    /// Erzeugt so viele Samples, wie seit dem letzten Aufruf vergangen sind.
    pub fn advance(&mut self, dt: f32, ring: &SharedRing) {
        self.t += dt;
        let cutoff = 200.0 * 2.0_f32.powf(3.0 * (0.5 + 0.5 * (self.t * 0.6).sin()));
        self.rebuild_table(cutoff);
        let want = dt * DEMO_RATE as f32 + self.carry;
        let n = want.floor() as usize;
        self.carry = want - n as f32;
        let step = DEMO_F0 / DEMO_RATE as f32;
        let width = 0.1 * (1.0 - (self.t * 0.9).cos());
        let mut ring = ring.lock().unwrap();
        for _ in 0..n {
            let mid = self.read(self.phase);
            let side = width * self.read((self.phase + 0.25).fract());
            ring.push_frame([mid + side, mid - side]);
            self.phase = (self.phase + step).fract();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_channels() {
        let four = |i: usize| [1.0, 2.0, 3.0, 6.0][i];
        assert_eq!(to_stereo(4, None, four), [2.0, 4.0]);
        assert_eq!(to_stereo(4, Some(1), four), [3.0, 6.0]);
        // A pair the device does not have falls back to all channels.
        assert_eq!(to_stereo(4, Some(2), four), [2.0, 4.0]);
        assert_eq!(to_stereo(1, None, four), [1.0, 1.0]);
        assert_eq!(to_stereo(3, Some(1), four), [3.0, 3.0]);
    }

    #[test]
    fn ring_keeps_sides_apart_and_mixes_to_mono() {
        let mut ring = Ring::new(48_000);
        ring.push_frame([1.0, 0.0]);
        ring.push_frame([0.5, -0.5]);
        let (mut mono, mut frames) = (Vec::new(), Vec::new());
        ring.latest(3, &mut mono);
        ring.latest_frames(3, &mut frames);
        assert_eq!(mono, [0.0, 0.5, 0.0]);
        assert_eq!(frames, [[1.0, 0.0], [0.5, -0.5]]);
    }
}
