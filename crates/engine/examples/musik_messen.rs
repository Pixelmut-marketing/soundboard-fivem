//! Misst die Fassungen aus musik_fivem: Klangbalance der Musik, Gleichmäßigkeit, was der Codec und
//! FiveMs Filter übrig lassen, und wie deutlich die Stimme beim Reden über der Musik liegt.
use engine::{FS, biquad::Biquad};
use std::path::Path;

fn read(p: &Path) -> Vec<f32> {
    let b = std::fs::read(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    let mut i = 12;
    while i + 8 <= b.len() {
        let n = u32::from_le_bytes(b[i + 4..i + 8].try_into().unwrap()) as usize;
        if &b[i..i + 4] == b"data" { return b[i + 8..(i + 8 + n).min(b.len())].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect() }
        i += 8 + n + (n & 1);
    }
    panic!()
}
fn band(x: &[f32], lo: f32, hi: f32) -> Vec<f32> {
    let mut f = [Biquad::highpass(FS, lo), Biquad::highpass(FS, lo), Biquad::lowpass(FS, hi), Biquad::lowpass(FS, hi)];
    x.iter().map(|v| f.iter_mut().fold(*v, |y, b| b.run(y))).collect()
}
fn db(e: f64) -> f32 { (10.0 * e.max(1e-20).log10()) as f32 }
fn energy(x: &[f32], sel: &dyn Fn(usize) -> bool) -> f64 { x.iter().enumerate().filter(|(i, _)| sel(*i)).map(|(_, v)| (*v as f64).powi(2)).sum::<f64>() }

fn main() {
    let d = std::env::args().nth(1).unwrap();
    let d = Path::new(&d);
    let open: Vec<bool> = std::fs::read(d.join("offen.bin")).unwrap().iter().map(|b| *b != 0).collect();
    let n = open.len();
    // Musikstellen: kein Reden in der Nähe; Redestellen: Mikrofon offen
    let mut near = vec![false; n];
    for i in 0..n { if open[i] { for k in i.saturating_sub(48_000)..(i + 48_000).min(n) { near[k] = true } } }
    let quiet = |i: usize| i > 48_000 && !near[i];
    let talk = |i: usize| open[i];
    let bands = [("Tiefbass <100", 20.0, 100.0), ("Bass 100-250", 100.0, 250.0), ("Grundton 250-1k", 250.0, 1000.0), ("Präsenz 1k-4k", 1000.0, 4000.0), ("Glanz 4k-16k", 4000.0, 16000.0)];
    println!("Klangbalance der Musik ohne Reden (dB relativ zum Gesamtpegel), Gleichmäßigkeit (Streuung der 400-ms-Pegel)");
    for f in ["musik_bisher", "musik_neu", "bisher_ohne_befehl_opus", "bisher_mit_befehl_opus", "neu_ohne_befehl_opus", "neu_mit_befehl_opus"] {
        let x = read(&d.join(format!("{f}.wav")));
        let x = &x[..n.min(x.len())];
        let tot = energy(x, &quiet);
        let mut line = format!("{f:26} {:6.1} dB |", db(tot / (n as f64 / 2.0)));
        for (_, lo, hi) in bands { line += &format!(" {:6.1}", db(energy(&band(x, lo, hi), &quiet) / tot)); }
        // Streuung der 400-ms-Pegel an Musikstellen
        let blk: Vec<f32> = x.chunks(19_200).enumerate().filter(|(k, _)| quiet(k * 19_200) && quiet((k * 19_200 + 19_199).min(n - 1))).map(|(_, c)| db(c.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / c.len() as f64)).collect();
        let mu = blk.iter().sum::<f32>() / blk.len() as f32;
        let sd = (blk.iter().map(|v| (v - mu).powi(2)).sum::<f32>() / blk.len() as f32).sqrt();
        line += &format!(" | Streuung {sd:4.1} dB");
        println!("{line}");
    }
    println!("{:38} {}", "", bands.iter().map(|b| format!("{:>7}", &b.0[..b.0.find(' ').unwrap()])).collect::<String>());
    // Stimme gegen Musik beim Reden, im Sprachband 300-3400 Hz (vor dem Codec)
    let v = band(&read(&d.join("stimme.wav")), 300.0, 3400.0);
    for f in ["musik_bisher", "musik_neu"] {
        let m = band(&read(&d.join(format!("{f}.wav"))), 300.0, 3400.0);
        println!("Stimme über {f}: {:+.1} dB im Sprachband beim Reden", db(energy(&v, &talk) / energy(&m, &talk)));
    }
}
