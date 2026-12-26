//! Omarchy theme: reads the palette from `colors.toml` and reports theme switches.

use eframe::egui::{self, Color32};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub struct Palette {
    pub light: bool,
    pub background: Color32,
    pub foreground: Color32,
    pub accent: Color32,
    pub secondary: Color32,
    pub red: Color32,
}

impl Palette {
    /// Dark fallback palette for when Omarchy is missing or the file is unreadable.
    pub fn fallback() -> Self {
        Self {
            light: false,
            background: Color32::BLACK,
            foreground: Color32::WHITE,
            accent: Color32::from_rgb(0xFF, 0xD6, 0x0A),
            secondary: Color32::from_rgb(90, 240, 205),
            red: Color32::LIGHT_RED,
        }
    }

    /// Parses the contents of a `colors.toml`. Values may be quoted
    /// or end in a comment; missing keys just keep the fallback.
    pub fn parse(text: &str) -> Self {
        let mut p = Self::fallback();
        let get = |key: &str| -> Option<String> {
            text.lines().find_map(|line| {
                let (k, v) = line.split_once('=')?;
                if k.trim() != key {
                    return None;
                }
                // A value can itself contain '#' ("#rrggbb"), so we cut at
                // a quote or a space rather than at '#'.
                let raw = v.trim().trim_start_matches(['"', '\'']);
                Some(raw.split(['"', '\'', ' ']).next()?.to_string())
            })
        };
        let color = |key: &str| get(key).and_then(|s| hex(&s));
        p.light = get("mode").is_some_and(|m| m == "light");
        if let Some(c) = color("background") {
            p.background = c;
        }
        if let Some(c) = color("foreground") {
            p.foreground = c;
        }
        if let Some(c) = color("accent") {
            p.accent = c;
        }
        p.secondary = color("cyan").or_else(|| color("green")).unwrap_or(p.secondary);
        if let Some(c) = color("red") {
            p.red = c;
        }
        p
    }

    /// Foreground colour with a fixed opacity, for grid lines and labels.
    pub fn fg(&self, alpha: u8) -> Color32 {
        let c = self.foreground;
        Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha)
    }

    /// Uses this palette for all widgets. The light or dark mode is fixed to the palette's:
    /// otherwise egui follows the system and shows its own colours when the two differ.
    pub fn apply(&self, ctx: &egui::Context) {
        let theme = if self.light { egui::Theme::Light } else { egui::Theme::Dark };
        ctx.set_theme(theme);
        ctx.set_visuals_of(theme, self.visuals());
    }

    fn visuals(&self) -> egui::Visuals {
        let mut v = if self.light { egui::Visuals::light() } else { egui::Visuals::dark() };
        v.selection.bg_fill = self.accent;
        v.selection.stroke.color = self.background;
        v.hyperlink_color = self.accent;
        v.override_text_color = Some(self.foreground);
        v
    }
}

pub fn hex(s: &str) -> Option<Color32> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let n = u32::from_str_radix(s, 16).ok()?;
    Some(Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8))
}

fn current_dir() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(state.join("omarchy/current"))
}

pub fn load() -> Palette {
    current_dir()
        .and_then(|d| std::fs::read_to_string(d.join("theme/colors.toml")).ok())
        .map(|t| Palette::parse(&t))
        .unwrap_or_else(Palette::fallback)
}

/// Watches `~/.local/state/omarchy/current`. A theme switch replaces there
/// files and symlinks, so the parent folder is what gets watched.
pub struct Watch {
    changed: Arc<AtomicBool>,
    _watcher: Option<RecommendedWatcher>,
}

impl Watch {
    pub fn new(ctx: egui::Context) -> Self {
        let changed = Arc::new(AtomicBool::new(false));
        let flag = changed.clone();
        let watcher = current_dir().and_then(|dir| {
            let mut w = notify::recommended_watcher(move |_res| {
                flag.store(true, Ordering::Relaxed);
                ctx.request_repaint();
            })
            .ok()?;
            // Without Omarchy the folder does not exist: the fallback palette stays.
            w.watch(&dir, RecursiveMode::NonRecursive).ok()?;
            Some(w)
        });
        Self { changed, _watcher: watcher }
    }

    /// True exactly once after each change.
    pub fn take_changed(&self) -> bool {
        self.changed.swap(false, Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_wins_over_the_system_theme() {
        for light in [false, true] {
            let ctx = egui::Context::default();
            let palette = Palette { light, ..Palette::fallback() };
            palette.apply(&ctx);
            // The system reports the opposite mode afterwards.
            let system = if light { egui::Theme::Dark } else { egui::Theme::Light };
            let input = egui::RawInput { system_theme: Some(system), ..Default::default() };
            ctx.run_ui(input, |_| {}).textures_delta.clear();
            let visuals = ctx.global_style().visuals.clone();
            assert_eq!(visuals.dark_mode, !light);
            assert_eq!(visuals.override_text_color, Some(palette.foreground));
        }
    }

    #[test]
    fn reads_quoted_and_bare_colours() {
        let p = Palette::parse("mode = \"light\"\naccent = \"#112233\"\nbackground = #ffffff # hell\nred=\"#ff0000\"\n");
        assert!(p.light);
        assert_eq!(p.accent, Color32::from_rgb(0x11, 0x22, 0x33));
        assert_eq!(p.background, Color32::from_rgb(255, 255, 255));
        assert_eq!(p.red, Color32::from_rgb(255, 0, 0));
    }

    #[test]
    fn missing_keys_use_the_fallback() {
        let p = Palette::parse("");
        assert!(!p.light);
        assert_eq!(p.accent, Palette::fallback().accent);
    }
}
