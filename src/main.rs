// No console window next to the app on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod audio;
mod dsp;
mod meter;
mod spectrogram;
mod theme;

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
    let demo_only = std::env::args().any(|a| a == "--demo");
    // `--alpha 0..255` sets the starting background opacity (255 = opaque).
    let alpha = std::env::args().position(|a| a == "--alpha").and_then(|i| std::env::args().nth(i + 1)).and_then(|v| v.parse::<u8>().ok());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("scope-lab")
            .with_app_id("scope-lab")
            .with_inner_size([1200.0, 860.0])
            .with_transparent(true)
            .with_decorations(false),
        ..Default::default()
    };
    eframe::run_native(
        "scope-lab",
        options,
        Box::new(move |cc| Ok(Box::new(app::ScopeApp::new(demo_only, alpha, cc.egui_ctx.clone())))),
    )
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
