# scope-lab

An oscilloscope, spectrum analyser, spectrogram, stereo and level meter in one transparent window, written in Rust with `egui`.
Pick the source: a real input (for example a USB mixer), the monitor of an output
(whatever the computer is playing), or a built-in demo signal.

![scope-lab showing the demo signal: waveform, spectrum, scrolling spectrogram, stereo picture and level meters](docs/demo.gif)

The window follows the active [Omarchy](https://omarchy.org) theme live (colours are read from
`~/.local/state/omarchy/current/theme/colors.toml`). Without Omarchy it uses a dark fallback palette.

## Requirements

- Rust (edition 2024, so a recent stable toolchain) and `cargo`
- PipeWire with its development files, ALSA development files, and `clang` (the `pipewire` crate generates bindings)
  - Arch/Omarchy: `pipewire alsa-lib clang` (usually already installed)
  - Debian/Ubuntu: `libpipewire-0.3-dev libasound2-dev libspa-0.2-dev clang pkg-config`
- A Wayland or X11 session

## Install

On Arch and Omarchy, install the ready-made package from the [releases](https://github.com/tritondm/scope-lab/releases):

```
sudo pacman -U https://github.com/tritondm/scope-lab/releases/download/v0.3.0/scope-lab-0.3.0-1-x86_64.pkg.tar.zst
```

It is built by GitHub Actions from the tagged source and is not signed. It does not update itself.

**Windows 10 and 11:** download [scope-lab-0.3.0-windows-x86_64.zip](https://github.com/tritondm/scope-lab/releases/download/v0.3.0/scope-lab-0.3.0-windows-x86_64.zip),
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
| Channels | Drop-down next to the source, for devices with more than two channels: all, or one pair |
| Hide the bar | **H** |

Without the title bar, drag the window by the graph area.

The spectrum is logarithmic (20 Hz to 20 kHz) in dBFS: a full-scale sine reads 0 dB.
The peak frequency is refined with a parabola between bins, so it is finer than the bin width.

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
- `src/theme.rs`: Omarchy palette and a watcher that notices theme switches
- `src/app.rs`: user interface and drawing
- Design notes: [docs/architecture.md](docs/architecture.md); changes: [CHANGELOG.md](CHANGELOG.md)
- Tests: `cargo test`

## Known limits

- Scope, spectrum and spectrogram show the mono mix of left and right.
- The peak level is the sample peak, not the true peak between samples.
- The audio callback briefly locks the ring buffer (mutex); that is enough for this use.
- Switching sources can make cpal print "Device disconnected" in the terminal. It is harmless.
- Slow voltages (LFOs, envelopes) do not show up on an audio input, because it blocks DC.

## License

MIT, see [LICENSE](LICENSE).
