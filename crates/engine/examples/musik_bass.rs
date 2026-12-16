//! Bassreiche Musik mit Rap über FiveM (mit `setvoiceintent music`, also ohne Rauschfilter und Tiefenfilter):
//! baut ein Stück aus 808-Bass, Kick, Hi-Hats, einer breiten Fläche und Sprechgesang in der Mitte und
//! misst, was die Aufbereitung für den Sprachkanal daraus macht:
//! - Klangbalance je Oktave gegenüber dem einfach nach Mono gemischten Stück (zu viel um 250 Hz klingt dumpf)
//! - Wie deutlich der Sprechgesang ist: Pegelverläufe zwischen 1 und 4 kHz gegen den sauberen Gesang
//! - Wie sauber der Bass ist: Anteil im Bereich 120 bis 500 Hz, den es im Stück nicht gab (Verzerrung)
//! Aufruf: musik_bass <sprechgesang.wav> [ausgabe-ordner]
use engine::{FS, biquad::Biquad, broadcast::{Fold, MusicTx}, db_to_lin, loudness::Loudness};
use std::{f32::consts::TAU, path::Path};

fn read_wav(p: &Path) -> Vec<f32> {
    let b = std::fs::read(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    let (mut i, mut ch) = (12, 1);
    while i + 8 <= b.len() {
        let n = u32::from_le_bytes(b[i + 4..i + 8].try_into().unwrap()) as usize;
        if &b[i..i + 4] == b"fmt " { ch = u16::from_le_bytes(b[i + 10..i + 12].try_into().unwrap()) as usize }
        if &b[i..i + 4] == b"data" {
            return b[i + 8..(i + 8 + n).min(b.len())].chunks_exact(2 * ch).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
        }
        i += 8 + n + (n & 1);
    }
    panic!("kein data-Block")
}
fn write_wav(p: &Path, x: &[f32]) {
    let n = (x.len() * 2) as u32;
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF"); b.extend_from_slice(&(36 + n).to_le_bytes()); b.extend_from_slice(b"WAVEfmt ");
    for v in [16u32] { b.extend_from_slice(&v.to_le_bytes()); }
    for v in [1u16, 1] { b.extend_from_slice(&v.to_le_bytes()); }
    for v in [48_000u32, 96_000] { b.extend_from_slice(&v.to_le_bytes()); }
    for v in [2u16, 16] { b.extend_from_slice(&v.to_le_bytes()); }
    b.extend_from_slice(b"data"); b.extend_from_slice(&n.to_le_bytes());
    for v in x { b.extend_from_slice(&((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()); }
    std::fs::write(p, b).unwrap();
}
fn band(x: &[f32], lo: f32, hi: f32) -> Vec<f32> {
    let mut f = [Biquad::highpass(FS, lo), Biquad::highpass(FS, lo), Biquad::lowpass(FS, hi), Biquad::lowpass(FS, hi)];
    x.iter().map(|v| f.iter_mut().fold(*v, |y, b| b.run(y))).collect()
}
fn energy(x: &[f32]) -> f64 { x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64 }
fn db(e: f64) -> f32 { (10.0 * e.max(1e-20).log10()) as f32 }
/// Pegelverlauf (10 ms) eines Bands
fn env(x: &[f32]) -> Vec<f32> { x.chunks(480).map(|c| (c.iter().map(|v| v * v).sum::<f32>() / c.len() as f32).sqrt()).collect() }
fn corr(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len()) as f32;
    let (ma, mb) = (a.iter().sum::<f32>() / n, b.iter().sum::<f32>() / n);
    let (mut c, mut va, mut vb) = (0f32, 0f32, 0f32);
    for (x, y) in a.iter().zip(b) { c += (x - ma) * (y - mb); va += (x - ma).powi(2); vb += (y - mb).powi(2); }
    c / (va * vb).sqrt().max(1e-12)
}

struct Rng(u32);
impl Rng { fn f(&mut self) -> f32 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 17; self.0 ^= self.0 << 5; self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0 } }

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let rap = read_wav(Path::new(&a[1]));
    let out = a.get(2).map(Path::new);
    let secs = 20.0;
    let len = (secs * FS) as usize;
    let beat = (60.0 / 90.0 * FS) as usize; // 90 BPM
    let mut m = vec![[0f32; 2]; len];
    let mut rng = Rng(0x1234_5678);
    // 808: Sinus mit kurzem Gleiten, Grundtöne 41 bis 55 Hz, lange Ausklingzeit, leicht gesättigt
    let notes = [43.65f32, 43.65, 55.0, 49.0, 41.2, 41.2, 49.0, 36.7];
    let (mut ph, mut ph2) = (0f32, 0f32);
    for i in 0..len {
        let b = i / beat;
        let t = (i % beat) as f32 / FS;
        let f = notes[(b / 2) % notes.len()] * (1.0 + 0.6 * (-t * 30.0).exp());
        ph = (ph + f / FS).fract();
        let bass = (TAU * ph).sin() * (-t * 1.6).exp();
        let bass = (bass * 1.8).tanh() * 0.55;
        // Kick auf 1 und 3 (jeder zweite Schlag), Gleiten 140 → 50 Hz
        let kt = (i % (beat * 2)) as f32 / FS;
        let kf = 50.0 + 90.0 * (-kt * 40.0).exp();
        ph2 = (ph2 + kf / FS).fract();
        let kick = (TAU * ph2).sin() * (-kt * 9.0).exp() * 0.7 + if kt < 0.002 { rng.f() * 0.4 } else { 0.0 };
        // Hi-Hats auf Achteln, leicht nach rechts
        let ht = (i % (beat / 2)) as f32 / FS;
        let hat = rng.f() * (-ht * 60.0).exp() * 0.12;
        // Fläche: zwei verstimmte Sägezähne pro Seite (breit)
        let tt = i as f32 / FS;
        let saw = |f: f32| 2.0 * (tt * f).fract() - 1.0;
        let pad_l = (saw(220.0) + saw(277.2) + saw(329.6)) * 0.02;
        let pad_r = (saw(220.7) + saw(276.6) + saw(330.3)) * 0.02;
        m[i][0] += bass + kick + hat * 0.7 + pad_l;
        m[i][1] += bass + kick + hat + pad_r;
    }
    // Hochpass auf der Fläche spart sich das Stück: die Fläche bleibt rau wie in echten Produktionen
    // Sprechgesang in die Mitte, etwa 3 dB unter dem Beat
    let mut voc = vec![0f32; len];
    for (i, v) in voc.iter_mut().enumerate() { *v = rap[i % rap.len()]; }
    let (mut lm, mut lv) = (Loudness::new(), Loudness::new());
    for (i, v) in m.iter().enumerate() { lm.push(v[0], v[1]); lv.push(voc[i], voc[i]); }
    let gv = db_to_lin(lm.integrated() - 3.0 - lv.integrated());
    for (i, v) in m.iter_mut().enumerate() { voc[i] *= gv; v[0] += voc[i]; v[1] += voc[i]; }
    // wie in der App: -18 LUFS, Regler -2 dB
    let mut ld = Loudness::new();
    for v in &m { ld.push(v[0], v[1]); }
    let g = db_to_lin(-20.0 - ld.integrated());
    for v in m.iter_mut() { v[0] *= g; v[1] *= g; }
    for v in voc.iter_mut() { *v *= g; }

    let plain: Vec<f32> = m.iter().map(|v| (v[0] + v[1]) * 0.5).collect();
    let (mut fold, mut tx) = (Fold::new(), MusicTx::new());
    let proc: Vec<f32> = m.iter().map(|v| tx.run(fold.run(v[0], v[1]), false)).collect();
    println!("Ausgleich am Ende: {:+.1} dB", tx.makeup_db());
    if let Some(o) = out {
        std::fs::create_dir_all(o).unwrap();
        write_wav(&o.join("einfach_mono.wav"), &plain);
        write_wav(&o.join("aufbereitet.wav"), &proc);
    }
    // ab 3 s (Regler eingeschwungen)
    let s = (3.0 * FS) as usize;
    let (pl, pr, vc) = (&plain[s..], &proc[s..], &voc[s..]);
    // gleiche Lautheit für den Vergleich
    let k = (energy(&band(pl, 200.0, 4000.0)) / energy(&band(pr, 200.0, 4000.0))).sqrt() as f32;
    let pr: Vec<f32> = pr.iter().map(|v| v * k).collect();
    print!("Klangbalance gegen einfach Mono (dB):");
    let mut f = 31.5f32;
    while f < 12_000.0 {
        let d = db(energy(&band(&pr, f / 1.414, f * 1.414))) - db(energy(&band(pl, f / 1.414, f * 1.414)));
        print!(" {:.0}Hz {:+.1}", f, d);
        f *= 2.0;
    }
    println!();
    // Bass: 120–500 Hz, was nicht aus dem Stück kommt (Rest nach bestmöglicher Anpassung)
    let (lo_p, lo_r) = (band(pl, 120.0, 500.0), band(&pr, 120.0, 500.0));
    let gain = lo_p.iter().zip(&lo_r).map(|(a, b)| (a * b) as f64).sum::<f64>() / energy(&lo_p) / lo_p.len() as f64;
    let resid: Vec<f32> = lo_p.iter().zip(&lo_r).map(|(a, b)| b - a * gain as f32).collect();
    println!("Tiefmitten 120-500 Hz: fremder Anteil {:.1} dB unter dem Nutzsignal", db(energy(&lo_r)) - db(energy(&resid)));
    // Sprechgesang: Pegelverläufe in fünf Bändern 1–4 kHz
    let mut cp = 0.0; let mut cr = 0.0;
    let edges = [1000.0, 1320.0, 1740.0, 2300.0, 3030.0, 4000.0];
    for w in edges.windows(2) {
        let ev = env(&band(vc, w[0], w[1]));
        cp += corr(&env(&band(pl, w[0], w[1])), &ev);
        cr += corr(&env(&band(&pr, w[0], w[1])), &ev);
    }
    println!("Sprechgesang deutlich (1-4 kHz, 1 = wie allein): einfach Mono {:.3}, aufbereitet {:.3}", cp / 5.0, cr / 5.0);
}
