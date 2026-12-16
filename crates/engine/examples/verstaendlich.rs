//! Schätzt, wie verständlich eine verstellte Stimme bleibt, nach dem Vorbild von STOI: In Terzbändern von
//! 150 Hz bis 7,6 kHz wird verglichen, ob der Pegelverlauf (Silben, Laute) nach dem Effekt noch dem Original
//! folgt. 1,0 heißt: jeder Laut kommt genau so an; Tonhöhe und Klangfarbe dürfen sich dabei ändern.
//! Gemessen wird gegen das Verstellen allein (nur Tonhöhe und Klangfarbe), damit man sieht, was der Rest
//! (Verzerrer, Filter, Verdichtung) kostet.
//! Aufruf: cargo run --release --example verstaendlich -- krimi|megafon|heli|funk a.wav [b.wav ...]
//! Umgebung: VERZERRER=0.7 setzt die Stärke des Stimmverzerrers.
use engine::{FS, biquad::Biquad, fx::{VoiceChain, VoiceParams}};
use std::path::Path;

fn read_wav(p: &Path) -> Vec<f32> {
    let b = std::fs::read(p).expect("Datei");
    let mut i = 12;
    let (mut ch, mut rate, mut data) = (1usize, 48_000u32, Vec::new());
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let n = u32::from_le_bytes(b[i + 4..i + 8].try_into().unwrap()) as usize;
        let body = &b[i + 8..(i + 8 + n).min(b.len())];
        if id == b"fmt " { ch = u16::from_le_bytes([body[2], body[3]]) as usize; rate = u32::from_le_bytes(body[4..8].try_into().unwrap()); }
        if id == b"data" { data = body.chunks_exact(2 * ch).map(|f| i16::from_le_bytes([f[0], f[1]]) as f32 / 32768.0).collect(); }
        i += 8 + n + (n & 1);
    }
    assert_eq!(rate, 48_000, "bitte 48 kHz");
    data
}

fn run(p: VoiceParams, x: &[f32]) -> Vec<f32> {
    let mut c = VoiceChain::new();
    c.restart(p);
    let lat = p.latency();
    let mut y: Vec<f32> = x.iter().chain(std::iter::repeat_n(&0.0, lat)).map(|v| c.run(*v, true)).collect();
    y.drain(..lat);
    y
}

const FR: usize = 480;
const SEG: usize = 30;
const BANDS: usize = 18;
fn centre(k: usize) -> f32 { 150.0 * (k as f32 / 3.0).exp2() }

/// Pegelverlauf je Terzband in 10-ms-Schritten. Schwankungen über 20 Hz (Rauheit, Schnarren) werden vorher
/// geglättet: sie färben den Klang, tragen aber keine Silben.
fn envelopes(x: &[f32]) -> Vec<Vec<f32>> {
    (0..BANDS).map(|k| {
        let mut f = [Biquad::bandpass(FS, centre(k), 4.32), Biquad::bandpass(FS, centre(k), 4.32)];
        let mut l = [Biquad::lowpass(FS, 20.0), Biquad::lowpass(FS, 20.0)];
        let y: Vec<f32> = x.iter().map(|v| { let a = f[0].run(*v); let b = f[1].run(a); let c = l[0].run(b * b); l[1].run(c) }).collect();
        y.iter().step_by(FR).map(|v| v.max(0.0).sqrt()).collect()
    }).collect()
}

/// mittlere Übereinstimmung je Band über alle 300-ms-Stücke mit Sprache
fn score(a: &[f32], b: &[f32]) -> Vec<f32> {
    let (ea, eb) = (envelopes(a), envelopes(b));
    let n = ea[0].len().min(eb[0].len());
    let frame: Vec<f32> = (0..n).map(|i| (0..BANDS).map(|k| ea[k][i] * ea[k][i]).sum()).collect();
    let segs: Vec<usize> = (0..n.saturating_sub(SEG)).step_by(SEG / 3).collect();
    let e: Vec<f32> = segs.iter().map(|&s| frame[s..s + SEG].iter().sum()).collect();
    let top = e.iter().cloned().fold(0f32, f32::max);
    let keep: Vec<usize> = segs.iter().zip(&e).filter(|(_, e)| **e > top * 1e-4).map(|(s, _)| *s).collect();
    (0..BANDS).map(|k| {
        let mut sum = 0f32;
        for &s in &keep {
            let (x, y) = (&ea[k][s..s + SEG], &eb[k][s..s + SEG]);
            let (mx, my) = (x.iter().sum::<f32>() / SEG as f32, y.iter().sum::<f32>() / SEG as f32);
            let (mut c, mut vx, mut vy) = (0f32, 0f32, 0f32);
            for i in 0..SEG { let (p, q) = (x[i] - mx, y[i] - my); c += p * q; vx += p * p; vy += q * q; }
            sum += c / (vx * vy).sqrt().max(1e-12);
        }
        sum / keep.len().max(1) as f32
    }).collect()
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let mut p = match a[0].as_str() {
        "krimi" => VoiceParams::CRIME, "krimi-digital" => VoiceParams::CRIME_DIGITAL, "krimi-metall" => VoiceParams::CRIME_METAL, "megafon" => VoiceParams::MEGAPHONE, "heli" => VoiceParams::HELI, "funk" => VoiceParams::RADIO, _ => VoiceParams::CLEAN,
    };
    if let Some(d) = std::env::var("VERZERRER").ok().and_then(|v| v.parse().ok()) { p.device = d; }
    // SETZE="drive=0,compress=0.5": einzelne Werte zum Ausprobieren
    for kv in std::env::var("SETZE").unwrap_or_default().split(',').filter(|s| !s.is_empty()) {
        let (k, v) = kv.split_once('=').expect("name=wert");
        let v: f32 = v.parse().expect("Zahl");
        match k {
            "pitch" => p.pitch = v, "formant" => p.formant = v, "low_cut" => p.low_cut = v, "high_cut" => p.high_cut = v,
            "drive" => p.drive = v, "presence" => p.presence = v, "compress" => p.compress = v, "body" => p.body = v,
            "gain_db" => p.gain_db = v, "device" => p.device = v, _ => panic!("unbekannt: {k}"),
        }
    }
    let shift = VoiceParams { pitch: p.pitch, formant: p.formant, mask: p.mask, ..VoiceParams::CLEAN };
    let (mut ts, mut tf) = (0f32, 0f32);
    for f in &a[1..] {
        let x = read_wav(Path::new(f));
        let s = score(&x, &run(shift, &x));
        let full = score(&x, &run(p, &x));
        let m = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
        println!("{}: nur verstellt {:.3}, ganzer Effekt {:.3}", Path::new(f).file_name().unwrap().to_string_lossy(), m(&s), m(&full));
        print!("   je Band (ganz − verstellt):");
        for k in (0..BANDS).step_by(2) { print!(" {:.0}:{:+.2}", centre(k), full[k] - s[k]); }
        println!();
        ts += m(&s); tf += m(&full);
    }
    let n = (a.len() - 1) as f32;
    println!("GESAMT: nur verstellt {:.3}, ganzer Effekt {:.3}", ts / n, tf / n);
}
