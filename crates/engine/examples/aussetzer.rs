//! Sucht Aussetzer beim Verstellen der Stimme: Stellen, an denen die Stimme deutlich klingt (klar periodisch),
//! die Verstellung ihre Tonhöhe aber verliert und auf die Rückfallebene ohne Tonhöhe springt. Dort ändert sich
//! der Klang schlagartig, das hört man als Sprachfehler. Zählt solche Stellen und listet die längsten.
//! Aufruf: cargo run --release --example aussetzer -- a.wav [b.wav ...]
//! Umgebung: KRIMI_ART wie bei krimi_pruefen (nur für die Ausgabedatei), ZEIGEN=1 listet jede Stelle.
use engine::{FS, fx::VoiceParams, pitch::Shifter};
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

const F: usize = 960;
/// Periode, wenn deutlich periodisch (normierte Autokorrelation über 20 ms, 60–400 Hz, kleinste Periode nahe am Besten)
fn period(x: &[f32], s: usize) -> Option<f32> { period_at(x, s, 0.8, 801) }
/// bis 40 Hz hinunter (1200 Samples), weil der verstellte Ausgang tiefer liegt als die Stimme
fn period_at(x: &[f32], s: usize, thr: f32, max: usize) -> Option<f32> {
    if s + F + max > x.len() { return None }
    let mut r = vec![0f32; max + 1];
    let mut best = 0f32;
    for l in 120..=max {
        let (mut c, mut a, mut b) = (0f32, 0f32, 0f32);
        for i in s..s + F { c += x[i] * x[i + l]; a += x[i] * x[i]; b += x[i + l] * x[i + l]; }
        r[l] = c / (a * b).sqrt().max(1e-9);
        best = best.max(r[l]);
    }
    if best <= thr { return None }
    (121..max).find(|&l| r[l] >= 0.92 * best && r[l] >= r[l - 1] && r[l] >= r[l + 1]).map(|l| l as f32)
}
fn clearly_voiced(x: &[f32], s: usize) -> bool { period(x, s).is_some() }

fn main() {
    let p = VoiceParams::CRIME;
    let (mut tv, mut tl, mut tsw, mut tsec, mut tw, mut th) = (0usize, 0usize, 0usize, 0f32, 0usize, 0usize);
    for a in std::env::args().skip(1) {
        let x = read_wav(Path::new(&a));
        let mut sh = Shifter::new();
        sh.ratio = (p.pitch / 12.0).exp2(); sh.formant = (p.formant / 12.0).exp2(); sh.mask = true;
        // je Abschnitt: wie viele Körner mit und ohne erkannte Tonhöhe daraus entstanden
        sh.trace = Some(Vec::new());
        let mut y: Vec<f32> = x.iter().chain(std::iter::repeat_n(&0.0, 4096)).map(|&v| sh.run(v)).collect();
        y.drain(..engine::pitch::LATENCY);
        // FENSTER=1.90,1.96: Körner und Pegel in diesem Zeitraum zeigen
        if let Some((t0, t1)) = std::env::var("FENSTER").ok().and_then(|v| v.split_once(',').map(|(a, b)| (a.parse::<f32>().unwrap(), b.parse::<f32>().unwrap()))) {
            for &(m, v, pp) in sh.trace.as_ref().unwrap() {
                let t = (m - 8192.0) as f32 / FS;
                if t >= t0 && t <= t1 { println!("   Korn bei {t:.4}s {} Periode {:.0} Hz", if v { "mit" } else { "OHNE" }, FS / pp); }
            }
            let (a, b) = ((t0 * FS) as usize, (t1 * FS) as usize);
            for c in (a..b).step_by(240) {
                let e = |z: &[f32]| 10.0 * (z[c..c + 240].iter().map(|v| v * v).sum::<f32>() / 240.0 + 1e-12).log10();
                println!("   {:.4}s: Stimme {:.1} dB, Ausgang {:.1} dB", c as f32 / FS, e(&x), e(&y));
            }
        }
        let ratio = sh.ratio;
        let (mut with, mut without) = (vec![0u32; x.len() / F + 1], vec![0u32; x.len() / F + 1]);
        let mut per: Vec<Vec<f32>> = vec![Vec::new(); x.len() / F + 1];
        for &(m, v, pp) in sh.trace.as_ref().unwrap() {
            // der Shifter zählt ab 8192 (Puffergröße)
            let k = (((m - 8192.0).max(0.0)) as usize / F).min(with.len() - 1);
            if v { with[k] += 1; per[k].push(pp) } else { without[k] += 1 }
        }
        let peak = x.chunks(F).map(|c| c.iter().map(|v| v * v).sum::<f32>()).fold(0f32, f32::max);
        let (mut voiced, mut lost, mut switches, mut wrong, mut heard) = (0, 0, 0, 0, 0);
        let mut runs: Vec<(f32, usize)> = Vec::new();
        let mut run = 0usize;
        let mut prev_ok = true;
        for k in 0..x.len() / F - 1 {
            let s = k * F;
            let e: f32 = x[s..s + F].iter().map(|v| v * v).sum();
            if e < peak * 1e-3 || !clearly_voiced(&x, s) { if run > 0 { runs.push(((s - run * F) as f32 / FS, run)); run = 0; } prev_ok = true; continue }
            voiced += 1;
            // gehört: klingt der Ausgang hier genau um den Faktor verschoben? Sonst ein hörbarer Fehler (andere
            // Tonhöhe, Oktavsprung oder ohne Tonhöhe)
            if let Some(l) = period(&x, s) {
                let want = l / ratio;
                // der Ausgang ist durch die Körner etwas weniger glatt periodisch, daher niedrigere Schwelle
                let got = period_at(&y, s, 0.5, 1201);
                if !got.is_some_and(|o| (o / want - 1.0).abs() < 0.1) {
                    heard += 1;
                    if std::env::var_os("ZEIGEN").is_some() { println!("   {:.2}s: hörbar falsch: {} statt {:.0} Hz", s as f32 / FS, got.map(|o| format!("{:.0} Hz", FS / o)).unwrap_or("ohne Tonhöhe".into()), FS / want); }
                }
            }
            // falsche Tonhöhe: ein Korn mit einer Periode, die mehr als 15 % von der wirklichen abweicht (Oktavfehler)
            if let Some(l) = period(&x, s) {
                if let Some(pp) = per[k].iter().find(|pp| (**pp / l - 1.0).abs() > 0.15) {
                    wrong += 1;
                    if std::env::var_os("ZEIGEN").is_some() { println!("   {:.2}s: falsche Tonhöhe {:.0} statt {:.0} Hz", s as f32 / FS, FS / pp, FS / l); }
                }
            }
            let ok = without[k] == 0;
            if !ok {
                lost += 1; run += 1; if prev_ok { switches += 1; }
                if std::env::var_os("ZEIGEN").is_some() {
                    let before = if k > 0 && clearly_voiced(&x, s - F) { "nach Stimme" } else { "Einsatz" };
                    println!("   {:.2}s: {} Körner mit, {} ohne Tonhöhe, {before}", s as f32 / FS, with[k], without[k]);
                }
            }
            else if run > 0 { runs.push(((s - run * F) as f32 / FS, run)); run = 0; }
            prev_ok = ok;
        }
        let secs = x.len() as f32 / FS;
        println!("{}: deutlich stimmhaft {voiced} × 20 ms, davon ohne erkannte Tonhöhe {lost} ({:.1} %), Sprünge auf die Rückfallebene {switches} ({:.1} pro Minute), falsche Tonhöhe {wrong} ({:.1} %), hörbar falsch {heard} ({:.1} %)",
            Path::new(&a).file_name().unwrap().to_string_lossy(), 100.0 * lost as f32 / voiced.max(1) as f32, switches as f32 * 60.0 / secs, 100.0 * wrong as f32 / voiced.max(1) as f32, 100.0 * heard as f32 / voiced.max(1) as f32);
        tw += wrong; th += heard;
        runs.sort_by(|a, b| b.1.cmp(&a.1));
        if std::env::var_os("ZEIGEN").is_some() || !runs.is_empty() {
            println!("   längste: {}", runs.iter().take(8).map(|(t, n)| format!("{t:.2}s ({} ms)", n * 20)).collect::<Vec<_>>().join(", "));
        }
        tv += voiced; tl += lost; tsw += switches; tsec += secs;
    }
    println!("GESAMT: ohne erkannte Tonhöhe {:.1} % der deutlich stimmhaften Stellen, {:.1} Sprünge pro Minute, falsche Tonhöhe {:.1} %, hörbar falsch {:.1} % ({:.0} pro Minute Sprechen)",
        100.0 * tl as f32 / tv.max(1) as f32, tsw as f32 * 60.0 / tsec, 100.0 * tw as f32 / tv.max(1) as f32, 100.0 * th as f32 / tv.max(1) as f32, th as f32 * 60.0 / (tv as f32 * 0.02));
}
