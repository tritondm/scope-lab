# Architecture

scope-lab has one window and a handful of small modules. Audio flows one way:

```
 input device ──(cpal callback)──► Ring buffer ──► app (every frame) ──► scope / spectrum / spectrogram / meters
 demo signal ───────────────────►     ▲
                                      └── left/right frames, newest at the end
```

## Modules

| File | Responsibility |
|---|---|
| `src/audio.rs` | Lists devices (`list_inputs`), opens one (`open_input`), converts any sample format to `f32`, reduces the channels to left and right (`to_stereo`) and pushes into the `Ring`. Also holds the `Demo` signal. |
| `src/dsp.rs` | `Spectrum` (Hann window, real FFT, dBFS magnitude, per-bin smoothing, parabolic peak) and `trigger_start` for the scope. No I/O, fully unit-tested. |
| `src/spectrogram.rs` | `Spectrogram`: history of levels (circular, 1024 columns by 512 log-frequency rows), heat colours and the texture it is drawn from. |
| `src/meter.rs` | `Meter`: peak, hold, RMS, clipping and correlation per frame of audio, timed in samples. |
| `src/beat.rs` | `Beat`: onsets per frequency range, the pads' light, and the tempo from how the onsets repeat, timed in samples. |
| `src/visual.rs` | `Analysis` (envelopes, bars, waveform, timed in samples) and `Picture`, which draws it on the CPU into RGB pixels of any size. |
| `src/style.rs` | `Settings` of the visualizer and their file, `Style` with everything needed to draw. |
| `src/record.rs` | `Recorder` (ring to WAV) and `Render` (sound file to two MP4 files with `ffmpeg`). |
| `src/theme.rs` | `Palette` parsed from Omarchy's `colors.toml`, and `Watch`, a `notify` watcher on `~/.local/state/omarchy/current` that flags theme switches. |
| `src/app.rs` | The egui application: controls, drawing of scope and spectrum, window behaviour. |
| `src/main.rs` | Command line (`--demo`, `--alpha`, `--list`, `--probe`, `--render`) and window setup. |

## Decisions worth knowing

- **PipeWire host.** `cpal` is built with its `pipewire` feature so every device is listed on its own. The
  ALSA host would show only a generic "pipewire" entry. Output sinks are listed too; opening one captures its
  monitor, which is how "what the computer plays" works.
- **Ring buffer with a mutex.** The audio callback pushes samples under a short lock and the UI copies the latest
  window out of it. This is simple and good enough at UI frame rates; a lock-free ring would only matter for
  much higher rates.
- **dBFS scaling.** Magnitudes are `|X[k]| * 2 / sum(window)`, so a full-scale sine reads 0 dB regardless of FFT size.
- **Smoothing.** Bars rise instantly and fall by at most `fall_db` per frame.
- **Spectrogram timing.** A column every `span * rate / 1024` samples, counted with `Ring::total`, not one per
  frame. After a pause (freeze, hidden view) it continues with what the ring still holds, so the gap is not shown.
- **Tempo.** Autocorrelation of the onsets of the last 12 s, refined over many beats for the decimal. The last 3.5 s are
  also judged alone: if they agree twice on a slightly different tempo, a knob was turned and older onsets are dropped.
- **Scope trigger.** A rising edge through the level, armed only after the signal has been below
  `level - hysteresis`, so noise cannot cause jitter. With no edge the scope starts at sample 0.
- **Drawing area.** The bar may grow wider than a very narrow window, so the plot area is clamped to the window
  rectangle (`intersect(full)` in `ScopeApp::ui`).
- **Recording apart from the window.** `Ring::tap` collects every frame while recording and a thread writes it to
  disk. The window cannot do that: a hidden window is not redrawn, and the ring holds little more than a second.
- **Videos are computed, not filmed.** The picture is a function of the sound alone, so the export reads the WAV
  file and draws picture after picture. Nothing is dropped, both formats get their own layout, and the preview
  shows the same drawing code. `ffmpeg` is a separate program, not a library, to keep the build simple.
- **File dialog.** `rfd` opens the dialog of the system: Explorer on Windows, the desktop portal on Linux. It waits in
  a thread of its own, so the views and a recording go on while it is open.
- **Theme.** The palette is re-read when the watcher fires, never polled. A theme switch replaces files and
  symlinks inside `current/`, so the parent folder is watched, not the file.
- **Transparency.** The viewport is created transparent, egui's clear colour is fully transparent, and the
  background is a rectangle painted with the theme background and the slider's alpha.

## Adding a source type

Everything downstream only sees `Ring`. A new source (file playback, network, ...) needs to push left/right `f32`
frames into the `SharedRing` and set the ring's sample rate with `Ring::clear(sample_rate)`.
