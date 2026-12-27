//! Look of the visualizer: colours, logo, font and title, and the file that remembers them.

use crate::theme::{Palette, hex};
use ab_glyph::FontArc;
use eframe::egui::{Color32, FontDefinitions};
use std::path::PathBuf;

/// The logo shown when no other is chosen, for dark and for light backgrounds.
const LOGO_ON_DARK: &[u8] = include_bytes!("../share/logo-on-dark.png");
const LOGO_ON_LIGHT: &[u8] = include_bytes!("../share/logo-on-light.png");
/// Written into the logo field to show no logo at all.
const NO_LOGO: &str = "none";

/// What the user chose. Empty fields mean: from the theme, or built in.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Settings {
    /// Belongs to one track, so it is not saved.
    pub title: String,
    pub logo: String,
    pub font: String,
    pub background: String,
    pub line: String,
    pub accent: String,
    /// Length of the upright video in seconds, 0 for the whole recording.
    pub clip: u32,
}

impl Settings {
    fn fields(&mut self) -> [(&'static str, &mut String); 5] {
        [
            ("logo", &mut self.logo),
            ("font", &mut self.font),
            ("background", &mut self.background),
            ("line", &mut self.line),
            ("accent", &mut self.accent),
        ]
    }

    fn parse(text: &str) -> Self {
        let mut s = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            let value = value.trim().trim_matches('"');
            if key.trim() == "clip" {
                s.clip = value.parse().unwrap_or(0);
            }
            for (name, field) in s.fields() {
                if name == key.trim() {
                    *field = value.to_string();
                }
            }
        }
        s
    }

    fn to_text(&self) -> String {
        let mut copy = self.clone();
        let mut text: String = copy.fields().iter().map(|(k, v)| format!("{k} = \"{v}\"\n")).collect();
        text.push_str(&format!("clip = {}\n", self.clip));
        text
    }

    pub fn load() -> Self {
        file().and_then(|f| std::fs::read_to_string(f).ok()).map(|t| Self::parse(&t)).unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(file) = file() else { return Ok(()) };
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(file, self.to_text())
    }

    /// The first thing that is filled in but cannot be used.
    pub fn problem(&self) -> Option<String> {
        for (name, value) in [("Background", &self.background), ("Lines", &self.line), ("Accent", &self.accent)] {
            if !value.trim().is_empty() && hex(value).is_none() {
                return Some(format!("{name}: a colour looks like #FF5B3A"));
            }
        }
        if !matches!(self.logo.trim(), "" | NO_LOGO)
            && let Err(e) = open_logo(&self.logo)
        {
            return Some(format!("Logo: {e}"));
        }
        if !self.font.trim().is_empty() && open_font(&self.font).is_none() {
            return Some("Font: not a readable .ttf or .otf file".to_string());
        }
        None
    }

    /// The logo in use, for people: its file name, and where it comes from.
    pub fn logo_in_use(&self) -> (String, String) {
        match self.logo.trim() {
            "" => ("kraXon (built in)".to_string(), "No file chosen.".to_string()),
            NO_LOGO => ("No logo".to_string(), "Empty the field to get the kraXon logo.".to_string()),
            logo => {
                let path = home(logo);
                let name = path.file_name().map_or(logo.to_string(), |n| n.to_string_lossy().into_owned());
                (name, path.display().to_string())
            }
        }
    }

    /// Where the chosen logo lies, if there is one.
    pub fn logo_folder(&self) -> Option<PathBuf> {
        let folder = home(&self.logo).parent()?.to_path_buf();
        folder.is_absolute().then_some(folder).filter(|f| f.is_dir())
    }

    pub fn style(&self, palette: &Palette) -> Style {
        let theme = Style::from_palette(palette);
        Style {
            background: hex(&self.background).unwrap_or(theme.background),
            line: hex(&self.line).unwrap_or(theme.line),
            accent: hex(&self.accent).unwrap_or(theme.accent),
            title: self.title.clone(),
            logo: self.logo.clone(),
            font: self.font.clone(),
        }
    }
}

/// Everything needed to draw, without the theme.
#[derive(Clone, PartialEq)]
pub struct Style {
    pub background: Color32,
    pub line: Color32,
    pub accent: Color32,
    pub title: String,
    logo: String,
    font: String,
}

impl Style {
    pub fn from_palette(p: &Palette) -> Self {
        Self {
            background: p.background,
            line: p.foreground,
            accent: p.accent,
            title: String::new(),
            logo: String::new(),
            font: String::new(),
        }
    }

    pub fn logo_image(&self) -> Option<image::RgbaImage> {
        match self.logo.trim() {
            NO_LOGO => None,
            "" => {
                let c = self.background;
                let light = 0.3 * c.r() as f32 + 0.59 * c.g() as f32 + 0.11 * c.b() as f32 > 128.0;
                read_logo(if light { LOGO_ON_LIGHT } else { LOGO_ON_DARK }).ok()
            }
            path => open_logo(path).ok(),
        }
    }

    pub fn font(&self) -> FontArc {
        open_font(&self.font).unwrap_or_else(|| {
            let fonts = FontDefinitions::default();
            let data = (*fonts.font_data["Ubuntu-Light"].font).as_ref().to_vec();
            FontArc::try_from_vec(data).expect("the built-in font is valid")
        })
    }
}

fn open_logo(path: &str) -> Result<image::RgbaImage, String> {
    read_logo(&std::fs::read(home(path)).map_err(|e| e.to_string())?)
}

/// The logo without its transparent margin.
fn read_logo(bytes: &[u8]) -> Result<image::RgbaImage, String> {
    let mut image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .map_err(|_| "not a PNG picture".to_string())?
        .into_rgba8();
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, p) in image.enumerate_pixels() {
        if p.0[3] > 8 {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
    }
    if x0 > x1 {
        return Err("the picture is completely transparent".to_string());
    }
    Ok(image::imageops::crop(&mut image, x0, y0, x1 - x0 + 1, y1 - y0 + 1).to_image())
}

fn open_font(path: &str) -> Option<FontArc> {
    if path.trim().is_empty() {
        return None;
    }
    FontArc::try_from_vec(std::fs::read(home(path)).ok()?).ok()
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

/// Allows paths starting with `~/`.
fn home(path: &str) -> PathBuf {
    let path = path.trim().trim_matches('"');
    match (path.strip_prefix("~/"), home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(path),
    }
}

fn file() -> Option<PathBuf> {
    let dir = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| Some(home_dir()?.join(".config")))
    };
    Some(dir?.join("scope-lab").join("video.toml"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_saving_but_the_title_does_not() {
        let s = Settings {
            title: "One".into(),
            logo: "~/a = b/logo.png".into(),
            accent: "#FF5B3A".into(),
            clip: 30,
            ..Default::default()
        };
        assert_eq!(Settings::parse(&s.to_text()), Settings { title: String::new(), ..s });
    }

    #[test]
    fn built_in_logo_fits_the_background_and_can_be_hidden() {
        let logo = |logo: &str, background: &str| {
            let s = Settings { logo: logo.into(), background: background.into(), ..Default::default() };
            assert_eq!(s.problem(), None);
            s.style(&Palette::fallback()).logo_image()
        };
        let (dark, light) = (logo("", "#0D1B21").unwrap(), logo("", "#FFFFFF").unwrap());
        assert_ne!(dark, light);
        assert!(logo("none", "#0D1B21").is_none());
    }

    #[test]
    fn names_the_logo_in_use() {
        let name = |logo: &str| Settings { logo: logo.into(), ..Default::default() }.logo_in_use().0;
        assert_eq!(name(""), "kraXon (built in)");
        assert_eq!(name(" none "), "No logo");
        assert_eq!(name("/music/my band/logo 2.png"), "logo 2.png");
    }

    #[test]
    fn empty_or_wrong_colours_come_from_the_theme() {
        let theme = Palette::fallback();
        let s = Settings { accent: "#112233".into(), line: "red".into(), ..Default::default() };
        let style = s.style(&theme);
        assert_eq!(style.accent, Color32::from_rgb(0x11, 0x22, 0x33));
        assert_eq!(style.line, theme.foreground);
        assert!(s.problem().unwrap().starts_with("Lines"));
    }
}
