# Privacy policy

This policy covers Scope Lab, the program in this repository, on Linux and Windows. Last changed: 2027-01-01.

**Scope Lab works entirely on your computer. It collects no data about you and sends nothing to the developer or
anyone else.** It has no accounts, no telemetry, no advertising, no crash reports and no update check.

## Sound

Scope Lab listens to the source you select: an audio input, such as a microphone or an instrument, or what the
computer plays. To draw the picture it keeps a short stretch of that sound in memory. Sound is only written to disk
while you are recording, from **Record** until **Stop**, until you switch the source or until you close the window.

## Files it saves

All of these stay on your computer:

- **Recordings and videos**, in `scope-lab` inside your videos folder. Their names contain the date, the time and the
  title you entered. The title and the logo are also visible in the videos.
- **Videos made from your own sound files** with `--render`, next to the sound file.
- **Settings of the visualizer**, such as colours and the paths of your logo and font, in
  `%APPDATA%\scope-lab\video.toml` on Windows and `~/.config/scope-lab/video.toml` on Linux.

Scope Lab does not delete finished recordings, videos or settings. They stay until you delete them yourself, also
after uninstalling the program.

## Other software

Videos are made by `ffmpeg`, a separate program that Scope Lab runs on your computer with your local files. Downloading
Scope Lab or `ffmpeg`, for example from GitHub or with winget, is covered by the privacy policies of those services.
If you share a recording or a video, the policy of the service you choose applies.

## Changes and questions

Changes to this policy appear in the [history of this file](https://github.com/tritondm/scope-lab/commits/main/PRIVACY.md).
Questions are welcome as an [issue](https://github.com/tritondm/scope-lab/issues). Issues are public, so please leave out
personal information.
