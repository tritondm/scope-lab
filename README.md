# scope-lab

An oscilloscope, spectrum analyser, spectrogram, stereo, level and tempo meter in one transparent window, written in Rust with `egui`.
Pick the source: a real input (for example a USB mixer), the monitor of an output
(whatever the computer is playing), or a built-in demo signal.

![scope-lab listening to a track: the tempo of 122.0 BPM in digits, pads flashing with lows, mids and highs, waveform, spectrum, scrolling spectrogram, stereo picture and level meters](docs/demo.gif)

It also turns your music into videos, 16:9 and 9:16 in one go ([how](#videos-of-your-music)). Here with a real track,
kraXon's triton-0-1:

![The visualizer in both video formats: with every kick a red dot in a disc of lines grows into a ring, surrounded by spectrum bars, next to the waveform, logo and title](docs/visualizer.gif)

The window follows the active [Omarchy](https://omarchy.org) theme live (colours are read from
`~/.local/state/omarchy/current/theme/colors.toml`). Without Omarchy it uses a dark fallback palette.

## Requirements

- Rust (edition 2024, so a recent stable toolchain) and `cargo`
- PipeWire with its development files, ALSA development files, and `clang` (the `pipewire` crate generates bindings)
  - Arch/Omarchy: `pipewire alsa-lib clang` (usually already installed)
  - Debian/Ubuntu: `libpipewire-0.3-dev libasound2-dev libspa-0.2-dev clang pkg-config`
- A Wayland or X11 session
- To choose a logo with **Browse…**: `xdg-desktop-portal` with a backend for your desktop (usually already installed), or `zenity`

## Install

On Arch and Omarchy, install the ready-made package from the [releases](https://github.com/tritondm/scope-lab/releases):

```
sudo pacman -U https://github.com/tritondm/scope-lab/releases/download/v0.5.0/scope-lab-0.5.0-1-x86_64.pkg.tar.zst
```

It is built by GitHub Actions from the tagged source and is not signed. It does not update itself.

**Windows 10 and 11:** download [scope-lab-0.5.0-windows-x86_64.zip](https://github.com/tritondm/scope-lab/releases/download/v0.5.0/scope-lab-0.5.0-windows-x86_64.zip),
unpack it and start `scope-lab.exe`. Nothing gets installed. It needs a graphics driver with DirectX 12.
The program is not signed, so Windows may warn on the first start ("More info", then "Run anyway").
The Windows version is new: the window is tested, recording real audio is not yet. Reports are welcome.

Or build it yourself, on any Linux distribution:

```
./install.sh
```

Builds a release binary and installs it for the current user into `~/.local`
(binary, icon and `.desktop` entry), so it shows up in the app launcher as "Scope Lab".
Needs a Rust toolchain; audio goes through PipeWire (via `cpal`).

## Run

```
scope-lab                # first real input, else the demo signal
scope-lab --demo         # demo signal: a 110 Hz sawtooth whose filter opens and closes
scope-lab --alpha 255    # start with an opaque background (0 = fully transparent)
scope-lab --list         # list inputs and output monitors
scope-lab --probe pipewire:input_default   # listen for 1.5 s and print level and peak (no window)
```

## Controls

The bar at the top holds the source, a rescan button, **Freeze** and **⚙ Settings**. Everything else is in the
settings menu, grouped into Display, Scope, Spectrum and Spectrogram; hovering a setting explains what it does.

![The settings menu of scope-lab: Display, Scope, Spectrum and Spectrogram settings in one drop-down](docs/settings.png)

| What | Where |
|---|---|
| Source | Drop-down in the bar ("Input: …" or "Monitor: …"), 🔄 rescans the devices |
| Freeze | "⏸ Freeze" in the bar stops all views |
| Display | Settings → background opacity (0 % = fully transparent), which views to show, title bar, always on top |
| Scope | Settings → length (time window), gain, trigger on/off and level |
| Spectrum | Settings → FFT size, dB range, fall rate (smoothing); hovering the spectrum shows frequency and level |
| Spectrogram | Settings → time span, floor and ceiling of the heat colours; hovering shows frequency, level and time |
| Stereo | Vectorscope (mono is a vertical line, it zooms to the signal) and phase correlation; below 0 the sound gets thin or vanishes in mono |
| Levels | Peak (2 s hold) and RMS for left and right; clip lights stay on until you click the meter |
| Tempo | Beats per minute, first shown after about 4 s; pale when the beat has stopped. **×2** and **÷2** if it reads half or double of what you mean. The pads light up with hits in the lows (below 160 Hz), mids and highs (above 2.5 kHz) |
| Channels | Drop-down next to the source, for devices with more than two channels: all, or one pair |
| Hide the bar | **H** |

The window starts with a title bar on Windows and without one on Linux (Settings → Title bar). Without it, drag the
window by the graph area.

The spectrum is logarithmic (20 Hz to 20 kHz) in dBFS: a full-scale sine reads 0 dB.
The peak frequency is refined with a parabola between bins, so it is finer than the bin width.

## Videos of your music

**⏺ Record** saves what the selected source plays. After **⏹ Stop**, two videos are computed from it:
1920×1080 for YouTube and 1080×1920 for Shorts, Reels and TikTok, each with its own layout, at 30 pictures per second.
**Visualizer** shows the picture live. Sound and videos end up in `Videos/scope-lab/<date and time>/`:

```
2026-12-26_20-15-00_My track.wav         the recording, 32-bit float
2026-12-26_20-15-00_My track-16x9.mp4
2026-12-26_20-15-00_My track-9x16.mp4
```

**🎬 Video** sets title, logo (PNG), font and colours, and whether the upright video holds the whole recording or
only its loudest 15, 30 or 60 seconds. **Browse…** picks the logo with the file dialog of your
system. Without a logo of your own the kraXon logo is shown; write `none` into the field to hide it.
Everything except the title is remembered in `~/.config/scope-lab/video.toml`.

The videos are not filmed from the window, so you can hide it or work on something else meanwhile. Closing the
window ends the recording; the program finishes the videos before it quits. Switching the source also ends it.

The same works with a finished sound file (WAV, FLAC, MP3 and whatever else `ffmpeg` reads). The videos are saved
next to it, and existing files are never replaced:

```
scope-lab --render track.wav --title "My track"
scope-lab --render track.wav --clip 30               # upright video: only the loudest 30 s
scope-lab --render track.wav --from 85 --length 30   # both videos: 30 s from 1:25
```

This needs `ffmpeg` (Arch: `ffmpeg`; on Windows `ffmpeg.exe` and `ffprobe.exe` in the `PATH`). Without it, only the sound is saved.

## Hyprland

"Always on top" cannot be honoured by every Wayland compositor. On Hyprland, a window rule for the
class `scope-lab` can keep the window floating and pinned; the rule syntax depends on your Hyprland version.

## Troubleshooting

- **No input listed:** start `scope-lab --list`. If it is empty, check that PipeWire runs (`wpctl status`).
- **Silence on a real input:** the level meter in the scope stays flat. Check the input is not muted (`wpctl status`)
  and raise the **Gain** slider.
- **Nothing from a USB mixer:** the mixer must be set as an input device by the system; select it under **Source** ("Input: …").
- **Window shows through to the desktop:** that is the point. Raise **Background** for an opaque window.

## Layout

- `src/audio.rs`: device list, input stream (cpal, PipeWire host), ring buffer, demo signal
- `src/dsp.rs`: FFT spectrum (Hann window, dBFS, smoothing) and scope trigger, with tests
- `src/spectrogram.rs`: scrolling heat map of the spectrum over time, with tests
- `src/meter.rs`: peak, RMS, clipping and phase correlation, with tests
- `src/beat.rs`: tempo and hits in the lows, mids and highs, with tests
- `src/visual.rs`: the visualizer picture, with tests
- `src/style.rs`: its colours, logo, font and title, with tests
- `src/record.rs`: recording to WAV and video export with `ffmpeg`, with tests
- `src/theme.rs`: Omarchy palette and a watcher that notices theme switches
- `src/app.rs`: user interface and drawing
- Design notes: [docs/architecture.md](docs/architecture.md); changes: [CHANGELOG.md](CHANGELOG.md)
- Tests: `cargo test`

## Known limits

- Scope, spectrum and spectrogram show the mono mix of left and right.
- The tempo needs a clear beat. With free playing or few hits it can be wrong or missing; the demo signal has none.
- A recording is limited to 4 GB, about three hours at 48 kHz.
- The peak level is the sample peak, not the true peak between samples.
- The audio callback briefly locks the ring buffer (mutex); that is enough for this use.
- Switching sources can make cpal print "Device disconnected" in the terminal. It is harmless.
- Slow voltages (LFOs, envelopes) do not show up on an audio input, because it blocks DC.

## Privacy

Scope Lab works entirely on your computer and sends nothing anywhere, see [PRIVACY.md](PRIVACY.md).

## License

MIT, see [LICENSE](LICENSE). The kraXon logo (`share/logo-on-*.png`) is not covered by it: it may be used as part of
scope-lab, all other rights stay with kraXon.
