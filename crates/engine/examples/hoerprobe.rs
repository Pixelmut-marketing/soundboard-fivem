//! Hörproben: schickt eine Sprachaufnahme (WAV, 16 Bit) durch den Mischer, einmal je Stimme.
//! Dazu kommen Maus- und Tischgeräusche, damit sich der Störgeräuschfilter prüfen lässt.
//! Aufruf: cargo run --release --example hoerprobe -- eingabe.wav ausgabeordner
use engine::{FS, fx::VoiceParams, mixer::{Cmd, Settings, mixer}};
use std::{f32::consts::TAU, path::Path};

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
fn write_wav(p: &Path, data: &[f32]) {
    let mut b = Vec::new();
    let n = data.len() as u32 * 2;
    b.extend(b"RIFF"); b.extend((36 + n).to_le_bytes()); b.extend(b"WAVEfmt "); b.extend(16u32.to_le_bytes());
    b.extend(1u16.to_le_bytes()); b.extend(1u16.to_le_bytes()); b.extend(48_000u32.to_le_bytes()); b.extend(96_000u32.to_le_bytes());
    b.extend(2u16.to_le_bytes()); b.extend(16u16.to_le_bytes()); b.extend(b"data"); b.extend(n.to_le_bytes());
    for v in data { b.extend(((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()); }
    std::fs::write(p, b).unwrap();
}
fn rms(x: &[f32]) -> f32 { (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt() }

/// Wortanfänge: wie viel der ersten 60 ms nach einer Pause durchkommt (dB, 0 = alles).
/// `lag` ist die Laufzeit des Ausgangs gegenüber dem Eingang.
fn onsets(input: &[f32], out: &[f32], off: usize, lag: usize) -> (usize, f32) {
    let f = 480;
    let e: Vec<f32> = input.chunks(f).map(|c| c.iter().map(|v| v * v).sum::<f32>() / f as f32).collect();
    let peak = e.iter().cloned().fold(0f32, f32::max);
    let (mut quiet, mut list) = (0, Vec::new());
    for (i, v) in e.iter().enumerate() {
        if *v < peak * 3e-3 { quiet += 1 } else { if quiet >= 12 { list.push(i * f) } quiet = 0 }
    }
    let n = (0.06 * FS) as usize;
    let mut sum = 0f32;
    for &o in &list {
        let a: f32 = input[o.saturating_sub(f)..o + n].iter().map(|v| v * v).sum();
        let b: f32 = out[off + o.saturating_sub(f) + lag..off + o + n + lag].iter().map(|v| v * v).sum();
        sum += 10.0 * (b / a.max(1e-12)).log10();
    }
    (list.len(), sum / list.len().max(1) as f32)
}
fn best_lag(a: &[f32], b: &[f32]) -> usize {
    (0..4000).step_by(8).max_by(|&x, &y| {
        let c = |l: usize| a.iter().zip(&b[l..]).map(|(p, q)| p * q).sum::<f32>();
        c(x).total_cmp(&c(y))
    }).unwrap_or(0)
}

/// Stoß gegen den Tisch, Maus fällt aufs Pad, Maus schabt über den Tisch
fn noises(len: usize) -> (Vec<f32>, Vec<(usize, usize)>) {
    let mut n = vec![0f32; len];
    let mut seed = 1234u32;
    let mut rnd = || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed as i32 as f32 / 2.147e9 };
    let mut spans = Vec::new();
    let mut t = (0.4 * FS) as usize;
    let mut k = 0;
    while t + (FS as usize) < len {
        let start = t;
        match k % 3 {
            0 => for i in 0..(0.35 * FS) as usize { // dumpfer Stoß
                let s = i as f32 / FS;
                n[t + i] += 0.5 * (-s * 18.0).exp() * (TAU * 70.0 * s).sin() + 0.25 * (-s * 120.0).exp() * rnd();
            },
            1 => for i in 0..(0.12 * FS) as usize { // Maus fällt: harter Klick mit Nachhall
                let s = i as f32 / FS;
                n[t + i] += 0.6 * (-s * 60.0).exp() * rnd() + 0.3 * (-s * 30.0).exp() * (TAU * 180.0 * s).sin();
            },
            _ => { // Schaben über den Tisch
                let mut lp = 0f32;
                for i in 0..(0.8 * FS) as usize {
                    let s = i as f32 / FS;
                    let env = (0.5 + 0.5 * (TAU * 6.0 * s).sin()).powi(2) * (s * 4.0).min(1.0) * ((0.8 - s) * 8.0).min(1.0);
                    let x = rnd();
                    lp += (x - lp) * 0.3;
                    n[t + i] += 0.08 * env * (x - lp);
                }
            }
        }
        spans.push((start, start + (0.8 * FS) as usize));
        k += 1;
        t += (1.3 * FS) as usize;
    }
    (n, spans)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let raw = read_wav(Path::new(&a[1]));
    // Alle 1,5 s an der leisesten Stelle eine Pause von 0,6 s einfügen: viele Wortanfänge nach Stille
    let mut input = Vec::new();
    let mut at = 0;
    while at < raw.len() {
        let end = (at + (1.5 * FS) as usize).min(raw.len());
        let cut = if end == raw.len() { end } else {
            (end..(end + 24_000).min(raw.len())).step_by(240).min_by(|&x, &y| {
                let e = |k: usize| raw[k..(k + 480).min(raw.len())].iter().map(|v| v * v).sum::<f32>();
                e(x).total_cmp(&e(y))
            }).unwrap_or(end)
        };
        input.extend(&raw[at..cut]);
        if cut < raw.len() { input.extend(vec![0f32; (0.6 * FS) as usize]) }
        at = cut;
    }
    let dir = Path::new(&a[2]);
    std::fs::create_dir_all(dir).unwrap();
    // 1 s Störgeräusche allein, dann Sprache, dann wieder Störgeräusche
    let pad = (4.0 * FS) as usize;
    let mut x = vec![0f32; pad];
    x.extend(&input);
    x.extend(vec![0f32; pad]);
    let (n, spans) = noises(x.len());
    let quiet: Vec<(usize, usize)> = spans.iter().copied().filter(|&(s, e)| e < pad || s > pad + input.len()).collect();
    let with_noise: Vec<f32> = x.iter().zip(&n).map(|(a, b)| a + b).collect();
    write_wav(&dir.join("0-eingang.wav"), &with_noise);
    let presets = [("1-klar", VoiceParams::CLEAN), ("2-krimi", VoiceParams::CRIME), ("3-heller", VoiceParams::BRIGHT), ("4-dunkler", VoiceParams::DARK),
                   ("5-megafon", VoiceParams::MEGAPHONE), ("6-funk", VoiceParams::RADIO), ("7-heli", VoiceParams::HELI)];
    for (name, p) in presets {
        for gate in [true, false] {
            if !gate && name != "1-klar" { continue }
            let (mut m, mut h) = mixer();
            let _ = h.cmd.push(Cmd::Settings(Settings { gate, ..Default::default() }));
            let _ = h.cmd.push(Cmd::Preset(p));
            let mut y = Vec::with_capacity(with_noise.len());
            for c in with_noise.chunks(240) {
                let (mut o, mut mo) = (vec![0f32; c.len()], vec![[0f32; 2]; c.len()]);
                m.render(c, &mut o, &mut mo);
                y.extend(o);
            }
            let noise_out: f32 = quiet.iter().map(|&(s, e)| rms(&y[s..e.min(y.len())])).fold(0.0, f32::max);
            let noise_in: f32 = quiet.iter().map(|&(s, e)| rms(&with_noise[s..e])).fold(0.0, f32::max);
            let speech = rms(&y[pad..pad + input.len()]);
            let lag = best_lag(&input[..input.len().min(10 * 48_000)], &y[pad..]);
            let (k, onset) = onsets(&input, &y, pad, lag);
            println!("{name:10} Filter {}: Sprache {:.3}, Störgeräusch ohne Sprache {:.4} (Eingang {:.4}), Laufzeit {:.1} ms, {k} Wortanfänge {:+.1} dB",
                if gate { "an " } else { "aus" }, speech, noise_out, noise_in, lag as f32 / 48.0, onset);
            let file = if gate { format!("{name}.wav") } else { format!("{name}-ohne-filter.wav") };
            write_wav(&dir.join(file), &y);
        }
    }
}
