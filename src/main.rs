// No console window next to the app on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod audio;
mod beat;
mod dsp;
mod meter;
mod record;
mod spectrogram;
mod style;
mod theme;
mod visual;

use eframe::egui;

/// Lets `--list` and `--probe` print to the terminal they were started from.
#[cfg(windows)]
fn attach_console() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(process: u32) -> i32;
    }
    const PARENT: u32 = u32::MAX;
    // Fails harmlessly when there is no parent console.
    unsafe { AttachConsole(PARENT) };
}

/// Windows only shows a transparent window with DirectX 12 drawing through DirectComposition.
/// The environment variable `WGPU_BACKEND` still selects another backend.
#[cfg(windows)]
fn allow_transparency(options: &mut eframe::NativeOptions) {
    use eframe::{egui_wgpu::WgpuSetup, wgpu};
    if let WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        let descriptor = &mut setup.instance_descriptor;
        descriptor.backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::DX12);
        descriptor.backend_options.dx12.presentation_system = wgpu::Dx12SwapchainKind::DxgiFromVisual;
    }
}

/// Behind the drawing lies a surface that Windows starts out white, which would show through.
/// Black drawn by GDI has alpha 0 there, so a black class brush makes it transparent, also
/// after resizing.
#[cfg(windows)]
fn clear_window_surface(cc: &eframe::CreationContext<'_>) {
    use eframe::wgpu::rwh::{HasWindowHandle, RawWindowHandle};
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetClassLongPtrW(window: isize, index: i32, value: isize) -> usize;
        fn RedrawWindow(window: isize, rect: *const u8, region: isize, flags: u32) -> i32;
    }
    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn GetStockObject(index: i32) -> isize;
    }
    const GCLP_HBRBACKGROUND: i32 = -10;
    const BLACK_BRUSH: i32 = 4;
    const RDW_INVALIDATE_ERASE_NOW: u32 = 0x0001 | 0x0004 | 0x0200;
    let Ok(handle) = cc.window_handle() else { return };
    if let RawWindowHandle::Win32(handle) = handle.as_raw() {
        let window = handle.hwnd.get();
        // The handle is valid while `cc` lives, and stock objects never need freeing.
        unsafe {
            SetClassLongPtrW(window, GCLP_HBRBACKGROUND, GetStockObject(BLACK_BRUSH));
            RedrawWindow(window, std::ptr::null(), 0, RDW_INVALIDATE_ERASE_NOW);
        }
    }
}

fn main() -> eframe::Result {
    #[cfg(windows)]
    attach_console();
    // `scope-lab --demo` starts with the test signal instead of an input.
    if std::env::args().any(|a| a == "--list") {
        for i in audio::list_inputs() {
            println!("{}\t{}", i.id, i.label);
        }
        return Ok(());
    }
    // `scope-lab --probe <id>`: open an input for 1.5 s and print level and peak (no window).
    if let Some(pos) = std::env::args().position(|a| a == "--probe") {
        let id = std::env::args().nth(pos + 1).unwrap_or_else(|| "alsa:pipewire".to_string());
        probe(&id);
        return Ok(());
    }
    // `scope-lab --render <sound file>`: make the visualizer videos next to it (no window).
    if std::env::args().any(|a| a == "--render") {
        if let Err(e) = render() {
            eprintln!("Error: {e}");
            std::process::exit(1);
        }
        return Ok(());
    }
    let demo_only = std::env::args().any(|a| a == "--demo");
    // `--alpha 0..255` sets the starting background opacity (255 = opaque).
    let alpha = std::env::args().position(|a| a == "--alpha").and_then(|i| std::env::args().nth(i + 1)).and_then(|v| v.parse::<u8>().ok());
    #[cfg_attr(not(windows), expect(unused_mut))]
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("scope-lab")
            .with_app_id("scope-lab")
            .with_inner_size([1200.0, 860.0])
            .with_transparent(true)
            .with_decorations(app::TITLE_BAR),
        ..Default::default()
    };
    #[cfg(windows)]
    allow_transparency(&mut options);
    eframe::run_native(
        "scope-lab",
        options,
        Box::new(move |cc| {
            #[cfg(windows)]
            clear_window_surface(cc);
            Ok(Box::new(app::ScopeApp::new(demo_only, alpha, cc.egui_ctx.clone())))
        }),
    )
}

/// The value after `name` on the command line.
fn option(name: &str) -> Option<String> {
    std::env::args().skip_while(|a| a != name).nth(1)
}

fn seconds(name: &str) -> Result<Option<f64>, String> {
    let Some(text) = option(name) else { return Ok(None) };
    match text.parse::<f64>() {
        Ok(v) if v.is_finite() && v >= 0.0 => Ok(Some(v)),
        _ => Err(format!("{name} needs a number of seconds, not \"{text}\"")),
    }
}

fn render() -> Result<(), String> {
    use std::io::Write;
    let audio = option("--render").ok_or("--render needs a sound file")?;
    let mut settings = style::Settings::load();
    settings.title = option("--title").unwrap_or_default();
    if let Some(problem) = settings.problem() {
        return Err(problem);
    }
    let (from, length) = (seconds("--from")?, seconds("--length")?);
    let range = (from.is_some() || length.is_some()).then(|| (from.unwrap_or(0.0), length.unwrap_or(f64::MAX)));
    let clip = seconds("--clip")?.unwrap_or(settings.clip as f64);
    let job = record::Job {
        audio: audio.into(),
        style: settings.style(&theme::load()),
        range,
        clip: (clip > 0.0).then_some(clip),
    };
    let render = record::Render::start(job);
    while !render.finished() {
        print!("\r{} %", render.percent());
        let _ = std::io::stdout().flush();
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    print!("\r");
    for file in render.result()? {
        println!("{}", file.display());
    }
    Ok(())
}

fn probe(id: &str) {
    use std::sync::{Arc, Mutex};
    let ring: audio::SharedRing = Arc::new(Mutex::new(audio::Ring::new(48_000)));
    let cap = match audio::open_input(id, ring.clone()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Error: {e}");
            std::process::exit(1);
        }
    };
    println!("{id}: {} Hz, {} channels, {}", cap.sample_rate, cap.channels, cap.format);
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let mut buf = Vec::new();
    ring.lock().unwrap().latest(8192, &mut buf);
    let rms = (buf.iter().map(|x| x * x).sum::<f32>() / buf.len() as f32).sqrt();
    let peak = buf.iter().fold(0.0_f32, |a, b| a.max(b.abs()));
    let mut sp = dsp::Spectrum::new(8192);
    sp.process(&buf, 0.0);
    let (f, db) = sp.peak(cap.sample_rate as f32);
    println!("RMS {:.1} dBFS · peak {:.1} dBFS · loudest tone {f:.1} Hz ({db:.1} dB)",
        20.0 * rms.max(1e-9).log10(), 20.0 * peak.max(1e-9).log10());
}
