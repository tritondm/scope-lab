# scope-lab

Oszilloskop und Spektrum-Analysator in einem transparenten Fenster, in Rust mit `egui`.
Quelle wählbar: echte Eingänge (zum Beispiel das Xenyx per USB), Monitor eines Ausgangs
(was der Rechner abspielt) oder ein Demo-Testsignal.

## Starten

```
cargo run --release              # erster Eingang, sonst Demo
cargo run --release -- --demo    # Testsignal: 110-Hz-Sägezahn, dessen Filter auf- und zugeht
cargo run --release -- --list    # Eingänge und Monitore auflisten
cargo run --release -- --probe pipewire:input_default   # 1,5 s hören, Pegel + Peak ausgeben (ohne Fenster)
```

## Bedienung

| Was | Wie |
|---|---|
| Quelle | Auswahlfeld oben ("Eingang: …" oder "Monitor: …") |
| Hintergrund | Regler "Hintergrund" (0 = komplett durchsichtig) |
| Steuerung ausblenden | Taste **H** |
| Oszi | Länge (Zeitfenster), Verstärkung, Trigger an/aus und Pegel |
| Spektrum | FFT-Größe, dB-Bereich, Abfall (Glättung); Maus zeigt Frequenz und Pegel |
| Fenster | "Rahmen" aus = randlos (Ziehen mit der Maus), "Immer oben" |

Das Spektrum ist logarithmisch (20 Hz bis 20 kHz) in dBFS: ein Vollaussteuerungs-Sinus ergibt 0 dB.
Die Peak-Frequenz ist per Parabel zwischen den Bins verfeinert.

## Hyprland

`Immer oben` kann unter Wayland nicht jeder Compositor erfüllen. In Hyprland lässt sich das Fenster
mit einer Window-Rule schwebend und angeheftet halten (Klasse `scope-lab`). Die Syntax hängt von der
Hyprland-Version ab, siehe die Omarchy-Doku.

## Aufbau

- `src/audio.rs`: Geräteliste, Eingangsstrom (cpal, PipeWire-Host), Ringpuffer, Demo-Signal
- `src/dsp.rs`: FFT-Spektrum (Hann-Fenster, dBFS, Glättung) und Oszi-Trigger, mit Tests
- `src/app.rs`: Oberfläche und Zeichnen
- Tests: `cargo test`

## Bekannte Grenzen

- Mono-Mischung aller Kanäle, kein Stereo-/Korrelationsbild.
- Der Audio-Callback sperrt den Ringpuffer kurz (Mutex); für diese Anwendung genügt das.
- Beim Wechsel der Quelle schreibt cpal manchmal "Device disconnected" ins Terminal. Das ist harmlos.
- Langsame Spannungen (LFO, Hüllkurven) zeigt ein Audioeingang nicht, weil er Gleichspannung abschneidet.
