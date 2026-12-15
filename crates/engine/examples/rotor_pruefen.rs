//! Misst den Rotor der Stimme „Helikopter“: Schlagrate, wie stark er pumpt, Klangverteilung, Pegel zur Stimme.
//! Aufruf: cargo run --release --example rotor_pruefen -- sprache.wav ausgabe.wav
use engine::{FS, biquad::Biquad, fx::{VoiceChain, VoiceParams}, loudness::Loudness};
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
fn write_wav(p: &Path, data: &[f32]) {
    let mut b = Vec::new();
    let n = data.len() as u32 * 2;
    b.extend(b"RIFF"); b.extend((36 + n).to_le_bytes()); b.extend(b"WAVEfmt "); b.extend(16u32.to_le_bytes());
    b.extend(1u16.to_le_bytes()); b.extend(1u16.to_le_bytes()); b.extend(48_000u32.to_le_bytes()); b.extend(96_000u32.to_le_bytes());
    b.extend(2u16.to_le_bytes()); b.extend(16u16.to_le_bytes()); b.extend(b"data"); b.extend(n.to_le_bytes());
    for v in data { b.extend(((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()); }
    std::fs::write(p, b).unwrap();
}
fn db(x: f32) -> f32 { 20.0 * x.max(1e-9).log10() }
fn rms(x: &[f32]) -> f32 { (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt() }

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let speech = read_wav(Path::new(&a[0]));
    let p = VoiceParams::HELI;
    for (name, q) in [("roh", VoiceParams { rotor: 0.6, ..VoiceParams::CLEAN }), ("Helikopter", p)] {
        let mut c = VoiceChain::new();
        c.restart(q);
        let r: Vec<f32> = (0..(6.0 * FS) as usize).map(|_| c.run(0.0, true)).collect();
        let r = &r[(2.0 * FS) as usize..];
        print!("{name}: {:.1} dB, Oktaven", db(rms(r)));
        for f in [63.0f32, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0] {
            let mut b = [Biquad::bandpass(FS, f, 1.41), Biquad::bandpass(FS, f, 1.41)];
            let y: Vec<f32> = r.iter().map(|v| { let a = b[0].run(*v); b[1].run(a) }).collect();
            print!(" {f}:{:.0}", db(rms(&y)));
        }
        println!();
    }
    // nur Rotor: Sprechtaste gedrückt, aber still
    let mut c = VoiceChain::new();
    c.restart(p);
    let rotor: Vec<f32> = (0..(8.0 * FS) as usize).map(|_| c.run(0.0, true)).collect();
    let r = &rotor[(2.0 * FS) as usize..];
    // mit Sprache, auf -18 LUFS-ähnlichen Pegel gebracht
    let g = 0.12 / rms(&speech).max(1e-6);
    let mut c = VoiceChain::new();
    c.restart(p);
    let with: Vec<f32> = speech.iter().map(|v| c.run(v * g, true)).collect();
    let mut c = VoiceChain::new();
    c.restart(VoiceParams { rotor: 0.0, ..p });
    let without: Vec<f32> = speech.iter().map(|v| c.run(v * g, true)).collect();
    let lufs = |x: &[f32]| { let mut l = Loudness::new(); for v in x { l.push(*v, *v); } l.integrated() };
    println!("Lautheit: Rotor allein {:.1} LUFS, Stimme {:.1} LUFS, Abstand {:.1} LU", lufs(r), lufs(&without), lufs(&without) - lufs(r));
    println!("Rotor allein {:.1} dB, Stimme ohne Rotor {:.1} dB, Abstand {:.1} dB", db(rms(r)), db(rms(&without)), db(rms(&without)) - db(rms(r)));
    // Hüllkurve: 2-ms-Schritte, dann Periodizität 4..40 Hz
    let hop = 96;
    let env: Vec<f32> = r.chunks(hop).map(rms).collect();
    let mean = env.iter().sum::<f32>() / env.len() as f32;
    let e: Vec<f32> = env.iter().map(|v| v - mean).collect();
    let mut best = (0.0f32, 0.0f32);
    for k in 12..=125 { // 500 Hz Hüllkurvenrate: 40 Hz .. 4 Hz
        let (mut cc, mut aa) = (0f32, 0f32);
        for i in 0..e.len() - k { cc += e[i] * e[i + k]; aa += e[i] * e[i]; }
        let v = cc / aa.max(1e-12);
        if v > best.1 { best = (500.0 / k as f32, v); }
    }
    let mut s = env.clone(); s.sort_by(|a, b| a.total_cmp(b));
    let (lo, hi) = (s[s.len() / 10], s[s.len() * 9 / 10]);
    println!("Schlag: {:.1} Hz (Regelmäßigkeit {:.2}), Pumpen 10..90 %: {:.1} dB", best.0, best.1, db(hi) - db(lo));
    print!("Klang (dB je Oktave):");
    for f in [63.0f32, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0] {
        let mut b = [Biquad::bandpass(FS, f, 1.41), Biquad::bandpass(FS, f, 1.41)];
        let y: Vec<f32> = r.iter().map(|v| { let a = b[0].run(*v); b[1].run(a) }).collect();
        print!(" {f}:{:.0}", db(rms(&y)));
    }
    println!();
    // 40 s Rotor allein, ohne Stimmkette, zum Vergleich mit einer echten Aufnahme
    let mut c = VoiceChain::new();
    c.restart(VoiceParams { rotor: 1.0, ..VoiceParams::CLEAN });
    let raw: Vec<f32> = (0..(40.0 * FS) as usize).map(|_| c.run(0.0, true)).collect();
    write_wav(&Path::new(&a[1]).with_extension("roh.wav"), &raw);
    let mut out = rotor[..(6.0 * FS) as usize].to_vec();
    out.extend(vec![0.0; 24_000]);
    out.extend(&with);
    write_wav(Path::new(&a[1]), &out);
}
