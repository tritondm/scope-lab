//! Audio input (cpal) and a demo test signal that needs no hardware.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use std::sync::{Arc, Mutex};

pub const RING_LEN: usize = 1 << 16;

/// Ring buffer holding the most recently heard mono samples.
pub struct Ring {
    data: Vec<f32>,
    pos: usize,
    filled: usize,
    total: u64,
    pub sample_rate: u32,
}

impl Ring {
    pub fn new(sample_rate: u32) -> Self {
        Self { data: vec![0.0; RING_LEN], pos: 0, filled: 0, total: 0, sample_rate }
    }

    pub fn push(&mut self, s: f32) {
        self.data[self.pos] = s;
        self.pos = (self.pos + 1) % RING_LEN;
        self.filled = (self.filled + 1).min(RING_LEN);
        self.total += 1;
    }

    /// Samples pushed since the last `clear`, including those already overwritten.
    pub fn total(&self) -> u64 {
        self.total
    }

    pub fn clear(&mut self, sample_rate: u32) {
        self.data.iter_mut().for_each(|x| *x = 0.0);
        self.pos = 0;
        self.filled = 0;
        self.total = 0;
        self.sample_rate = sample_rate;
    }

    /// Copies the last `n` samples (oldest first) into `out`. Missing
    /// samples at the start are padded with silence.
    pub fn latest(&self, n: usize, out: &mut Vec<f32>) {
        out.clear();
        let n = n.min(RING_LEN);
        let have = n.min(self.filled);
        out.resize(n - have, 0.0);
        let start = (self.pos + RING_LEN - have) % RING_LEN;
        for i in 0..have {
            out.push(self.data[(start + i) % RING_LEN]);
        }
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
fn host() -> cpal::Host {
    cpal::host_from_id(cpal::HostId::PipeWire).unwrap_or_else(|_| cpal::default_host())
}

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
            let raw = d
                .description()
                .map(|desc| desc.to_string())
                .unwrap_or_else(|_| id.clone());
            let (rank, label) = classify(&id, &raw);
            out.push((rank, InputInfo { id, label }));
        }
    }
    out.sort_by_key(|(rank, _)| *rank);
    out.into_iter().map(|(_, i)| i).collect()
}

/// Ordering and readable names: real inputs first, outputs after them as
/// "Monitor" (listens to what the computer plays there).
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
                    // mono mix of all channels
                    let sum: f32 = frame.iter().map(|s| s.to_sample::<f32>()).sum();
                    ring.push(sum / frame.len() as f32);
                }
            },
            |e| eprintln!("Audio error: {e}"),
            None,
        )
        .map_err(|e| format!("Could not build the stream: {e}"))
}

/// Test signal: a 110 Hz sawtooth built from harmonics whose cutoff slowly
/// opens and closes. The spectrum shows the harmonics coming and going.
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

    /// Erzeugt so viele Samples, wie seit dem letzten Aufruf vergangen sind.
    pub fn advance(&mut self, dt: f32, ring: &SharedRing) {
        self.t += dt;
        let cutoff = 200.0 * 2.0_f32.powf(3.0 * (0.5 + 0.5 * (self.t * 0.6).sin()));
        self.rebuild_table(cutoff);
        let want = dt * DEMO_RATE as f32 + self.carry;
        let n = want.floor() as usize;
        self.carry = want - n as f32;
        let step = DEMO_F0 / DEMO_RATE as f32;
        let mut ring = ring.lock().unwrap();
        for _ in 0..n {
            let pos = self.phase * TABLE_LEN as f32;
            let i0 = pos as usize % TABLE_LEN;
            let i1 = (i0 + 1) % TABLE_LEN;
            let frac = pos - pos.floor();
            ring.push(self.table[i0] * (1.0 - frac) + self.table[i1] * frac);
            self.phase = (self.phase + step).fract();
        }
    }
}
