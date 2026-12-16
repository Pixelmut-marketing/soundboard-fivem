//! Prüft, ob bei einer verstellten Stimme irgendwo die echte Stimme durchkommt.
//! Für jeden 20-ms-Abschnitt mit Stimme wird gemessen, ob der Ausgang noch in der echten Tonhöhe
//! schwingt (Leck) oder unverändert durchgereicht wurde (Konsonanten, Flüstern).
//! Aufruf: cargo run --release --example krimi_pruefen -- datei.wav [weitere.wav ...]
use engine::{FS, fx::{VoiceChain, VoiceParams}, pitch::Shifter};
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

const F: usize = 960;
/// Normierte Autokorrelation des Abschnitts bei `lag`, bestes Ergebnis in ±3 %
fn corr(x: &[f32], s: usize, lag: f32) -> f32 {
    let lo = (lag * 0.97) as usize; let hi = (lag * 1.03).ceil() as usize;
    (lo..=hi).map(|l| {
        if s + F + l > x.len() { return 0.0 }
        let (mut c, mut a, mut b) = (0f32, 0f32, 0f32);
        for i in s..s + F { c += x[i] * x[i + l]; a += x[i] * x[i]; b += x[i + l] * x[i + l]; }
        c / (a * b).sqrt().max(1e-9)
    }).fold(-1.0, f32::max)
}
/// Tonhöhe als Periode in Samples, None wenn stimmlos
fn period(x: &[f32], s: usize) -> Option<f32> {
    let mut best = (0usize, 0f32);
    let mut r = vec![0f32; 801];
    for l in 60..=800 {
        if s + F + l > x.len() { return None }
        let (mut c, mut a, mut b) = (0f32, 0f32, 0f32);
        for i in s..s + F { c += x[i] * x[i + l]; a += x[i] * x[i]; b += x[i + l] * x[i + l]; }
        r[l] = c / (a * b).sqrt().max(1e-9);
        if r[l] > best.1 { best = (l, r[l]); }
    }
    if best.1 < 0.75 { return None }
    // kleinste Periode nahe am Maximum, sonst Oktavfehler
    (60..800).find(|&l| r[l] >= 0.9 * best.1 && r[l] >= r[l - 1] && r[l] >= r[l + 1]).map(|l| l as f32)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // KRIMI_NUR_VERSTELLEN=1: nur die Tonhöhe verstellen, ohne Telefon und Verzerrer, um das Verstellen allein zu messen
    let p = if std::env::var_os("KRIMI_NUR_VERSTELLEN").is_some() {
        VoiceParams { pitch: VoiceParams::CRIME.pitch, formant: VoiceParams::CRIME.formant, mask: 1.0, ..VoiceParams::CLEAN }
    } else {
        // KRIMI_ART=1 oder 2: Digitalchip oder Gehäuse prüfen
        let k = std::env::var("KRIMI_ART").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        VoiceParams { device_kind: k, ..VoiceParams::CRIME }
    };
    let ratio = (p.pitch / 12.0).exp2();
    let lat = p.latency();
    let (mut tv, mut tl, mut tu, mut tn) = (0, 0, 0, 0);
    for a in &args {
        let x = read_wav(Path::new(a));
        let mut c = VoiceChain::new();
        c.restart(p);
        let mut sh = Shifter::new();
        sh.ratio = ratio; sh.formant = (p.formant / 12.0).exp2(); sh.mask = p.mask > 0.5;
        let mut det = Vec::with_capacity(x.len());
        for &v in &x { sh.run(v); det.push(sh.f0()); }
        let mut y: Vec<f32> = x.iter().chain(std::iter::repeat(&0.0).take(lat + F)).map(|&v| c.run(v, true)).collect();
        y.drain(..lat);
        write_wav(&Path::new(a).with_extension("krimi.wav"), &y);
        let peak = x.chunks(F).map(|c| c.iter().map(|v| v * v).sum::<f32>()).fold(0f32, f32::max);
        let (mut voiced, mut leak, mut unvoiced, mut same) = (0, 0, 0, 0);
        let mut where_ = Vec::new();
        for s in (0..x.len().saturating_sub(F + 1700)).step_by(F / 2) {
            let e: f32 = x[s..s + F].iter().map(|v| v * v).sum();
            if e < peak * 1e-3 { continue }
            match period(&x, s) {
                Some(l) => {
                    voiced += 1;
                    let ro = corr(&y, s, l);
                    let rs = corr(&y, s, l / ratio);
                    // Leck: der Ausgang schwingt selbst hörbar mit der echten Periode (±8 %)
                    let out = period(&y, s);
                    let heard = l > 61.0 && out.is_some_and(|o| (o / l - 1.0).abs() < 0.08);
                    if ro > 0.5 && ro > rs + 0.1 && heard { leak += 1; where_.push(format!("{:.2}s({:.0}/{:.0}Hz r{:.2}/{:.2} aus{:.0}Hz)", s as f32 / FS, FS / l, det[s + F / 2], ro, rs, out.map(|v| FS / v).unwrap_or(0.0))); }
                }
                None => {
                    unvoiced += 1;
                    // unverändert durchgereicht? Ausgang deckt sich mit dem Eingang
                    let (mut cc, mut aa, mut bb) = (0f32, 0f32, 0f32);
                    for i in s..s + F { cc += x[i] * y[i]; aa += x[i] * x[i]; bb += y[i] * y[i]; }
                    if cc / (aa * bb).sqrt().max(1e-9) > 0.6 {
                        same += 1;
                        // Wo und wie laut (gegen die lauteste Stelle), damit man nachhören kann, was durchkam
                        if std::env::var_os("KRIMI_ZEIGEN").is_some() { println!("   unverändert bei {:.2}s, {:.0} dB, r {:.2}", s as f32 / FS, 10.0 * (e / peak).log10(), cc / (aa * bb).sqrt().max(1e-9)); }
                    }
                }
            }
        }
        println!("{a}: stimmhaft {voiced}, davon echte Tonhöhe {leak} ({:.1} %); stimmlos {unvoiced}, davon unverändert {same} ({:.1} %)",
            100.0 * leak as f32 / voiced.max(1) as f32, 100.0 * same as f32 / unvoiced.max(1) as f32);
        if !where_.is_empty() { println!("   Lecks bei {}", where_.join(" ")); }
        tv += voiced; tl += leak; tu += unvoiced; tn += same;
    }
    println!("GESAMT: echte Tonhöhe {:.1} %, unverändert {:.1} %", 100.0 * tl as f32 / tv.max(1) as f32, 100.0 * tn as f32 / tu.max(1) as f32);
}
