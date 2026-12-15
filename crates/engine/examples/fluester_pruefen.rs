//! Kommt Flüstern durch den Störgeräuschfilter? Misst, wie oft das Tor bei Sprache offen ist und wie viel
//! Pegel übrig bleibt, bei normalem Sprechen und bei Flüstern, jeweils leise und laut ins Mikrofon.
//! Aufruf: cargo run --release --example fluester_pruefen -- sprache.wav fluestern.wav
use engine::{FS, denoise::Denoiser};
use std::path::Path;

fn read_wav(p: &Path) -> Vec<f32> {
    let b = std::fs::read(p).expect("Datei");
    let mut i = 12;
    let mut data = Vec::new();
    while i + 8 <= b.len() {
        let n = u32::from_le_bytes(b[i + 4..i + 8].try_into().unwrap()) as usize;
        if &b[i..i + 4] == b"data" { data = b[i + 8..(i + 8 + n).min(b.len())].chunks_exact(2).map(|f| i16::from_le_bytes([f[0], f[1]]) as f32 / 32768.0).collect(); }
        i += 8 + n + (n & 1);
    }
    data
}
fn rms(x: &[f32]) -> f32 { (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt() }
fn db(x: f32) -> f32 { 20.0 * x.max(1e-9).log10() }

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    for f in &a {
        let x = read_wav(Path::new(f));
        let r = rms(&x);
        for target in [-26.0f32, -36.0, -46.0] {
            let g = 10f32.powf((target - db(r)) / 20.0);
            let mut d = Denoiser::new();
            let mut seed = 99u32;
            // leises Raumrauschen wie bei einem echten Mikrofon (-62 dBFS)
            let inp: Vec<f32> = x.iter().map(|v| { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; v * g + seed as i32 as f32 / 2.147e9 * 0.0014 }).collect();
            let mut y = Vec::with_capacity(inp.len());
            let mut opened = Vec::with_capacity(inp.len());
            for v in &inp { y.push(d.run(*v)); opened.push(d.is_open()); }
            let lat = engine::denoise::LATENCY;
            // nur Stellen mit Sprache zählen (10-ms-Blöcke über -20 dB unter dem lautesten)
            let blk = 480;
            let peak = x.chunks(blk).map(rms).fold(0f32, f32::max);
            let (mut sp, mut open, mut ein, mut aus) = (0, 0, 0f32, 0f32);
            for (k, c) in x.chunks(blk).enumerate() {
                if rms(c) < peak * 0.1 { continue }
                let s = k * blk + lat;
                if s + blk > y.len() { break }
                sp += 1;
                if opened[s + blk / 2] { open += 1 }
                ein += c.iter().map(|v| (v * g).powi(2)).sum::<f32>();
                aus += y[s..s + blk].iter().map(|v| v * v).sum::<f32>();
            }
            println!("{} bei {target:.0} dBFS: Tor offen bei {:.0} % der Sprache, Pegel danach {:+.1} dB",
                Path::new(f).file_name().unwrap().to_string_lossy(), 100.0 * open as f32 / sp.max(1) as f32, 10.0 * (aus / ein.max(1e-12)).log10());
        }
    }
    // Geräusche, die das Tor nicht öffnen dürfen: Tippen, Mausklicks, Stöße gegen den Tisch, ein Lüfter
    let mut seed = 5u32;
    let mut rnd = move || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed as i32 as f32 / 2.147e9 };
    let len = (20.0 * FS) as usize;
    let mut typing = vec![0f32; len];
    let mut t = 0usize;
    while t < len - 4800 {
        let amp = 0.15 + 0.25 * rnd().abs();
        for i in 0..1200 { let e = if i < 48 { i as f32 / 48.0 } else { (-(i as f32 - 48.0) / 240.0).exp() }; typing[t + i] += rnd() * amp * e; }
        t += (FS * (0.07 + 0.2 * rnd().abs())) as usize;
    }
    let mut thud = vec![0f32; len];
    let mut lp = engine::biquad::Biquad::lowpass(FS, 300.0);
    for k in 0..30 { let s0 = k * len / 30; for i in 0..4800 { let e = (-(i as f32) / 900.0).exp(); thud[s0 + i] = lp.run(rnd()) * 3.0 * e; } }
    let mut fan = vec![0f32; len];
    let mut lp2 = engine::biquad::Biquad::lowpass(FS, 2000.0);
    for (i, v) in fan.iter_mut().enumerate() { *v = lp2.run(rnd()) * if i > len / 4 { 0.03 } else { 0.002 }; }
    for (name, x) in [("Tippen", typing), ("Stöße", thud), ("Lüfter geht an", fan)] {
        let mut d = Denoiser::new();
        let (mut open, mut n) = (0, 0);
        let mut out = 0f32;
        for (i, v) in x.iter().enumerate() { let y = d.run(*v); if i % 480 == 0 { n += 1; if d.is_open() { open += 1 } } out += y * y; }
        println!("{name}: Tor offen {:.1} % der Zeit, durchgelassen {:.1} dBFS", 100.0 * open as f32 / n as f32, db((out / x.len() as f32).sqrt()));
    }
}
