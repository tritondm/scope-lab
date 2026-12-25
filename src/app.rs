//! User interface: oscilloscope and spectrum analyser in one transparent window.

use crate::audio::{self, Capture, Demo, InputInfo, Ring, SharedRing, DEMO_RATE};
use crate::dsp::{band_level, trigger_start, Spectrum};
use crate::spectrogram::{self, Spectrogram};
use crate::theme::{self, Palette};
use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, ViewportCommand,
};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const FFT_SIZES: [usize; 5] = [1024, 2048, 4096, 8192, 16384];
const F_MIN: f32 = 20.0;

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
    scratch: Vec<f32>,

    // Anzeige
    show_controls: bool,
    show_scope: bool,
    show_spectrum: bool,
    show_spectrogram: bool,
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
}

impl ScopeApp {
    pub fn new(demo_only: bool, alpha: Option<u8>, ctx: egui::Context) -> Self {
        let palette = theme::load();
        ctx.set_visuals(palette.visuals());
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
            scratch: Vec::new(),
            show_controls: true,
            show_scope: true,
            show_spectrum: true,
            show_spectrogram: true,
            bg_alpha: alpha.unwrap_or(140),
            always_on_top: false,
            decorations: false,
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
        };
        if !demo_only {
            // Switch to the first real input by default, if there is one.
            if let Some(first) = app.inputs.first().cloned() {
                app.select(Source::Input(first.id));
            }
        }
        app
    }

    fn select(&mut self, src: Source) {
        self.capture = None;
        self.error = None;
        self.spectrogram.reset();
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
            if ui.button("🔄").on_hover_text("Rescan audio devices").clicked() {
                self.inputs = audio::list_inputs();
            }
            ui.toggle_value(&mut self.freeze, "⏸ Freeze")
                .on_hover_text("Stop all views to look at the current picture. Click again to continue.");
            let settings = ui.button("⚙ Settings").on_hover_text("Display, scope, spectrum and spectrogram settings");
            egui::Popup::menu(&settings)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| self.settings(ui));

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(c) = &self.capture {
                    ui.weak(format!("{} Hz · {} ch · {}", c.sample_rate, c.channels, c.format));
                }
            });
        });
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
            row(ui, "Views", "Which views are shown. They are stacked: scope, spectrum, spectrogram.", |ui| {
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
        let need = self.spectrum.size().max(self.scope_len * 3);
        self.ring.lock().unwrap().latest(need, &mut self.scratch);
        self.spectrum.process(&self.scratch, self.fall_db);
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
}

impl eframe::App for ScopeApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.theme_watch.take_changed() {
            self.theme = theme::load();
            ctx.set_visuals(self.theme.visuals());
        }
        let dt = ctx.input(|i| i.stable_dt).min(0.1);
        if ctx.input(|i| i.key_pressed(egui::Key::H)) {
            self.show_controls = !self.show_controls;
        }
        self.update_data(dt);

        // Semi-transparent background, opacity set by the slider
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0.0, { let c = self.theme.background; Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), self.bg_alpha) });

        if self.show_controls {
            self.controls(ui);
            ui.separator();
        }

        // The controls row can grow wider than the window; never draw beyond it.
        let avail = ui.available_rect_before_wrap().intersect(full);
        let resp = ui.allocate_rect(avail, Sense::click_and_drag());
        if !self.decorations && resp.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        let painter = ui.painter_at(avail);
        let gap = 6.0;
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
        ctx.request_repaint_after(Duration::from_millis(16));
    }
}

/// Heading of a group in the settings grid, on a row of its own.
fn section(ui: &mut egui::Ui, title: &str) {
    ui.label(egui::RichText::new(title).strong());
    ui.end_row();
}

/// One row in a settings grid: label and control share the same tooltip.
fn row(ui: &mut egui::Ui, label: &str, tip: &str, add: impl FnOnce(&mut egui::Ui) -> egui::Response) {
    ui.label(label).on_hover_text(tip);
    add(ui).on_hover_text(tip);
    ui.end_row();
}
