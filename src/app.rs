//! User interface: oscilloscope and spectrum analyser in one transparent window.

use crate::audio::{self, Capture, Demo, InputInfo, Ring, SharedRing, DEMO_RATE};
use crate::beat::Beat;
use crate::dsp::{band_level, trigger_start, Spectrum};
use crate::meter::{self, Meter};
use crate::record::{self, Job, Recorder, Render};
use crate::spectrogram::{self, Spectrogram};
use crate::style::{Settings, Style};
use crate::theme::{self, Palette};
use crate::visual::{Analysis, Picture};
use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, ViewportCommand,
};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

const FFT_SIZES: [usize; 5] = [1024, 2048, 4096, 8192, 16384];
/// Whether the window starts with a title bar. Windows users expect one, tiling desktops do without.
pub const TITLE_BAR: bool = cfg!(windows);
const F_MIN: f32 = 20.0;
/// Frames drawn as dots in the stereo picture (43 ms at 48 kHz).
const STEREO_DOTS: usize = 2048;

#[derive(Clone, PartialEq)]
enum Source {
    Demo,
    Input(String),
}

pub struct ScopeApp {
    inputs: Vec<InputInfo>,
    source: Source,
    capture: Option<Capture>,
    demo: Demo,
    ring: SharedRing,
    error: Option<String>,
    theme: Palette,
    theme_watch: theme::Watch,

    spectrum: Spectrum,
    spectrogram: Spectrogram,
    meter: Meter,
    beat: Beat,
    /// Doubles or halves the tempo shown: music fits both, and only the player knows which is meant.
    tempo_factor: f32,
    /// Position in the stream up to which the meter has read.
    meter_pos: u64,
    /// Seconds since the input last delivered anything.
    idle: f32,
    frames: Vec<[f32; 2]>,
    dots: Vec<[f32; 2]>,
    scratch: Vec<f32>,

    // Anzeige
    show_controls: bool,
    show_scope: bool,
    show_spectrum: bool,
    show_spectrogram: bool,
    show_stereo: bool,
    show_levels: bool,
    show_tempo: bool,
    bg_alpha: u8,
    always_on_top: bool,
    decorations: bool,

    // Oszi
    scope_len: usize,
    scope_gain: f32,
    trigger_on: bool,
    trigger_level: f32,
    freeze: bool,

    // Spektrum
    db_range: f32,
    fall_db: f32,
    f_max: f32,

    // Spectrogram
    heat_span: f32,
    heat_floor: f32,
    heat_ceiling: f32,

    // Visualizer and recording
    show_visual: bool,
    /// Preview the upright picture instead of the wide one.
    upright: bool,
    video: Settings,
    video_problem: Option<String>,
    /// Set by the button that asks for a logo file; the dialog opens in the same frame.
    choose_logo: bool,
    /// Delivers the chosen logo while the file dialog is open.
    logo_dialog: Option<mpsc::Receiver<Option<PathBuf>>>,
    analysis: Analysis,
    /// The picture of the preview with the style it was made for.
    picture: Option<(Picture, Style)>,
    picture_texture: Option<egui::TextureHandle>,
    recorder: Option<Recorder>,
    renders: Vec<Render>,
    /// Result of the last recording: a text, and the folder if there is one to open.
    notice: Option<(String, Option<PathBuf>)>,
}

impl ScopeApp {
    pub fn new(demo_only: bool, alpha: Option<u8>, ctx: egui::Context) -> Self {
        let palette = theme::load();
        palette.apply(&ctx);
        let inputs = audio::list_inputs();
        let ring: SharedRing = Arc::new(Mutex::new(Ring::new(DEMO_RATE)));
        let mut app = Self {
            inputs,
            source: Source::Demo,
            capture: None,
            demo: Demo::new(),
            theme: palette,
            theme_watch: theme::Watch::new(ctx),
            ring,
            error: None,
            spectrum: Spectrum::new(4096),
            spectrogram: Spectrogram::new(4096, 4.0),
            meter: Meter::default(),
            beat: Beat::new(DEMO_RATE as f32),
            tempo_factor: 1.0,
            meter_pos: 0,
            idle: 0.0,
            frames: Vec::new(),
            dots: Vec::new(),
            scratch: Vec::new(),
            show_controls: true,
            show_scope: true,
            show_spectrum: true,
            show_spectrogram: true,
            show_stereo: true,
            show_levels: true,
            show_tempo: true,
            bg_alpha: alpha.unwrap_or(140),
            always_on_top: false,
            decorations: TITLE_BAR,
            scope_len: 1024,
            scope_gain: 1.0,
            trigger_on: true,
            trigger_level: 0.0,
            freeze: false,
            db_range: 90.0,
            fall_db: 1.2,
            f_max: 20_000.0,
            heat_span: 4.0,
            heat_floor: -80.0,
            heat_ceiling: -10.0,
            show_visual: false,
            upright: false,
            video_problem: None,
            choose_logo: false,
            logo_dialog: None,
            video: Settings::load(),
            analysis: Analysis::new(DEMO_RATE as f32),
            picture: None,
            picture_texture: None,
            recorder: None,
            renders: Vec::new(),
            notice: None,
        };
        app.video_problem = app.video.problem();
        if !demo_only {
            // Switch to the first real input by default, if there is one.
            if let Some(first) = app.inputs.first().cloned() {
                app.select(Source::Input(first.id));
            }
        }
        app
    }

    fn select(&mut self, src: Source) {
        // The next source may have another sample rate: the recording ends here.
        self.stop_recording();
        self.capture = None;
        self.error = None;
        self.ring.lock().unwrap().pair = None;
        self.restart_views();
        match &src {
            Source::Demo => {
                self.ring.lock().unwrap().clear(DEMO_RATE);
            }
            Source::Input(id) => match audio::open_input(id, self.ring.clone()) {
                Ok(c) => self.capture = Some(c),
                Err(e) => {
                    self.error = Some(e);
                    self.ring.lock().unwrap().clear(DEMO_RATE);
                }
            },
        }
        self.source = src;
    }

    /// Drops what was measured so far, because a different signal follows.
    fn restart_views(&mut self) {
        self.spectrogram.reset();
        self.meter = Meter::default();
        self.beat = Beat::new(self.sample_rate());
        self.tempo_factor = 1.0;
        self.dots.clear();
        self.analysis = Analysis::new(self.sample_rate());
    }

    fn start_recording(&mut self) {
        self.notice = None;
        let started = record::new_path(&self.video.title)
            .ok_or("No home folder".to_string())
            .and_then(|path| Recorder::start(self.ring.clone(), path).map_err(|e| e.to_string()));
        match started {
            Ok(r) => self.recorder = Some(r),
            Err(e) => self.notice = Some((format!("Recording: {e}"), None)),
        }
    }

    /// Ends the recording, if there is one, and starts computing its videos.
    fn stop_recording(&mut self) {
        let Some(recorder) = self.recorder.take() else { return };
        match recorder.stop() {
            Ok(audio) => self.renders.push(Render::start(Job {
                audio,
                style: self.video.style(&self.theme),
                range: None,
                clip: (self.video.clip > 0).then_some(self.video.clip as f64),
            })),
            Err(e) => self.notice = Some((e, None)),
        }
    }

    /// Looks after recordings and videos in progress.
    fn check_recording(&mut self) {
        if self.recorder.as_ref().is_some_and(|r| r.failed()) {
            self.stop_recording();
        }
        while let Some(i) = self.renders.iter().position(|r| r.finished()) {
            let render = self.renders.remove(i);
            let folder = render.audio.parent().map(PathBuf::from);
            let text = match render.result() {
                Ok(_) => "Videos saved".to_string(),
                Err(e) => format!("Sound saved, but no video. {e}"),
            };
            self.notice = Some((text, folder));
        }
    }

    fn recording_status(&mut self, ui: &mut egui::Ui) {
        if let Some(r) = &self.recorder {
            let s = r.started.elapsed().as_secs();
            ui.colored_label(self.theme.red, format!("Recording {}:{:02}", s / 60, s % 60));
        }
        for r in &self.renders {
            ui.label(format!("Making videos {} %", r.percent()));
        }
        let mut close = false;
        if let Some((text, folder)) = &self.notice {
            ui.label(text);
            if let Some(folder) = folder
                && ui.button("Open folder").on_hover_text(folder.display().to_string()).clicked()
            {
                let opener = if cfg!(windows) { "explorer" } else { "xdg-open" };
                if let Ok(mut child) = std::process::Command::new(opener).arg(folder).spawn() {
                    std::thread::spawn(move || child.wait());
                }
            }
            close = ui.button("✖").on_hover_text("Hide this message").clicked();
        }
        if close {
            self.notice = None;
        }
    }

    /// Content of the video menu: how the visualizer looks and what gets saved.
    fn video_settings(&mut self, ui: &mut egui::Ui) {
        ui.set_min_width(360.0);
        let before = self.video.clone();
        egui::Grid::new("video").num_columns(2).spacing([14.0, 6.0]).show(ui, |ui| {
            row(ui, "Preview", "Which of the two videos the window shows. Both are always made.", |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.upright, false, "16:9");
                    ui.selectable_value(&mut self.upright, true, "9:16");
                })
                .response
            });
            row(ui, "9:16 length", "The upright video can hold only the loudest part of the recording, for example for a Short or a Reel.", |ui| {
                ui.horizontal(|ui| {
                    for (seconds, label) in [(0, "Everything"), (60, "60 s"), (30, "30 s"), (15, "15 s")] {
                        ui.selectable_value(&mut self.video.clip, seconds, label);
                    }
                })
                .response
            });
            let v = &mut self.video;
            row(ui, "Title", "Shown in the picture and used in the file names.", |ui| text_field(ui, "none", &mut v.title, FIELD));
            row(ui, "Logo", "A PNG picture, best with a transparent background. Empty: the kraXon logo. Write none to show no logo.", |ui| {
                ui.horizontal(|ui| {
                    let button = 80.0;
                    let field = text_field(ui, "kraXon", &mut v.logo, FIELD - button - ui.spacing().item_spacing.x);
                    let browse = egui::Button::new("Browse…")
                        .min_size(egui::vec2(button, 0.0))
                        // Menus draw their buttons without a frame.
                        .stroke(ui.visuals().window_stroke);
                    if ui.add_enabled(self.logo_dialog.is_none(), browse).clicked() {
                        self.choose_logo = true;
                    }
                    field
                })
                .response
            });
            // The field is too narrow for most paths, so the file name gets a line of its own.
            let (name, path) = v.logo_in_use();
            row(ui, "", &path, |ui| {
                ui.scope(|ui| {
                    ui.set_max_width(FIELD);
                    ui.add(egui::Label::new(egui::RichText::new(name).weak()).truncate().show_tooltip_when_elided(false))
                })
                .inner
            });
            for (label, tip, hint, field) in [
                ("Font", "Path of a .ttf or .otf file for the title.", "built in", &mut v.font),
                ("Background", "Colour behind everything, for example #0D1B21. Empty: from the theme.", "from the theme", &mut v.background),
                ("Lines", "Colour of the disc and the inner part of the bars. Empty: from the theme.", "from the theme", &mut v.line),
                ("Accent", "Colour of the kick, the waveform and the title. Empty: from the theme.", "from the theme", &mut v.accent),
            ] {
                row(ui, label, tip, |ui| text_field(ui, hint, field, FIELD));
            }
        });
        if self.video != before {
            self.video_changed();
        }
        if let Some(problem) = &self.video_problem {
            ui.colored_label(self.theme.red, problem);
        }
    }

    /// Checks and remembers the video settings.
    fn video_changed(&mut self) {
        self.video_problem = self.video.problem();
        if let Err(e) = self.video.save() {
            self.video_problem = Some(format!("Could not save the settings: {e}"));
        }
    }

    /// Opens the system's file dialog when asked to, and takes over the logo chosen in it.
    /// The dialog waits in a thread of its own, so the views and a recording go on.
    fn update_logo_dialog(&mut self, frame: &eframe::Frame) {
        if std::mem::take(&mut self.choose_logo) && self.logo_dialog.is_none() {
            let mut dialog = rfd::FileDialog::new()
                .set_title("Choose a logo")
                .add_filter("PNG picture", &["png"])
                .set_parent(frame);
            if let Some(folder) = self.video.logo_folder() {
                dialog = dialog.set_directory(folder);
            }
            let (send, receive) = mpsc::channel();
            std::thread::spawn(move || send.send(dialog.pick_file()));
            self.logo_dialog = Some(receive);
        }
        let Some(dialog) = &self.logo_dialog else { return };
        match dialog.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Ok(Some(path)) => {
                self.video.logo = path.display().to_string();
                self.video_changed();
            }
            Ok(None) | Err(mpsc::TryRecvError::Disconnected) => {}
        }
        self.logo_dialog = None;
    }

    fn draw_visual(&mut self, painter: &egui::Painter, area: Rect) {
        let ratio = if self.upright { 9.0 / 16.0 } else { 16.0 / 9.0 };
        let width = area.width().min(area.height() * ratio);
        let rect = Rect::from_center_size(area.center(), egui::vec2(width, width / ratio));
        // Sharp on the screen, but never larger than the video.
        let zoom = painter.ctx().pixels_per_point().min(1080.0 / rect.width().min(rect.height()).max(1.0));
        let size = [(rect.width() * zoom) as usize, (rect.height() * zoom) as usize];
        if size[0].min(size[1]) < 40 {
            return;
        }
        let style = self.video.style(&self.theme);
        if !self.picture.as_ref().is_some_and(|(p, s)| [p.width, p.height] == size && *s == style) {
            self.picture = Some((Picture::new(size[0], size[1], &style), style));
        }
        let Some((picture, _)) = &mut self.picture else { return };
        picture.draw(&self.analysis);
        let image = egui::ColorImage::from_rgb(size, &picture.rgb);
        let options = egui::TextureOptions::LINEAR;
        let texture = self.picture_texture.get_or_insert_with(|| painter.ctx().load_texture("visual", image.clone(), options));
        texture.set(image, options);
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        painter.image(texture.id(), rect, uv, Color32::WHITE);
    }

    /// Choice of the channel pair, for devices with more than two channels.
    fn channel_choice(&mut self, ui: &mut egui::Ui) {
        let Some(channels) = self.capture.as_ref().map(|c| c.channels as usize).filter(|c| *c > 2) else { return };
        let label = |pair: Option<usize>| match pair {
            None => "All channels".to_string(),
            Some(p) if 2 * p + 2 > channels => format!("Channel {}", 2 * p + 1),
            Some(p) => format!("Channels {}+{}", 2 * p + 1, 2 * p + 2),
        };
        let current = self.ring.lock().unwrap().pair;
        let mut pair = current;
        egui::ComboBox::from_id_salt("channels")
            .width(120.0)
            .selected_text(label(current))
            .show_ui(ui, |ui| {
                for p in std::iter::once(None).chain((0..channels.div_ceil(2)).map(Some)) {
                    ui.selectable_value(&mut pair, p, label(p));
                }
            })
            .response
            .on_hover_text(
                "Channels to analyse, as left and right. \"All channels\" averages the odd \
                 numbers to the left and the even numbers to the right.",
            );
        if pair != current {
            self.ring.lock().unwrap().pair = pair;
            self.restart_views();
        }
    }

    fn source_label(&self) -> String {
        match &self.source {
            Source::Demo => "Demo signal".to_string(),
            Source::Input(id) => self
                .inputs
                .iter()
                .find(|i| &i.id == id)
                .map(|i| i.label.clone())
                .unwrap_or_else(|| id.clone()),
        }
    }

    fn sample_rate(&self) -> f32 {
        self.ring.lock().unwrap().sample_rate as f32
    }

    /// The bar at the top: source, freeze and the settings menu.
    fn controls(&mut self, ui: &mut egui::Ui) {
        let mut chosen: Option<Source> = None;
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("source")
                .width(240.0)
                .selected_text(self.source_label())
                .show_ui(ui, |ui| {
                    if ui.selectable_label(self.source == Source::Demo, "Demo signal").clicked() {
                        chosen = Some(Source::Demo);
                    }
                    for inp in &self.inputs {
                        let sel = self.source == Source::Input(inp.id.clone());
                        if ui.selectable_label(sel, &inp.label).clicked() {
                            chosen = Some(Source::Input(inp.id.clone()));
                        }
                    }
                })
                .response
                .on_hover_text(
                    "Audio source to analyse. \"Input\" is a microphone or line in, \
                     \"Monitor\" is what the computer is playing.",
                );
            self.channel_choice(ui);
            if ui.button("🔄").on_hover_text("Rescan audio devices").clicked() {
                self.inputs = audio::list_inputs();
            }
            ui.toggle_value(&mut self.freeze, "⏸ Freeze")
                .on_hover_text("Stop all views to look at the current picture. Click again to continue.");
            let settings = ui.button("⚙ Settings").on_hover_text("Display, scope, spectrum and spectrogram settings");
            egui::Popup::menu(&settings)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| self.settings(ui));
            ui.separator();
            ui.toggle_value(&mut self.show_visual, "Visualizer")
                .on_hover_text("Show the picture of the video instead of the measuring views.");
            let video = ui.button("🎬 Video").on_hover_text("Title, logo, colours and length of the videos");
            egui::Popup::menu(&video)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| self.video_settings(ui));
            if self.recorder.is_some() {
                if ui.button("⏹ Stop").on_hover_text("End the recording and make the videos").clicked() {
                    self.stop_recording();
                }
            } else if ui
                .button("⏺ Record")
                .on_hover_text("Record the sound. After Stop it becomes two videos, 16:9 and 9:16, in the folder Videos/scope-lab.")
                .clicked()
            {
                self.start_recording();
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.recorder.is_none()
                    && self.renders.is_empty()
                    && self.notice.is_none()
                    && let Some(c) = &self.capture
                {
                    ui.weak(format!("{} Hz · {} ch · {}", c.sample_rate, c.channels, c.format));
                }
            });
        });
        if self.recorder.is_some() || !self.renders.is_empty() || self.notice.is_some() {
            ui.horizontal(|ui| self.recording_status(ui));
        }
        if let Some(err) = &self.error {
            ui.colored_label(self.theme.red, err);
        }
        if let Some(s) = chosen {
            self.select(s);
        }
    }

    /// Content of the settings menu, grouped by view.
    fn settings(&mut self, ui: &mut egui::Ui) {
        ui.set_min_width(340.0);
        ui.spacing_mut().slider_width = 170.0;
        let ctx = ui.ctx().clone();

        // One grid for all groups, so the controls line up.
        egui::Grid::new("settings").num_columns(2).spacing([14.0, 6.0]).show(ui, |ui| {
            section(ui, "Display");
            row(ui, "Background", "Opacity of the window background. 0 % is fully transparent, the desktop shows through.", |ui| {
                ui.add(
                    egui::Slider::new(&mut self.bg_alpha, 0..=255)
                        .custom_formatter(|v, _| format!("{:.0} %", v / 2.55))
                        .custom_parser(|s| s.trim_end_matches('%').trim().parse::<f64>().ok().map(|v| v * 2.55)),
                )
            });
            row(ui, "Views", "Which views are shown. Scope, spectrum and spectrogram are stacked, stereo and levels sit on the right.", |ui| {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.show_scope, "Scope")
                        .on_hover_text("Oscilloscope: the waveform over time.");
                    ui.checkbox(&mut self.show_spectrum, "Spectrum")
                        .on_hover_text("Spectrum analyser: the level per frequency.");
                    ui.checkbox(&mut self.show_spectrogram, "Spectrogram")
                        .on_hover_text("Heat map: how the spectrum changes over time.");
                })
                .response
            });
            row(ui, "", "Stereo and levels sit on the right and need a stereo signal to tell left from right. Tempo sits at the top.", |ui| {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.show_stereo, "Stereo")
                        .on_hover_text("Stereo picture and phase correlation: how wide the sound is and whether it survives in mono.");
                    ui.checkbox(&mut self.show_levels, "Levels")
                        .on_hover_text("Peak and RMS level of left and right. Click the meter to clear the clip lights.");
                    ui.checkbox(&mut self.show_tempo, "Tempo")
                        .on_hover_text("Beats per minute of the music, and pads that light up with every hit in the lows, mids and highs.");
                })
                .response
            });
            row(ui, "Window", "Window behaviour.", |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .checkbox(&mut self.decorations, "Title bar")
                        .on_hover_text("Show a title bar. Without it, drag the window by the graph area.")
                        .changed()
                    {
                        ctx.send_viewport_cmd(ViewportCommand::Decorations(self.decorations));
                    }
                    if ui
                        .checkbox(&mut self.always_on_top, "Always on top")
                        .on_hover_text("Keep the window above other windows. Not every Wayland compositor honours this.")
                        .changed()
                    {
                        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(if self.always_on_top {
                            egui::WindowLevel::AlwaysOnTop
                        } else {
                            egui::WindowLevel::Normal
                        }));
                    }
                })
                .response
            });

            section(ui, "Scope");
            row(ui, "Length", "Samples shown in the scope. More samples show a longer stretch of time; the scope header shows it in ms.", |ui| {
                ui.add(egui::Slider::new(&mut self.scope_len, 128..=4096).logarithmic(true))
            });
            row(ui, "Gain", "Vertical magnification of the waveform, to see quiet signals.", |ui| {
                ui.add(egui::Slider::new(&mut self.scope_gain, 0.25..=16.0).logarithmic(true).prefix("×"))
            });
            row(ui, "Trigger", "Holds a periodic waveform still: each picture starts where the signal rises through the level. Off: the waveform runs freely.", |ui| {
                ui.checkbox(&mut self.trigger_on, "On")
            });
            row(ui, "Level", "Signal value at which the trigger fires, from −1 to 1. Only used when the trigger is on.", |ui| {
                ui.add_enabled(self.trigger_on, egui::Slider::new(&mut self.trigger_level, -1.0..=1.0))
            });

            section(ui, "Spectrum");
            let mut size = self.spectrum.size();
            row(ui, "FFT size", "Samples per analysis. Larger sizes resolve frequencies more finely (Hz per bin), but react more slowly. Also used by the spectrogram.", |ui| {
                ui.horizontal(|ui| {
                    for s in FFT_SIZES {
                        let label = if s >= 1024 { format!("{}k", s / 1024) } else { s.to_string() };
                        ui.selectable_value(&mut size, s, label)
                            .on_hover_text(format!("{s} samples"));
                    }
                })
                .response
            });
            if size != self.spectrum.size() {
                self.spectrum = Spectrum::new(size);
            }
            row(ui, "Range", "How far below 0 dB the spectrum reaches. A larger range shows quieter components.", |ui| {
                ui.add(egui::Slider::new(&mut self.db_range, 40.0..=120.0).suffix(" dB"))
            });
            row(ui, "Fall", "How many dB a peak may sink per frame. 0 holds the peaks, higher values make the display livelier.", |ui| {
                ui.add(egui::Slider::new(&mut self.fall_db, 0.0..=6.0).suffix(" dB"))
            });

            section(ui, "Spectrogram");
            row(ui, "Time", "How many seconds of history are shown. Changing it starts a new picture.", |ui| {
                ui.add(egui::Slider::new(&mut self.heat_span, 2.0..=30.0).step_by(1.0).suffix(" s"))
            });
            row(ui, "Floor", "Levels below this stay dark. Lower it to see quieter components, raise it to hide noise.", |ui| {
                ui.add(egui::Slider::new(&mut self.heat_floor, -120.0..=-50.0).step_by(1.0).suffix(" dB"))
            });
            row(ui, "Ceiling", "Level with the hottest colour. Lower it for quiet signals.", |ui| {
                ui.add(egui::Slider::new(&mut self.heat_ceiling, -40.0..=0.0).step_by(1.0).suffix(" dB"))
            });
        });

        ui.separator();
        ui.weak("H hides the bar · Esc closes this menu");
    }

    /// Some systems send nothing at all while an output is silent (Windows does). Without
    /// this the last sound would stay on screen.
    fn fill_silence(&mut self, dt: f32) {
        if self.capture.is_none() {
            return;
        }
        let mut ring = self.ring.lock().unwrap();
        self.idle = if ring.total() == self.meter_pos { self.idle + dt } else { 0.0 };
        if self.idle > 0.3 {
            for _ in 0..(dt * ring.sample_rate as f32) as usize {
                ring.push_frame([0.0; 2]);
            }
        }
    }

    fn update_data(&mut self, dt: f32) {
        if self.source == Source::Demo && !self.freeze {
            // The demo signal only runs when no real source is active.
            {
                let mut r = self.ring.lock().unwrap();
                if r.sample_rate != DEMO_RATE {
                    r.clear(DEMO_RATE);
                }
            }
            self.demo.advance(dt, &self.ring);
        }
        if self.freeze {
            return;
        }
        self.fill_silence(dt);
        let need = self.spectrum.size().max(self.scope_len * 3);
        self.ring.lock().unwrap().latest(need, &mut self.scratch);
        self.spectrum.process(&self.scratch, self.fall_db);
        {
            let ring = self.ring.lock().unwrap();
            let total = ring.total();
            if total < self.meter_pos {
                self.meter_pos = 0; // the ring was cleared
            }
            let missed = (total - self.meter_pos) as usize;
            ring.latest_frames(missed, &mut self.frames);
            if self.frames.len() < missed {
                self.beat.skip();
            }
            self.meter_pos = total;
            ring.latest_frames(STEREO_DOTS, &mut self.dots);
        }
        self.meter.process(&self.frames, self.sample_rate());
        if self.beat.rate() != self.sample_rate() {
            self.beat = Beat::new(self.sample_rate());
        }
        self.beat.process(&self.frames);
        if self.show_visual {
            if self.analysis.rate() != self.sample_rate() {
                self.analysis = Analysis::new(self.sample_rate());
            }
            self.analysis.advance(&self.frames);
        }
        if self.show_spectrogram {
            self.spectrogram.update(&self.ring, self.spectrum.size(), self.heat_span);
        }
    }

    // ---------------------------------------------------------------- Zeichnen

    fn draw_scope(&mut self, painter: &egui::Painter, rect: Rect) {
        let line = self.theme.accent;
        let grid = self.theme.fg(28);
        painter.rect_stroke(rect, 0.0, Stroke::new(1.0, grid), egui::StrokeKind::Inside);
        for i in 1..4 {
            let y = rect.top() + rect.height() * i as f32 / 4.0;
            painter.line_segment(
                [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
                Stroke::new(1.0, grid),
            );
        }
        for i in 1..8 {
            let x = rect.left() + rect.width() * i as f32 / 8.0;
            painter.line_segment(
                [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                Stroke::new(1.0, grid),
            );
        }
        let sr = self.sample_rate();
        let len = self.scope_len;
        let samples = &self.scratch;
        if samples.len() < len + 2 {
            return;
        }
        // Platz hinter dem Triggerpunkt lassen: Suche in den vorderen zwei Dritteln.
        let search = &samples[samples.len().saturating_sub(len * 3)..];
        let start = if self.trigger_on {
            trigger_start(search, len, self.trigger_level, 0.02)
        } else {
            search.len() - len
        };
        let view = &search[start..(start + len).min(search.len())];
        let n = view.len().max(2);
        let mid = rect.center().y;
        let half = rect.height() / 2.0 * 0.92;
        let pts: Vec<Pos2> = view
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let x = rect.left() + rect.width() * i as f32 / (n - 1) as f32;
                let y = mid - (s * self.scope_gain).clamp(-1.0, 1.0) * half;
                Pos2::new(x, y)
            })
            .collect();
        painter.add(Shape::line(pts, Stroke::new(1.6, line)));

        let ms = len as f32 / sr * 1000.0;
        painter.text(
            rect.left_top() + egui::vec2(6.0, 4.0),
            Align2::LEFT_TOP,
            format!("Scope · {ms:.1} ms window · gain ×{:.2}", self.scope_gain),
            FontId::monospace(11.0),
            self.theme.fg(150),
        );
    }

    fn draw_spectrum(&self, painter: &egui::Painter, rect: Rect, hover: Option<Pos2>) {
        let sr = self.sample_rate();
        let f_max = self.f_max.min(sr / 2.0);
        let grid = self.theme.fg(28);
        let text = self.theme.fg(130);
        painter.rect_stroke(rect, 0.0, Stroke::new(1.0, grid), egui::StrokeKind::Inside);

        let x_of = |f: f32| rect.left() + rect.width() * (f / F_MIN).ln() / (f_max / F_MIN).ln();
        let f_of = |x: f32| F_MIN * (f_max / F_MIN).powf((x - rect.left()) / rect.width());
        let y_of = |db: f32| rect.bottom() - rect.height() * ((db + self.db_range) / self.db_range).clamp(0.0, 1.0);

        // Frequenzraster
        for f in [
            30.0, 40.0, 50.0, 60.0, 80.0, 100.0, 200.0, 300.0, 400.0, 500.0, 600.0, 800.0, 1000.0,
            2000.0, 3000.0, 4000.0, 5000.0, 6000.0, 8000.0, 10_000.0, 20_000.0,
        ] {
            if f > f_max {
                continue;
            }
            let x = x_of(f);
            let major = matches!(f as u32, 100 | 1000 | 10_000 | 20_000);
            painter.line_segment(
                [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                Stroke::new(1.0, if major { self.theme.fg(50) } else { grid }),
            );
            if major {
                let label = if f >= 1000.0 { format!("{} kHz", f / 1000.0) } else { format!("{f} Hz") };
                // The last label sits on the right edge: put it left of the line.
                let (lx, anchor) = if x > rect.right() - 60.0 {
                    (x - 3.0, Align2::RIGHT_BOTTOM)
                } else {
                    (x + 3.0, Align2::LEFT_BOTTOM)
                };
                painter.text(
                    Pos2::new(lx, rect.bottom() - 3.0),
                    anchor,
                    label,
                    FontId::monospace(10.0),
                    text,
                );
            }
        }
        // dB-Raster
        let step = if self.db_range > 80.0 { 20.0 } else { 10.0 };
        let mut db = 0.0;
        while db > -self.db_range {
            let y = y_of(db);
            painter.line_segment(
                [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
                Stroke::new(1.0, grid),
            );
            let (anchor, dy) = if db == 0.0 { (Align2::LEFT_TOP, 16.0) } else { (Align2::LEFT_BOTTOM, -2.0) };
            painter.text(
                Pos2::new(rect.left() + 4.0, y + dy),
                anchor,
                format!("{db:.0} dB"),
                FontId::monospace(10.0),
                text,
            );
            db -= step;
        }

        // Curve: per pixel column, the loudest bin in its frequency band.
        let bins = &self.spectrum.db;
        let df = sr / self.spectrum.size() as f32;
        let width = rect.width().floor().max(2.0) as usize;
        let fill = { let c = self.theme.secondary; Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 70) };
        let top = self.theme.secondary;
        let mut top_pts = Vec::with_capacity(width);
        for col in 0..width {
            let x0 = rect.left() + col as f32;
            let (f0, f1) = (f_of(x0), f_of(x0 + 1.0));
            let db = band_level(bins, f0 / df, f1 / df);
            let y = y_of(db);
            if y < rect.bottom() - 0.5 {
                painter.line_segment(
                    [Pos2::new(x0 + 0.5, rect.bottom()), Pos2::new(x0 + 0.5, y)],
                    Stroke::new(1.0, fill),
                );
            }
            top_pts.push(Pos2::new(x0 + 0.5, y));
        }
        painter.add(Shape::line(top_pts, Stroke::new(1.5, top)));

        // Spitzenwert
        let (pf, pdb) = self.spectrum.peak(sr);
        painter.text(
            rect.right_top() + egui::vec2(-6.0, 4.0),
            Align2::RIGHT_TOP,
            format!("Peak {pf:.1} Hz · {pdb:.1} dB"),
            FontId::monospace(11.0),
            self.theme.fg(170),
        );
        painter.text(
            rect.left_top() + egui::vec2(6.0, 4.0),
            Align2::LEFT_TOP,
            format!("Spectrum · FFT {} · {:.1} Hz per bin", self.spectrum.size(), df),
            FontId::monospace(11.0),
            self.theme.fg(150),
        );

        // Crosshair under the mouse
        if let Some(p) = hover {
            if rect.contains(p) {
                let f = f_of(p.x);
                let d = -self.db_range * (p.y - rect.top()) / rect.height();
                painter.line_segment(
                    [Pos2::new(p.x, rect.top()), Pos2::new(p.x, rect.bottom())],
                    Stroke::new(1.0, self.theme.fg(70)),
                );
                painter.text(
                    p + egui::vec2(8.0, -8.0),
                    Align2::LEFT_BOTTOM,
                    format!("{f:.0} Hz · {d:.0} dB"),
                    FontId::monospace(11.0),
                    self.theme.foreground,
                );
            }
        }
    }

    fn draw_spectrogram(&mut self, painter: &egui::Painter, rect: Rect, hover: Option<Pos2>) {
        let f_max = Spectrogram::f_max(self.sample_rate());
        let grid = self.theme.fg(28);
        let text = self.theme.fg(150);
        let font = FontId::monospace(10.0);
        // Header above, frequency axis on the right, time axis below: nothing covers the picture.
        let plot = Rect::from_min_max(rect.min + egui::vec2(0.0, 20.0), rect.max - egui::vec2(46.0, 16.0));
        if plot.width() < 20.0 || plot.height() < 20.0 {
            return;
        }
        // Heat colours need a dark ground, also with a light theme.
        painter.rect_filled(plot, 0.0, Color32::from_black_alpha(self.bg_alpha));
        self.spectrogram.paint(painter, plot, self.heat_floor, self.heat_ceiling);
        painter.rect_stroke(plot, 0.0, Stroke::new(1.0, grid), egui::StrokeKind::Outside);

        let ratio = f_max / spectrogram::F_MIN;
        let mut last_y = f32::INFINITY;
        for f in [
            50.0, 100.0, 200.0, 300.0, 500.0, 700.0, 1000.0, 1500.0, 2000.0, 3000.0, 4000.0, 5000.0, 7000.0,
            10_000.0, 15_000.0, 20_000.0,
        ] {
            let y = plot.bottom() - plot.height() * (f / spectrogram::F_MIN).ln() / ratio.ln();
            if f > f_max || last_y - y < 12.0 {
                continue;
            }
            last_y = y;
            painter.line_segment([Pos2::new(plot.right(), y), Pos2::new(plot.right() + 4.0, y)], Stroke::new(1.0, text));
            let label = if f >= 1000.0 { format!("{}k", f / 1000.0) } else { format!("{f}") };
            painter.text(Pos2::new(plot.right() + 7.0, y), Align2::LEFT_CENTER, label, font.clone(), text);
        }

        let step = [0.5, 1.0, 2.0, 5.0]
            .into_iter()
            .find(|s| plot.width() * s / self.heat_span >= 60.0)
            .unwrap_or(10.0);
        let mut ago = 0.0;
        while ago < self.heat_span {
            let x = plot.right() - plot.width() * ago / self.heat_span;
            painter.line_segment([Pos2::new(x, plot.bottom()), Pos2::new(x, plot.bottom() + 3.0)], Stroke::new(1.0, text));
            let label = if ago == 0.0 { "now".to_string() } else { format!("-{ago} s") };
            painter.text(Pos2::new(x, plot.bottom() + 4.0), Align2::CENTER_TOP, label, font.clone(), text);
            ago += step;
        }

        painter.text(
            rect.left_top() + egui::vec2(6.0, 4.0),
            Align2::LEFT_TOP,
            format!("Spectrogram · {:.0} s · FFT {}", self.heat_span, self.spectrum.size()),
            FontId::monospace(11.0),
            text,
        );
        // Colour key
        let key = Rect::from_min_size(Pos2::new(plot.right() - 160.0, rect.top() + 6.0), egui::vec2(120.0, 8.0));
        if key.left() > rect.left() + 260.0 {
            for i in 0..120 {
                let x = key.left() + i as f32;
                painter.rect_filled(
                    Rect::from_min_size(Pos2::new(x, key.top()), egui::vec2(1.0, key.height())),
                    0.0,
                    spectrogram::heat(i as f32 / 119.0),
                );
            }
            let (l, r) = (key.left_center() - egui::vec2(5.0, 0.0), key.right_center() + egui::vec2(5.0, 0.0));
            painter.text(l, Align2::RIGHT_CENTER, format!("{:.0}", self.heat_floor), font.clone(), text);
            painter.text(r, Align2::LEFT_CENTER, format!("{:.0} dB", self.heat_ceiling), font, text);
        }

        if let Some(p) = hover.filter(|p| plot.contains(*p)) {
            let (x, y) = ((p.x - plot.left()) / plot.width(), (plot.bottom() - p.y) / plot.height());
            let line = Stroke::new(1.0, Color32::from_white_alpha(70));
            painter.line_segment([Pos2::new(p.x, plot.top()), Pos2::new(p.x, plot.bottom())], line);
            painter.line_segment([Pos2::new(plot.left(), p.y), Pos2::new(plot.right(), p.y)], line);
            let label = format!(
                "{:.0} Hz · {:.0} dB · -{:.2} s",
                spectrogram::F_MIN * ratio.powf(y),
                self.spectrogram.level_at(x, y),
                (1.0 - x) * self.heat_span
            );
            let dx = if x > 0.7 { -8.0 } else { 8.0 };
            let dy = if y > 0.85 { 8.0 } else { -8.0 };
            let anchor = match (x > 0.7, y > 0.85) {
                (false, false) => Align2::LEFT_BOTTOM,
                (false, true) => Align2::LEFT_TOP,
                (true, false) => Align2::RIGHT_BOTTOM,
                (true, true) => Align2::RIGHT_TOP,
            };
            let galley = painter.layout_no_wrap(label, FontId::monospace(11.0), Color32::WHITE);
            let at = anchor.anchor_size(p + egui::vec2(dx, dy), galley.size());
            painter.rect_filled(at.expand(3.0), 3.0, Color32::from_black_alpha(190));
            painter.galley(at.min, galley, Color32::WHITE);
        }
    }

    fn draw_stereo(&self, painter: &egui::Painter, rect: Rect) {
        let grid = self.theme.fg(28);
        let text = self.theme.fg(150);
        let small = FontId::monospace(10.0);
        painter.rect_stroke(rect, 0.0, Stroke::new(1.0, grid), egui::StrokeKind::Inside);
        painter.text(rect.left_top() + egui::vec2(6.0, 4.0), Align2::LEFT_TOP, "Stereo", FontId::monospace(11.0), text);

        // Diamond with full-scale left and right on its upper edges, correlation bar below.
        let area = Rect::from_min_max(rect.min + egui::vec2(8.0, 20.0), rect.max - egui::vec2(8.0, 42.0));
        let half = area.width().min(area.height()) / 2.0;
        if half < 10.0 {
            return;
        }
        let c = area.center();
        let at = |x: f32, y: f32| c + egui::vec2(x, -y) * half;
        let corners = [at(0.0, 1.0), at(1.0, 0.0), at(0.0, -1.0), at(-1.0, 0.0)];
        painter.add(Shape::closed_line(corners.to_vec(), Stroke::new(1.0, self.theme.fg(50))));
        painter.line_segment([corners[0], corners[2]], Stroke::new(1.0, grid));
        painter.line_segment([corners[1], corners[3]], Stroke::new(1.0, grid));
        for (x, label) in [(-0.62, "L"), (0.62, "R")] {
            painter.text(at(x, 0.62), Align2::CENTER_CENTER, label, small.clone(), text);
        }
        let zoom = self.meter.zoom();
        let color = self.theme.accent;
        let mut mesh = egui::Mesh::default();
        for (i, frame) in self.dots.iter().enumerate() {
            let (x, y) = meter::stereo_point(*frame);
            // Older dots fade out.
            let alpha = 30 + 190 * i / STEREO_DOTS;
            mesh.add_colored_rect(
                Rect::from_center_size(at(x * zoom, y * zoom), egui::Vec2::splat(1.6)),
                Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha as u8),
            );
        }
        painter.with_clip_rect(area).add(mesh);

        let bar = Rect::from_min_max(
            Pos2::new(rect.left() + 10.0, rect.bottom() - 22.0),
            Pos2::new(rect.right() - 10.0, rect.bottom() - 16.0),
        );
        painter.rect_filled(bar, 0.0, grid);
        let corr = self.meter.correlation();
        if let Some(v) = corr {
            let x = bar.center().x + v * bar.width() / 2.0;
            let color = if v < 0.0 { self.theme.red } else { self.theme.secondary };
            painter.rect_filled(Rect::from_two_pos(Pos2::new(bar.center().x, bar.top()), Pos2::new(x, bar.bottom())), 0.0, color);
        }
        let label = corr.map_or("Correlation –".to_string(), |v| format!("Correlation {v:+.2}"));
        painter.text(Pos2::new(bar.center().x, bar.top() - 3.0), Align2::CENTER_BOTTOM, label, small.clone(), text);
        for (x, anchor, label) in
            [(bar.left(), Align2::LEFT_TOP, "-1"), (bar.center().x, Align2::CENTER_TOP, "0"), (bar.right(), Align2::RIGHT_TOP, "+1")]
        {
            painter.text(Pos2::new(x, bar.bottom() + 1.0), anchor, label, small.clone(), text);
        }
    }

    fn draw_levels(&self, painter: &egui::Painter, rect: Rect) {
        let grid = self.theme.fg(28);
        let text = self.theme.fg(150);
        let small = FontId::monospace(10.0);
        painter.rect_stroke(rect, 0.0, Stroke::new(1.0, grid), egui::StrokeKind::Inside);
        painter.text(rect.left_top() + egui::vec2(6.0, 4.0), Align2::LEFT_TOP, "Levels · dBFS", FontId::monospace(11.0), text);

        let area = Rect::from_min_max(rect.min + egui::vec2(32.0, 30.0), rect.max - egui::vec2(8.0, 48.0));
        if area.height() < 30.0 || area.width() < 30.0 {
            return;
        }
        let y_of = |db: f32| area.bottom() - area.height() * (1.0 - db / meter::DB_MIN).clamp(0.0, 1.0);
        for db in [0.0, -6.0, -12.0, -18.0, -24.0, -36.0, -48.0, -60.0] {
            let y = y_of(db);
            painter.line_segment([Pos2::new(area.left(), y), Pos2::new(area.right(), y)], Stroke::new(1.0, grid));
            painter.text(Pos2::new(area.left() - 4.0, y), Align2::RIGHT_CENTER, format!("{db:.0}"), small.clone(), text);
        }
        let gap = 8.0;
        let width = ((area.width() - gap) / 2.0).min(60.0);
        let left = area.center().x - width - gap / 2.0;
        let c = self.theme.secondary;
        let number = |db: f32| if db < -99.0 { "-inf".to_string() } else { format!("{db:.1}") };
        for (i, (ch, name)) in self.meter.channels.iter().zip(["L", "R"]).enumerate() {
            let x = left + i as f32 * (width + gap);
            let column = |top: f32, bottom: f32| Rect::from_min_max(Pos2::new(x, top), Pos2::new(x + width, bottom));
            painter.rect_filled(column(area.top(), area.bottom()), 0.0, self.theme.fg(14));
            // Peak pale, RMS solid, hold as a line.
            painter.rect_filled(
                column(y_of(ch.peak_db()), area.bottom()),
                0.0,
                Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 90),
            );
            painter.rect_filled(column(y_of(ch.rms_db()), area.bottom()), 0.0, c);
            if ch.hold_db() > meter::DB_MIN {
                let y = y_of(ch.hold_db());
                let color = if ch.hold_db() > -1.0 { self.theme.red } else { self.theme.foreground };
                painter.line_segment([Pos2::new(x, y), Pos2::new(x + width, y)], Stroke::new(2.0, color));
            }
            let clip = column(area.top() - 8.0, area.top() - 3.0);
            painter.rect_filled(clip, 0.0, if ch.clipped { self.theme.red } else { self.theme.fg(28) });
            let mid = x + width / 2.0;
            for (row, label) in [name.to_string(), number(ch.hold_db()), number(ch.rms_db())].into_iter().enumerate() {
                let y = area.bottom() + 6.0 + 13.0 * row as f32;
                painter.text(Pos2::new(mid, y), Align2::CENTER_TOP, label, small.clone(), text);
            }
        }
        for (row, label) in [(1, "Peak"), (2, "RMS")] {
            let y = area.bottom() + 6.0 + 13.0 * row as f32;
            painter.text(Pos2::new(rect.left() + 5.0, y), Align2::LEFT_TOP, label, small.clone(), text);
        }
    }
}

impl ScopeApp {
    /// The tempo as a digital display, and a pad each for lows, mids and highs.
    fn draw_tempo(&mut self, ui: &mut egui::Ui, painter: &egui::Painter, rect: Rect) {
        let text = self.theme.fg(150);
        painter.rect_stroke(rect, 0.0, Stroke::new(1.0, self.theme.fg(28)), egui::StrokeKind::Inside);
        painter.text(rect.left_top() + egui::vec2(6.0, 4.0), Align2::LEFT_TOP, "Tempo · BPM", FontId::monospace(11.0), text);

        // Digits on the left, the buttons next to them, the pads in what is left.
        let area = Rect::from_min_max(rect.min + egui::vec2(10.0, 21.0), rect.max - egui::vec2(8.0, 8.0));
        let height = area.height().min(area.width() * 0.16);
        if height < 12.0 {
            return;
        }
        // Bright while the beat is heard, pale when it is only remembered.
        let lit = if self.beat.live() { self.theme.accent } else { self.theme.fg(110) };
        let label = match self.beat.bpm() {
            Some(bpm) => format!("{:5.1}", bpm * self.tempo_factor),
            None => "---.-".to_string(),
        };
        let digits = Pos2::new(area.left(), area.center().y - height / 2.0);
        let end = seven_segments(painter, digits, height, &label, lit, self.theme.fg(16));

        let button = egui::vec2(30.0, ((height - 4.0) / 2.0).min(22.0));
        let x = end + 12.0;
        for (i, (label, factor, tip)) in [
            ("×2", 2.0, "Show double the tempo, if it reads half of what you mean."),
            ("÷2", 0.5, "Show half the tempo, if it reads double of what you mean."),
        ]
        .into_iter()
        .enumerate()
        {
            let y = area.center().y + if i == 0 { -button.y - 2.0 } else { 2.0 };
            let place = Rect::from_min_size(Pos2::new(x, y), button);
            let widget = egui::Button::new(egui::RichText::new(label).size(11.0)).min_size(button);
            if ui.put(place, widget).on_hover_text(tip).clicked() {
                self.tempo_factor = (self.tempo_factor * factor).clamp(0.25, 4.0);
            }
        }

        let pads = Rect::from_min_max(Pos2::new(x + button.x + 16.0, rect.top() + 8.0), area.max);
        let gap = 8.0;
        let width = (pads.width() - 2.0 * gap) / 3.0;
        if width < 24.0 {
            return;
        }
        let colors = [self.theme.red, self.theme.accent, self.theme.secondary];
        for (i, ((glow, c), name)) in self.beat.glow().into_iter().zip(colors).zip(["LOW", "MID", "HIGH"]).enumerate() {
            let pad = Rect::from_min_size(
                Pos2::new(pads.left() + i as f32 * (width + gap), pads.top()),
                egui::vec2(width, pads.height()),
            );
            let shade = |alpha: f32| Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha as u8);
            painter.rect_filled(pad, 6.0, shade(22.0 + 215.0 * glow));
            painter.rect_stroke(pad, 6.0, Stroke::new(1.0, shade(120.0 + 135.0 * glow)), egui::StrokeKind::Inside);
            let label = if glow > 0.5 { self.theme.background } else { self.theme.fg(190) };
            painter.text(pad.center(), Align2::CENTER_CENTER, name, FontId::monospace(12.0), label);
        }
    }
}

/// Draws digits, `-` and `.` like the display of an old drum machine, with the unlit
/// segments faintly visible. Returns the right edge.
fn seven_segments(painter: &egui::Painter, at: Pos2, height: f32, text: &str, on: Color32, off: Color32) -> f32 {
    let (w, t) = (height * 0.5, height * 0.11);
    let mid = (height - t) / 2.0;
    // Top, upper left, upper right, middle, lower left, lower right, bottom.
    let segments = [
        (t, 0.0, w - 2.0 * t, t),
        (0.0, t, t, mid - t),
        (w - t, t, t, mid - t),
        (t, mid, w - 2.0 * t, t),
        (0.0, mid + t, t, mid - t),
        (w - t, mid + t, t, mid - t),
        (t, height - t, w - 2.0 * t, t),
    ];
    let mut x = at.x;
    for ch in text.chars() {
        if ch == '.' {
            let dot = Rect::from_min_size(Pos2::new(x - t * 0.5, at.y + height - t), egui::Vec2::splat(t));
            painter.rect_filled(dot, 0.0, on);
            x += t * 1.5;
            continue;
        }
        let lit: u8 = match ch {
            '0' => 0b1110111,
            '1' => 0b0100100,
            '2' => 0b1011101,
            '3' => 0b1101101,
            '4' => 0b0101110,
            '5' => 0b1101011,
            '6' => 0b1111011,
            '7' => 0b0100101,
            '8' => 0b1111111,
            '9' => 0b1101111,
            '-' => 0b0001000,
            _ => 0,
        };
        for (i, (sx, sy, sw, sh)) in segments.into_iter().enumerate() {
            let segment = Rect::from_min_size(Pos2::new(x + sx, at.y + sy), egui::vec2(sw, sh)).shrink(0.5);
            painter.rect_filled(segment, 0.0, if lit >> i & 1 == 1 { on } else { off });
        }
        x += w + t * 1.4;
    }
    x
}

impl eframe::App for ScopeApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.theme_watch.take_changed() {
            self.theme = theme::load();
            self.theme.apply(&ctx);
        }
        let dt = ctx.input(|i| i.stable_dt).min(0.1);
        if !ctx.egui_wants_keyboard_input() && ctx.input(|i| i.key_pressed(egui::Key::H)) {
            self.show_controls = !self.show_controls;
        }
        self.update_data(dt);
        self.check_recording();

        // Semi-transparent background, opacity set by the slider
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0.0, { let c = self.theme.background; Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), self.bg_alpha) });

        if self.show_controls {
            self.controls(ui);
            ui.separator();
        }
        self.update_logo_dialog(frame);

        // The controls row can grow wider than the window; never draw beyond it.
        let avail = ui.available_rect_before_wrap().intersect(full);
        let resp = ui.allocate_rect(avail, Sense::click_and_drag());
        if !self.decorations && resp.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        let painter = ui.painter_at(avail);
        ctx.request_repaint_after(Duration::from_millis(16));
        if self.show_visual {
            self.draw_visual(&painter, avail);
            return;
        }
        let gap = 6.0;
        // Stereo picture and levels sit in a column on the right, or fill the window if nothing else is on.
        let others = self.show_scope || self.show_spectrum || self.show_spectrogram || self.show_stereo || self.show_levels;
        let mut avail = avail;
        if self.show_tempo {
            let mut strip = avail;
            if others {
                strip.max.y = strip.top() + (avail.height() * 0.14).clamp(56.0, 120.0);
                avail.min.y = strip.bottom() + gap;
            }
            self.draw_tempo(ui, &painter, strip);
        }
        let stacked = self.show_scope || self.show_spectrum || self.show_spectrogram;
        if self.show_stereo || self.show_levels {
            let width = if stacked { (avail.width() * 0.24).clamp(110.0, 260.0) } else { avail.width() };
            let side = Rect::from_min_max(Pos2::new(avail.right() - width, avail.top()), avail.max);
            avail.max.x = side.left() - gap;
            let (mut upper, mut lower) = (side, side);
            if self.show_stereo && self.show_levels {
                let split = side.top() + (width + 50.0).min(side.height() * 0.55);
                upper.max.y = split - gap;
                lower.min.y = split;
            }
            if self.show_stereo {
                self.draw_stereo(&painter, upper);
            }
            if self.show_levels {
                self.draw_levels(&painter, lower);
                if resp.clicked() && resp.interact_pointer_pos().is_some_and(|p| lower.contains(p)) {
                    self.meter.reset_clip();
                }
            }
        }

        // The visible views share the height by weight, from top to bottom.
        let (scope_w, spectrum_w, spectrogram_w) = (0.36, 0.64, 0.9);
        let views = [
            (self.show_scope, scope_w),
            (self.show_spectrum, spectrum_w),
            (self.show_spectrogram, spectrogram_w),
        ];
        let shown = views.iter().filter(|v| v.0).count();
        let weights: f32 = views.iter().filter(|v| v.0).map(|v| v.1).sum();
        let height = avail.height() - gap * shown.saturating_sub(1) as f32;
        let mut top = avail.top();
        for (i, (_, weight)) in views.iter().enumerate().filter(|(_, v)| v.0) {
            let rect = Rect::from_min_size(
                Pos2::new(avail.left(), top),
                egui::vec2(avail.width(), height * weight / weights),
            );
            top = rect.bottom() + gap;
            match i {
                0 => self.draw_scope(&painter, rect),
                1 => self.draw_spectrum(&painter, rect, resp.hover_pos()),
                _ => self.draw_spectrogram(&painter, rect, resp.hover_pos()),
            }
        }
    }

    /// Closing the window ends a recording; its videos are finished before the program ends.
    fn on_exit(&mut self) {
        self.stop_recording();
        for render in self.renders.drain(..) {
            match render.result() {
                Ok(files) => files.iter().for_each(|f| println!("{}", f.display())),
                Err(e) => eprintln!("Error: {e}"),
            }
        }
    }
}

/// Heading of a group in the settings grid, on a row of its own.
fn section(ui: &mut egui::Ui, title: &str) {
    ui.label(egui::RichText::new(title).strong());
    ui.end_row();
}

/// Width of the text fields in the video menu.
const FIELD: f32 = 230.0;

fn text_field(ui: &mut egui::Ui, hint: &str, text: &mut String, width: f32) -> egui::Response {
    ui.add(egui::TextEdit::singleline(text).hint_text(hint).desired_width(width))
}

/// One row in a settings grid: label and control share the same tooltip.
fn row(ui: &mut egui::Ui, label: &str, tip: &str, add: impl FnOnce(&mut egui::Ui) -> egui::Response) {
    ui.label(label).on_hover_text(tip);
    add(ui).on_hover_text(tip);
    ui.end_row();
}
