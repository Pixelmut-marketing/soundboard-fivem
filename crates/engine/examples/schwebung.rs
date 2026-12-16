//! Prüft, ob sich der Klang eines Effekts je nach Stimmlage ändert: ein gleichmäßiger Vokal gleitet langsam
//! von 85 auf 125 Hz. Gemessen wird je halbe Sekunde, wie stark der Pegel des Ausgangs langsam schwankt
//! (Schwankung der 10-ms-Pegel, 2 bis 20 Hz). Ein gleichbleibender Effekt schwankt überall gleich stark.
//! Aufruf: cargo run --release --example schwebung -- krimi|krimi-digital|krimi-metall|nur-verstellen
use engine::{FS, fx::{VoiceChain, VoiceParams}};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let c = VoiceParams::CRIME;
    let p = match a[0].as_str() {
        "krimi" => c, "krimi-digital" => VoiceParams::CRIME_DIGITAL, "krimi-metall" => VoiceParams::CRIME_METAL,
        _ => VoiceParams { pitch: c.pitch, formant: c.formant, mask: c.mask, ..VoiceParams::CLEAN },
    };
    let secs = 10.0;
    let n = (secs * FS) as usize;
    // Vokal "a": Obertöne mit Formanten bei 700 und 1200 Hz
    let mut ph = 0f64;
    let x: Vec<f32> = (0..n).map(|i| {
        let t = i as f64 / FS as f64;
        let f0 = 85.0 + 40.0 * t / secs as f64;
        ph += f0 / FS as f64;
        let mut v = 0f64;
        for h in 1..60 {
            let f = h as f64 * f0;
            if f > 7000.0 { break }
            let g = 1.0 / (1.0 + ((f - 700.0) / 150.0).powi(2)) + 0.6 / (1.0 + ((f - 1200.0) / 200.0).powi(2)) + 0.05;
            v += g * (std::f64::consts::TAU * h as f64 * ph).sin() / (h as f64).sqrt();
        }
        (0.05 * v) as f32
    }).collect();
    let mut ch = VoiceChain::new();
    ch.restart(p);
    let y: Vec<f32> = x.iter().map(|v| ch.run(*v, true)).collect();
    // Pegel über 40 ms (mehrere Perioden, damit die Perioden selbst nicht als Schwankung zählen), alle 10 ms
    let envof = |z: &[f32]| (0..(z.len() - 1920) / 480).map(|k| (z[k * 480..k * 480 + 1920].iter().map(|s| s * s).sum::<f32>() / 1920.0).sqrt()).collect::<Vec<f32>>();
    let env = envof(&y);
    let ein = envof(&x);
    for w in (0..env.len().min(ein.len()) - 50).step_by(50) {
        let e = &env[w..w + 50];
        let m = e.iter().sum::<f32>() / 50.0;
        let sd = (e.iter().map(|v| (v - m).powi(2)).sum::<f32>() / 50.0).sqrt();
        let f0 = 85.0 + 40.0 * (w as f32 + 25.0) * 0.01 / secs;
        let e2 = &ein[w..w + 50];
        let m2 = e2.iter().sum::<f32>() / 50.0;
        let sd2 = (e2.iter().map(|v| (v - m2).powi(2)).sum::<f32>() / 50.0).sqrt();
        println!("Stimme {f0:5.1} Hz (verstellt {:5.1} Hz): Pegel schwankt um {:4.1} % (Eingang {:.1} %)", f0 * 2f32.powf(p.pitch / 12.0), 100.0 * sd / m.max(1e-9), 100.0 * sd2 / m2.max(1e-9));
    }
}
