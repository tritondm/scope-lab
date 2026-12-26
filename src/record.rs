//! Records the input to a WAV file and turns sound files into visualizer videos.
//!
//! The videos are computed from the finished sound file, not filmed from the window: no
//! picture gets lost, and both formats have a layout of their own. `ffmpeg` decodes and encodes.

use crate::audio::SharedRing;
use crate::style::{Style, home_dir};
use crate::visual::{Analysis, Picture};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const FPS: usize = 30;
const RATE: usize = 48_000;
/// Sound heard before the start of an excerpt, so the picture does not begin empty.
const LEAD_IN: f64 = 3.0;

/// Name at the end of the file, width and height.
const FORMATS: [(&str, usize, usize); 2] = [("16x9", 1920, 1080), ("9x16", 1080, 1920)];

// ------------------------------------------------------------------ Recording

/// Writes everything the ring hears into a file until `stop`.
pub struct Recorder {
    pub path: PathBuf,
    pub started: Instant,
    stop: Arc<AtomicBool>,
    writer: JoinHandle<io::Result<()>>,
}

impl Recorder {
    pub fn start(ring: SharedRing, path: PathBuf) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut file = File::create_new(&path)?;
        let rate = {
            let mut ring = ring.lock().unwrap();
            ring.tap = Some(Vec::new());
            ring.sample_rate
        };
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        // A thread of its own: the window gets no time to draw while it is hidden.
        let writer = thread::spawn(move || {
            let result = write_wav(&mut file, rate, &ring, &flag);
            ring.lock().unwrap().tap = None;
            result
        });
        Ok(Self { path, started: Instant::now(), stop, writer })
    }

    /// True if the file could not be written any more.
    pub fn failed(&self) -> bool {
        self.writer.is_finished()
    }

    pub fn stop(self) -> Result<PathBuf, String> {
        self.stop.store(true, Ordering::Relaxed);
        match self.writer.join() {
            Ok(Ok(())) => Ok(self.path),
            Ok(Err(e)) => Err(format!("Recording {}: {e}", self.path.display())),
            Err(_) => Err("The recording stopped unexpectedly".to_string()),
        }
    }
}

fn write_wav(file: &mut File, rate: u32, ring: &SharedRing, stop: &AtomicBool) -> io::Result<()> {
    let mut data_len = 0u64;
    file.write_all(&wav_header(rate, 0))?;
    loop {
        let last = stop.load(Ordering::Relaxed);
        let frames = ring.lock().unwrap().tap.as_mut().map(std::mem::take).unwrap_or_default();
        let bytes: Vec<u8> = frames.iter().flatten().flat_map(|s| s.to_le_bytes()).collect();
        file.write_all(&bytes)?;
        data_len += bytes.len() as u64;
        // The header is always up to date, so a crash does not cost the recording.
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&wav_header(rate, data_len))?;
        file.seek(SeekFrom::End(0))?;
        if last {
            return file.sync_all();
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// Header of a stereo WAV file with 32-bit float samples.
fn wav_header(rate: u32, data_len: u64) -> Vec<u8> {
    let len = data_len.min(u32::MAX as u64 - 36) as u32;
    let mut h = Vec::with_capacity(44);
    h.extend(b"RIFF");
    h.extend((len + 36).to_le_bytes());
    h.extend(b"WAVEfmt ");
    h.extend(16u32.to_le_bytes());
    h.extend(3u16.to_le_bytes()); // float
    h.extend(2u16.to_le_bytes());
    h.extend(rate.to_le_bytes());
    h.extend((rate * 8).to_le_bytes());
    h.extend(8u16.to_le_bytes());
    h.extend(32u16.to_le_bytes());
    h.extend(b"data");
    h.extend(len.to_le_bytes());
    h
}

/// `<videos>/scope-lab/<time>_<title>/<time>_<title>.wav`
pub fn new_path(title: &str) -> Option<PathBuf> {
    let mut name = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string();
    let title: String = title.trim().chars().map(|c| if c.is_alphanumeric() || " -.".contains(c) { c } else { '_' }).collect();
    let title = title.trim_end_matches(['.', ' ']);
    if !title.is_empty() {
        name = format!("{name}_{title}");
    }
    Some(videos_dir()?.join("scope-lab").join(&name).join(format!("{name}.wav")))
}

fn videos_dir() -> Option<PathBuf> {
    let home = home_dir()?;
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or(home.join(".config"));
    let chosen = std::fs::read_to_string(config.join("user-dirs.dirs")).ok().and_then(|text| {
        let line = text.lines().find_map(|l| l.trim().strip_prefix("XDG_VIDEOS_DIR=").map(str::to_string))?;
        let value = line.trim_matches('"');
        Some(value.strip_prefix("$HOME/").map_or(PathBuf::from(value), |rest| home.join(rest)))
    });
    Some(chosen.filter(|d| d.is_absolute()).unwrap_or(home.join("Videos")))
}

// ------------------------------------------------------------------ Videos

pub struct Job {
    pub audio: PathBuf,
    pub style: Style,
    /// Start and length in seconds for both videos, otherwise the whole file.
    pub range: Option<(f64, f64)>,
    /// Upright video: only the loudest stretch of this many seconds.
    pub clip: Option<f64>,
}

/// A video being computed in the background.
pub struct Render {
    pub audio: PathBuf,
    progress: Arc<[AtomicU32; 2]>,
    worker: JoinHandle<Result<Vec<PathBuf>, String>>,
}

impl Render {
    pub fn start(job: Job) -> Self {
        let progress = Arc::new([AtomicU32::new(0), AtomicU32::new(0)]);
        let audio = job.audio.clone();
        let shared = progress.clone();
        Self { audio, progress, worker: thread::spawn(move || render(&job, &shared)) }
    }

    /// 0 to 100.
    pub fn percent(&self) -> u32 {
        self.progress.iter().map(|p| p.load(Ordering::Relaxed)).sum::<u32>() / 20
    }

    pub fn finished(&self) -> bool {
        self.worker.is_finished()
    }

    /// Waits for the end.
    pub fn result(self) -> Result<Vec<PathBuf>, String> {
        self.worker.join().unwrap_or_else(|_| Err("The video stopped unexpectedly".to_string()))
    }
}

fn render(job: &Job, progress: &[AtomicU32; 2]) -> Result<Vec<PathBuf>, String> {
    let total = duration(&job.audio)?;
    let (from, length) = match job.range {
        Some((from, _)) if from >= total => return Err(format!("The recording is only {total:.1} s long")),
        Some((from, length)) => (from, length.min(total - from)),
        None => (0.0, total),
    };
    if length < 1.0 / FPS as f64 {
        return Err("The recording is empty".to_string());
    }
    let upright = match job.clip {
        Some(clip) if clip < length => (from + loudest(&job.audio, from, length, clip)?, clip),
        _ => (from, length),
    };
    thread::scope(|scope| {
        let ranges = [(from, length), upright];
        let workers: Vec<_> = FORMATS
            .iter()
            .zip(ranges)
            .zip(progress)
            .map(|((format, range), progress)| scope.spawn(move || render_one(job, *format, range, progress)))
            .collect();
        // Both run to the end, so one failure does not leave half a file of the other.
        let results: Vec<_> = workers.into_iter().map(|w| w.join().unwrap_or_else(|_| Err("The video stopped unexpectedly".into()))).collect();
        results.into_iter().collect()
    })
}

fn render_one(
    job: &Job,
    (name, width, height): (&str, usize, usize),
    (from, length): (f64, f64),
    progress: &AtomicU32,
) -> Result<PathBuf, String> {
    let lead = LEAD_IN.min(from);
    let mut decoder = decode(&job.audio, from - lead, length + lead, RATE, 2)?;
    let mut sound = decoder.stdout.take().ok_or("ffmpeg gives no sound")?;

    let target = free_path(&job.audio, name);
    let part = target.with_extension("part.mp4");
    let mut encoder = ffmpeg()
        .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-s", &format!("{width}x{height}"), "-r", &FPS.to_string(), "-i", "-"])
        .args(["-ss", &from.to_string(), "-t", &length.to_string(), "-i"])
        .arg(file_arg(&job.audio))
        .args(["-map", "0:v", "-map", "1:a:0"])
        .args(["-vf", "scale=out_color_matrix=bt709:out_range=tv,format=yuv420p"])
        .args(["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"])
        .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "17", "-c:a", "aac", "-b:a", "320k", "-ac", "2", "-ar", "48000"])
        .args(["-movflags", "+faststart", "-y"])
        .arg(file_arg(&part))
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(no_ffmpeg)?;
    let mut pictures = encoder.stdin.take().ok_or("ffmpeg takes no pictures")?;

    let mut analysis = Analysis::new(RATE as f32);
    let mut picture = Picture::new(width, height, &job.style);
    let mut failed = None;
    if lead > 0.0 {
        let frames = read_frames(&mut sound, (lead * RATE as f64).round() as usize).map_err(|e| e.to_string())?;
        frames.chunks(RATE / FPS).for_each(|c| analysis.advance(c));
    }
    let count = (length * FPS as f64).ceil() as usize;
    for i in 0..count {
        // The file may be a little shorter than it claims: the rest is silence.
        match read_frames(&mut sound, RATE / FPS) {
            Ok(mut frames) => {
                frames.resize(RATE / FPS, [0.0; 2]);
                analysis.advance(&frames);
            }
            Err(e) => {
                failed = Some(e.to_string());
                break;
            }
        }
        picture.draw(&analysis);
        if pictures.write_all(&picture.rgb).is_err() {
            break; // ffmpeg gave up; its message follows below
        }
        progress.store((i * 1000 / count) as u32, Ordering::Relaxed);
    }
    drop(pictures);
    drop(sound);
    let _ = decoder.wait();
    let output = encoder.wait_with_output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        // The first line names the cause, the rest are consequences.
        let text = String::from_utf8_lossy(&output.stderr);
        failed = Some(format!("ffmpeg: {}", text.lines().next().unwrap_or("stopped without a message")));
    }
    if let Some(e) = failed {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, &target).map_err(|e| e.to_string())?;
    progress.store(1000, Ordering::Relaxed);
    Ok(target)
}

fn ffmpeg_tool(name: &str) -> Command {
    let mut c = Command::new(name);
    c.args(["-hide_banner", "-v", "error"]).stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

fn ffmpeg() -> Command {
    ffmpeg_tool("ffmpeg")
}

/// A relative name starting with "-" or containing ":" must not be read as an option or a protocol.
fn file_arg(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or(path.to_path_buf())
}

fn no_ffmpeg(e: io::Error) -> String {
    if e.kind() == io::ErrorKind::NotFound {
        "ffmpeg is not installed, it is needed for videos".to_string()
    } else {
        format!("ffmpeg: {e}")
    }
}

/// Starts decoding to 32-bit float samples.
fn decode(audio: &Path, from: f64, length: f64, rate: usize, channels: usize) -> Result<Child, String> {
    ffmpeg()
        .args(["-ss", &from.to_string(), "-t", &length.to_string(), "-i"])
        .arg(file_arg(audio))
        .args(["-map", "0:a:0", "-ac", &channels.to_string(), "-ar", &rate.to_string(), "-f", "f32le", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(no_ffmpeg)
}

/// Reads up to `count` stereo frames, fewer at the end of the stream.
fn read_frames(from: &mut impl Read, count: usize) -> io::Result<Vec<[f32; 2]>> {
    let mut bytes = Vec::with_capacity(count * 8);
    from.by_ref().take(count as u64 * 8).read_to_end(&mut bytes)?;
    let sample = |b: &[u8]| f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    Ok(bytes.chunks_exact(8).map(|b| [sample(&b[..4]), sample(&b[4..])]).collect())
}

fn duration(audio: &Path) -> Result<f64, String> {
    if !audio.is_file() {
        return Err(format!("{} does not exist", audio.display()));
    }
    let output = ffmpeg_tool("ffprobe")
        .args(["-show_entries", "format=duration", "-of", "csv=p=0"])
        .arg(file_arg(audio))
        .output()
        .map_err(no_ffmpeg)?;
    let text = String::from_utf8_lossy(&output.stdout);
    text.trim().parse().map_err(|_| format!("{} is not a sound file ffmpeg can read", audio.display()))
}

/// Start (relative to `from`) of the loudest `clip` seconds.
fn loudest(audio: &Path, from: f64, length: f64, clip: f64) -> Result<f64, String> {
    const RATE: usize = 8000;
    const STEP: usize = RATE / 10;
    let mut decoder = decode(audio, from, length, RATE, 2)?;
    let mut sound = decoder.stdout.take().ok_or("ffmpeg gives no sound")?;
    let mut energy = Vec::new();
    loop {
        let frames = read_frames(&mut sound, STEP).map_err(|e| e.to_string())?;
        if frames.is_empty() {
            break;
        }
        energy.push(frames.iter().flatten().map(|s| (s * s) as f64).sum::<f64>());
    }
    let _ = decoder.wait();
    let start = loudest_window(&energy, (clip * 10.0).round() as usize) as f64 / 10.0;
    Ok(start.min(length - clip).max(0.0))
}

fn loudest_window(energy: &[f64], width: usize) -> usize {
    let mut sum: f64 = energy.iter().take(width).sum();
    let (mut best, mut at) = (sum, 0);
    for i in width..energy.len() {
        sum += energy[i] - energy[i - width];
        if sum > best {
            (best, at) = (sum, i + 1 - width);
        }
    }
    at
}

/// `<sound file>-<format>.mp4` next to the sound file; never one that exists.
fn free_path(audio: &Path, format: &str) -> PathBuf {
    let stem = audio.file_stem().unwrap_or_default().to_string_lossy();
    (1..)
        .map(|n| if n == 1 { format!("{stem}-{format}.mp4") } else { format!("{stem}-{format}-{n}.mp4") })
        .map(|name| audio.with_file_name(name))
        .find(|p| !p.exists())
        .expect("there is always a free number")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::Ring;
    use crate::theme::Palette;
    use std::sync::Mutex;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("scope-lab-test-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn record(path: PathBuf, frames: usize) -> PathBuf {
        let ring: SharedRing = Arc::new(Mutex::new(Ring::new(48_000)));
        ring.lock().unwrap().push_frame([9.0, 9.0]); // before the recording
        let recorder = Recorder::start(ring.clone(), path).unwrap();
        for i in 0..frames {
            let v = (i as f32 * 0.01).sin() * 0.5;
            ring.lock().unwrap().push_frame([v, -v]);
        }
        let path = recorder.stop().unwrap();
        ring.lock().unwrap().push_frame([9.0, 9.0]); // after it
        assert!(ring.lock().unwrap().tap.is_none());
        path
    }

    #[test]
    fn records_every_frame_even_more_than_the_ring_holds() {
        let dir = TempDir::new("wav");
        let count = crate::audio::RING_LEN * 2 + 17;
        let bytes = std::fs::read(record(dir.0.join("a.wav"), count)).unwrap();
        assert_eq!(bytes.len(), 44 + count * 8);
        assert_eq!(bytes[40..44], (count as u32 * 8).to_le_bytes());
        let frames = read_frames(&mut &bytes[44..], count + 1).unwrap();
        assert_eq!(frames.len(), count);
        assert!(frames.iter().enumerate().all(|(i, f)| f[0] == (i as f32 * 0.01).sin() * 0.5 && f[1] == -f[0]));
    }

    #[test]
    fn finds_the_loudest_stretch() {
        assert_eq!(loudest_window(&[1.0, 1.0, 5.0, 6.0, 1.0], 2), 2);
        assert_eq!(loudest_window(&[1.0, 2.0], 5), 0);
    }

    #[test]
    fn makes_both_videos() {
        if ffmpeg().arg("-version").stdout(Stdio::null()).status().is_err() {
            eprintln!("skipped: no ffmpeg");
            return;
        }
        let dir = TempDir::new("mp4");
        let audio = record(dir.0.join("a - b.wav"), 96_000);
        let job = || Job {
            audio: audio.clone(),
            style: Style::from_palette(&Palette::fallback()),
            range: None,
            clip: Some(1.0),
        };
        let files = Render::start(job()).result().unwrap();
        let names: Vec<_> = files.iter().map(|f| f.file_name().unwrap().to_str().unwrap()).collect();
        assert_eq!(names, ["a - b-16x9.mp4", "a - b-9x16.mp4"]);
        for (file, seconds) in files.iter().zip([2.0, 1.0]) {
            let d = duration(file).unwrap();
            assert!((d - seconds).abs() < 0.1, "{d}");
        }
        // Existing files stay; nothing half finished is left over.
        assert!(Render::start(job()).result().unwrap()[0].ends_with("a - b-16x9-2.mp4"));
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 5);
    }
}
