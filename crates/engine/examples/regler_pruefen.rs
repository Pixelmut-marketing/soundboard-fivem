//! Prüft jeden Regler der Feinabstimmung: Ändert er die Stimme hörbar? Echte Sprache durch die Stimmkette,
//! Regler auf links, Mitte, rechts; verglichen mit der Voreinstellung des Effekts.
//! Maß: größte Pegeländerung in einem Terzband (Sprache) und Änderung in den Sprechpausen.
//! Aufruf: regler_pruefen <sprache.wav>
use engine::{FS, biquad::Biquad, fx::{VoiceChain, VoiceParams}, reverb::Reverb};

fn read(p: &str) -> Vec<f32> {
    let b = std::fs::read(p).unwrap();
    let mut i = 12;
    while i + 8 <= b.len() {
        let n = u32::from_le_bytes(b[i + 4..i + 8].try_into().unwrap()) as usize;
        if &b[i..i + 4] == b"data" { return b[i + 8..(i + 8 + n).min(b.len())].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect() }
        i += 8 + n + (n & 1);
    }
    panic!()
}
/// Terzbänder 100 Hz bis 10 kHz: Energie in dB, getrennt nach Sprechen und Pausen
fn bands(x: &[f32], on: &[bool], talk: bool) -> Vec<f32> {
    let mut out = Vec::new();
    let mut f = 100.0f32;
    while f < 10_500.0 {
        let mut b = [Biquad::bandpass(FS, f, 4.3), Biquad::bandpass(FS, f, 4.3)];
        let e: f64 = x.iter().zip(on).map(|(v, o)| { let y = b[0].run(*v); let y = b[1].run(y); if *o == talk { (y as f64).powi(2) } else { 0.0 } }).sum();
        out.push((10.0 * (e + 1e-12).log10()) as f32);
        f *= 2f32.powf(1.0 / 3.0);
    }
    out
}
pub fn diff(a: &[f32], b: &[f32]) -> f32 {
    // Bänder, die in beiden fast leer sind, zählen nicht (60 dB unter dem lautesten)
    let top = a.iter().chain(b).cloned().fold(-200.0, f32::max);
    a.iter().zip(b).filter(|(x, y)| x.max(**y) > top - 60.0).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max)
}

/// Unterschied der Signale selbst (Restsignal gegenüber der Voreinstellung), in dB, nur beim Sprechen
fn resid(y: &[f32], y0: &[f32], on: &[bool]) -> f32 {
    let (mut d, mut e) = (0f64, 0f64);
    for ((a, b), o) in y.iter().zip(y0).zip(on) { if *o { d += ((a - b) as f64).powi(2); e += (*b as f64).powi(2); } }
    (10.0 * (d / e.max(1e-20)).log10()) as f32
}
/// Schwankung der 20-ms-Pegel beim Sprechen (dB): Verdichtung macht sie kleiner
fn spread(y: &[f32], on: &[bool]) -> f32 {
    let v: Vec<f32> = y.chunks(960).zip(on.chunks(960)).filter(|(_, o)| o.iter().all(|x| *x))
        .map(|(c, _)| 10.0 * (c.iter().map(|x| x * x).sum::<f32>() / 960.0 + 1e-12).log10()).filter(|l| *l > -60.0).collect();
    let m = v.iter().sum::<f32>() / v.len() as f32;
    (v.iter().map(|l| (l - m).powi(2)).sum::<f32>() / v.len() as f32).sqrt()
}

fn main() {
    let x = read(&std::env::args().nth(1).unwrap());
    let x: Vec<f32> = x[..(8 * 48_000).min(x.len())].iter().map(|v| v * 1.6).collect();
    // Sprechen: Pegel über -45 dBFS, 200 ms nachgehalten
    let mut on = vec![false; x.len()];
    let mut env = 0f32; let mut hold = 0;
    for (i, v) in x.iter().enumerate() { env = env.max(v.abs()) * 0.999; if env > 0.0056 { hold = 9600 } if hold > 0 { hold -= 1; on[i] = true } }
    let run = |p: VoiceParams| -> Vec<f32> { let mut c = VoiceChain::new(); c.restart(p); x.iter().zip(&on).map(|(v, o)| c.run(*v, *o)).collect() };
    type Set = fn(&mut VoiceParams, f32);
    let sliders: [(&str, f32, f32, Set); 15] = [
        ("Tonhöhe", -12.0, 12.0, |p, v| p.pitch = v), ("Klangfarbe", -8.0, 8.0, |p, v| p.formant = v),
        ("Brustton", 0.0, 1.0, |p, v| p.body = v), ("Lautstärke", -12.0, 12.0, |p, v| p.gain_db = v),
        ("Tiefen abschneiden", 0.0, 1500.0, |p, v| p.low_cut = v), ("Höhen abschneiden", 1200.0, 12000.0, |p, v| p.high_cut = if v >= 12000.0 { 0.0 } else { v }),
        ("Verzerrung", 0.0, 1.0, |p, v| p.drive = v), ("Mitten betonen", 0.0, 1.0, |p, v| p.presence = v),
        ("Stimmverzerrer", 0.0, 1.0, |p, v| p.device = v), ("Hall im Freien", 0.0, 1.0, |p, v| p.space = v),
        ("Verdichtung", 0.0, 1.0, |p, v| p.compress = v), ("Rauschen", 0.0, 1.0, |p, v| p.noise = v),
        ("Funkklick", 0.0, 1.0, |p, v| p.squelch = v), ("Rotor", 0.0, 1.0, |p, v| p.rotor = v),
        ("Trichter", 0.0, 1.0, |p, v| p.horn = v),
    ];
    let presets = [("Krimi", VoiceParams::CRIME), ("Heller", VoiceParams::BRIGHT), ("Dunkler", VoiceParams::DARK),
                   ("Megafon", VoiceParams::MEGAPHONE), ("Funkgerät", VoiceParams::RADIO), ("Helikopter", VoiceParams::HELI)];
    let only = std::env::var("NUR").ok();
    if std::env::var_os("KALIB").is_some() {
        for (name, base) in presets {
            let mut line = format!("{name:11}");
            for c in [0.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 1.0] { let y = run(VoiceParams { compress: c, noise: 0.0, squelch: 0.0, rotor: 0.0, drive: if std::env::var_os("OHNE_DRIVE").is_some() { 0.0 } else { base.drive }, ..base }); line += &format!(" {c}:{:.1}", spread(&y, &on)); }
            let y = run(base);
            let l = |y: &[f32]| { let (mut e, mut n) = (0f64, 0); for (v, o) in y.iter().zip(&on) { if *o { e += (*v as f64).powi(2); n += 1 } } 10.0 * (e / n as f64).log10() };
            line += &format!(" | Pegel {:.1} dB, Schwankung {:.1}, Tiefen {:?}", l(&y), spread(&y, &on), bands(&y, &on, true)[..6].iter().map(|v| v.round() as i32).collect::<Vec<_>>());
            println!("{line}");
        }
        return;
    }
    for (name, base) in presets {
        if only.as_deref().is_some_and(|o| o != name) { continue }
        let y0 = run(base);
        let (t0, p0) = (bands(&y0, &on, true), bands(&y0, &on, false));
        println!("── {name}  (je Wert: Klang beim Sprechen / in Pausen / Restsignal / Pegelschwankung, Voreinst. {:.1})", spread(&y0, &on));
        for (label, lo, hi, set) in sliders {
            let mut cells = String::new();
            let mut ends: Vec<Vec<f32>> = Vec::new();
            for v in [lo, (lo + hi) / 2.0, hi] {
                let mut p = base; set(&mut p, v);
                if p == base { cells += &format!("{:>31}", "(= Voreinst.)"); continue }
                let y = run(p);
                let (t, q) = (bands(&y, &on, true), bands(&y, &on, false));
                let (dt, dp) = (diff(&t, &t0), diff(&q, &p0));
                if v == lo || v == hi { ends.push(t.iter().chain(&q).cloned().collect()); }
                cells += &format!("{:>8.2}: {:4.1}/{:5.1}/{:4.0}/{:4.1}", v, dt, dp, resid(&y, &y0, &on), spread(&y, &on));
            }
            // ganz links gegen ganz rechts (fehlt ein Ende, ist es die Voreinstellung)
            if ends.len() == 1 { ends.push(t0.iter().chain(&p0).cloned().collect()) }
            let span = diff(&ends[0], &ends[1]);
            let flag = if span < 3.0 { format!("  <<< links/rechts nur {span:.1} dB") } else { String::new() };
            println!("  {label:20}{cells}{flag}");
        }
    }
    // Hall und Raumgröße (im Mischer): Raumgröße bei Hall 30 %
    let rv = |wet: f32, size: f32| -> Vec<f32> { let mut r = Reverb::new(); x.iter().map(|v| v + r.run(*v, size) * wet * 2.0).collect() };
    let b0 = rv(0.3, 0.5);
    let (t0, p0) = (bands(&b0, &on, true), bands(&b0, &on, false));
    for s in [0.0, 1.0] { let b = rv(0.3, s); println!("Raumgröße {s}: {:.1}/{:.1}", diff(&bands(&b, &on, true), &t0), diff(&bands(&b, &on, false), &p0)); }
}
