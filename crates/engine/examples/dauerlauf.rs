//! Prüft, ob sich eine Stimme mit der Zeit verändert: derselbe Text wird viele Male hintereinander
//! verarbeitet, dann wird jede Wiederholung mit der ersten verglichen. Ohne Verschleiß sind alle gleich.
//! Aufruf: cargo run --release --example dauerlauf -- krimi|krimi-digital|krimi-metall|megafon a.wav [wiederholungen]
use engine::fx::{VoiceChain, VoiceParams};
use std::path::Path;

fn read_wav(p: &Path) -> Vec<f32> {
    let b = std::fs::read(p).expect("Datei");
    let mut i = 12;
    let (mut ch, mut data) = (1usize, Vec::new());
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let n = u32::from_le_bytes(b[i + 4..i + 8].try_into().unwrap()) as usize;
        let body = &b[i + 8..(i + 8 + n).min(b.len())];
        if id == b"fmt " { ch = u16::from_le_bytes([body[2], body[3]]) as usize; }
        if id == b"data" { data = body.chunks_exact(2 * ch).map(|f| i16::from_le_bytes([f[0], f[1]]) as f32 / 32768.0).collect(); }
        i += 8 + n + (n & 1);
    }
    data
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let p = match a[0].as_str() {
        "krimi" => VoiceParams::CRIME, "krimi-digital" => VoiceParams::CRIME_DIGITAL, "krimi-metall" => VoiceParams::CRIME_METAL,
        "megafon" => VoiceParams::MEGAPHONE, _ => VoiceParams::CLEAN,
    };
    let x = read_wav(Path::new(&a[1]));
    let reps: usize = a.get(2).and_then(|v| v.parse().ok()).unwrap_or(10);
    let mut c = VoiceChain::new();
    c.restart(p);
    let outs: Vec<Vec<f32>> = (0..reps).map(|_| x.iter().map(|v| c.run(*v, true)).collect()).collect();
    let rms = |v: &[f32]| (v.iter().map(|s| s * s).sum::<f32>() / v.len() as f32).sqrt();
    // Pegel je Wiederholung und Ähnlichkeit des Pegelverlaufs (10 ms) mit der ersten
    let env = |v: &[f32]| v.chunks(480).map(|c| rms(c)).collect::<Vec<f32>>();
    let e0 = env(&outs[0]);
    for (k, o) in outs.iter().enumerate() {
        let e = env(o);
        let (mut cc, mut aa, mut bb) = (0f32, 0f32, 0f32);
        for (p, q) in e0.iter().zip(&e) { cc += p * q; aa += p * p; bb += q * q; }
        println!("Wiederholung {:2} (ab {:5.1} min): Pegel {:+.2} dB gegen die erste, Verlauf gleich zu {:.4}", k + 1, k as f32 * x.len() as f32 / 48_000.0 / 60.0,
            20.0 * (rms(o) / rms(&outs[0])).log10(), cc / (aa * bb).sqrt());
    }
}
