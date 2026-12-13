mod app;
mod audio;
mod dsp;

use eframe::egui;

fn main() -> eframe::Result {
    // `scope-lab --demo` startet mit dem Testsignal statt mit einem Eingang.
    if std::env::args().any(|a| a == "--list") {
        for i in audio::list_inputs() {
            println!("{}\t{}", i.id, i.label);
        }
        return Ok(());
    }
    // `scope-lab --probe <id>`: Eingang 1,5 s öffnen und Pegel + Peak ausgeben (ohne Fenster).
    if let Some(pos) = std::env::args().position(|a| a == "--probe") {
        let id = std::env::args().nth(pos + 1).unwrap_or_else(|| "alsa:pipewire".to_string());
        probe(&id);
        return Ok(());
    }
    let demo_only = std::env::args().any(|a| a == "--demo");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("scope-lab")
            .with_app_id("scope-lab")
            .with_inner_size([1000.0, 620.0])
            .with_transparent(true),
        ..Default::default()
    };
    eframe::run_native(
        "scope-lab",
        options,
        Box::new(move |_cc| Ok(Box::new(app::ScopeApp::new(demo_only)))),
    )
}

fn probe(id: &str) {
    use std::sync::{Arc, Mutex};
    let ring: audio::SharedRing = Arc::new(Mutex::new(audio::Ring::new(48_000)));
    let cap = match audio::open_input(id, ring.clone()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Fehler: {e}");
            std::process::exit(1);
        }
    };
    println!("{id}: {} Hz, {} Kanäle, {}", cap.sample_rate, cap.channels, cap.format);
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let mut buf = Vec::new();
    ring.lock().unwrap().latest(8192, &mut buf);
    let rms = (buf.iter().map(|x| x * x).sum::<f32>() / buf.len() as f32).sqrt();
    let peak = buf.iter().fold(0.0_f32, |a, b| a.max(b.abs()));
    let mut sp = dsp::Spectrum::new(8192);
    sp.process(&buf, 0.0);
    let (f, db) = sp.peak(cap.sample_rate as f32);
    println!("RMS {:.1} dBFS · Spitze {:.1} dBFS · lautester Ton {f:.1} Hz ({db:.1} dB)",
        20.0 * rms.max(1e-9).log10(), 20.0 * peak.max(1e-9).log10());
}
