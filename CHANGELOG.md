# Changelog

## 0.5.0 - 2026-12-28

- Tempo: a digital display of the beats per minute (60 to 200), for instruments whose tempo knob has no numbers.
  It follows within seconds when the knob is turned. **×2** and **÷2** correct it when it reads half or double.
- Pads for lows, mids and highs that light up with every hit.

## 0.4.1 - 2026-12-27

- Logo: **Browse…** in the Video menu picks the PNG file with the system's file dialog.
  The line below shows which logo is in use.
- Windows: the window starts with a title bar. It can still be switched off in the settings.

## 0.4.0 - 2026-12-26

- Visualizer: a disc of lines that ripples with the bass, a ring of spectrum bars and the waveform, with your own
  logo, title, font and colours. Without a logo of your own it shows the kraXon logo.
- Record: saves the sound as WAV and turns it into two MP4 videos, 16:9 and 9:16. The upright one can hold only the
  loudest 15, 30 or 60 seconds. Needs `ffmpeg`.
- Command line: `--render` makes the same videos from an existing sound file.

## 0.3.0 - 2026-12-25

- Levels: peak with a 2 s hold, RMS and clip lights for left and right.
- Stereo: vectorscope with automatic zoom, and phase correlation.
- Runs on Windows (WASAPI), including output monitors.
- Widgets keep the palette when the system uses the opposite light or dark mode.
- Audio is captured in stereo. Devices with more than two channels get a menu to pick a pair of channels.

## 0.2.0 - 2026-12-25

- Spectrogram: a scrolling heat map of the spectrum over time (2 to 30 s, logarithmic 20 Hz to 20 kHz), with
  adjustable floor and ceiling and a readout of frequency, level and time under the mouse.
- Tidier controls: the bar keeps only source, rescan, Freeze and a ⚙ Settings menu; all other settings are
  grouped there (Display, Scope, Spectrum) with a description on hover.

## 0.1.0

- Oscilloscope with rising-edge trigger (hysteresis), adjustable time window and gain.
- Spectrum analyser: Hann window, FFT 1024 to 16384, logarithmic 20 Hz to 20 kHz axis in dBFS,
  adjustable range and fall rate, peak readout refined by parabolic interpolation, hover crosshair.
- Selectable source: real inputs, output monitors (what the computer plays), or a demo signal.
- Transparent window with an opacity slider; borderless by default; optional title bar and always-on-top.
- Follows the active Omarchy theme live; dark fallback palette elsewhere.
- Command line: `--demo`, `--alpha`, `--list`, `--probe`.
- `install.sh` installs the binary, icon and desktop entry into `~/.local`.
