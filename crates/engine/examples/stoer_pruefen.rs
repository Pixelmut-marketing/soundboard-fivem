//! Prüfstand für den Störgeräuschfilter: Trommeln auf dem Tisch, etwas fällt herunter, Tastatur, Mausklicks,
//! jemand redet im Hintergrund. Gemessen wird, was davon durchkommt, allein und während gesprochen wird,
//! und ob die Stimme selbst (auch geflüstert) unversehrt bleibt.
//! Aufruf: cargo run --release --example stoer_pruefen -- sprache.wav fluestern.wav hintergrund.wav [ausgabeordner]
use engine::{FS, biquad::Biquad, denoise::{Denoiser, LATENCY}};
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
fn write_wav(p: &Path, x: &[f32]) {
    let mut b = Vec::new();
    let n = (x.len() * 2) as u32;
    b.extend(b"RIFF"); b.extend((36 + n).to_le_bytes()); b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes()); b.extend(1u16.to_le_bytes()); b.extend(1u16.to_le_bytes());
    b.extend((FS as u32).to_le_bytes()); b.extend((FS as u32 * 2).to_le_bytes()); b.extend(2u16.to_le_bytes()); b.extend(16u16.to_le_bytes());
    b.extend(b"data"); b.extend(n.to_le_bytes());
    for v in x { b.extend(((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()); }
    std::fs::write(p, b).unwrap();
}
fn rms(x: &[f32]) -> f32 { (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt() }
fn db(x: f32) -> f32 { 20.0 * x.max(1e-9).log10() }

struct Rng(u32);
impl Rng {
    fn f(&mut self) -> f32 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 17; self.0 ^= self.0 << 5; self.0 as i32 as f32 / 2.147e9 }
    fn u(&mut self) -> f32 { 0.5 + 0.5 * self.f() }
}

/// Ein Schlag auf die Tischplatte: kurzer Anstoß, dann klingen die Eigenschwingungen des Tisches und des
/// Mikrofonständers ab. Beim Standmikrofon kommt der Schlag auch über den Ständer, deshalb kräftig im Tiefen.
fn hit(out: &mut [f32], at: usize, amp: f32, modes: &[(f32, f32, f32)], click: f32, r: &mut Rng) {
    for &(f, tau, g) in modes {
        let f = f * (1.0 + 0.04 * r.f());
        let n = ((tau * 6.0) * FS) as usize;
        let ph = r.u() * 6.28;
        for i in 0..n {
            if at + i >= out.len() { break }
            let t = i as f32 / FS;
            let att = (i as f32 / 24.0).min(1.0);
            out[at + i] += amp * g * att * (-t / tau).exp() * (6.283 * f * t + ph).sin();
        }
    }
    let mut hp = Biquad::highpass(FS, 2500.0);
    for i in 0..96 { if at + i < out.len() { out[at + i] += amp * click * hp.run(r.f()) * (-(i as f32) / 20.0).exp(); } }
}
const DESK: [(f32, f32, f32); 5] = [(105.0, 0.05, 1.0), (185.0, 0.035, 0.8), (330.0, 0.02, 0.6), (690.0, 0.01, 0.35), (1400.0, 0.004, 0.25)];

fn drumming(len: usize, r: &mut Rng) -> Vec<f32> {
    let mut x = vec![0f32; len];
    let mut t = 2000;
    while t < len {
        // Finger nacheinander, dann kurze Pause
        for _ in 0..4 { let a = 0.05 + 0.08 * r.u(); hit(&mut x, t, a, &DESK, 0.5, r); t += (FS * (0.06 + 0.05 * r.u())) as usize; }
        t += (FS * (0.15 + 0.5 * r.u())) as usize;
    }
    x
}
fn falling(len: usize, r: &mut Rng) -> Vec<f32> {
    let mut x = vec![0f32; len];
    let mut t = 4000;
    while t + 48_000 < len {
        // Aufprall, dann springt es ein paarmal nach, dazu klappert es
        let mut a = 0.25 + 0.15 * r.u();
        let mut gap = 0.16;
        hit(&mut x, t, a, &DESK, 1.2, r);
        let mut s = t;
        for _ in 0..4 { s += (FS * gap) as usize; a *= 0.5; gap *= 0.7; hit(&mut x, s, a, &DESK, 1.5, r); }
        let mut hp = Biquad::highpass(FS, 1800.0);
        for k in 0..18 {
            let c = t + (FS * (0.02 + 0.4 * r.u())) as usize;
            let g = 0.08 * (1.0 - k as f32 / 18.0);
            for i in 0..240 { if c + i < len { x[c + i] += g * hp.run(r.f()) * (-(i as f32) / 40.0).exp(); } }
        }
        t += (FS * (1.6 + 1.5 * r.u())) as usize;
    }
    x
}
fn typing(len: usize, r: &mut Rng) -> Vec<f32> {
    let mut x = vec![0f32; len];
    let mut t = 1000;
    let mut hp = Biquad::highpass(FS, 600.0);
    while t + 2000 < len {
        let a = 0.03 + 0.05 * r.u();
        for i in 0..1200 { let e = if i < 48 { i as f32 / 48.0 } else { (-(i as f32 - 48.0) / 240.0).exp() }; x[t + i] += a * e * hp.run(r.f()); }
        t += (FS * (0.07 + 0.2 * r.u())) as usize;
    }
    x
}
fn clicks(len: usize, r: &mut Rng) -> Vec<f32> {
    let mut x = vec![0f32; len];
    let mut t = 3000;
    let mut hp = Biquad::highpass(FS, 1500.0);
    while t + 500 < len {
        for i in 0..200 { x[t + i] += 0.06 * hp.run(r.f()) * (-(i as f32) / 25.0).exp(); }
        t += (FS * (0.3 + 1.2 * r.u())) as usize;
    }
    x
}
/// Schnaufen ins Mikrofon: Rauschen, das 400 ms an- und abschwillt
fn breathing(len: usize, r: &mut Rng) -> Vec<f32> {
    let mut x = vec![0f32; len];
    let (mut hp, mut lp) = (Biquad::highpass(FS, 500.0), Biquad::lowpass(FS, 3500.0));
    let mut t = 8000;
    while t + 48_000 < len {
        let a = 0.02 + 0.02 * r.u();
        for i in 0..19_200 { x[t + i] += a * (std::f32::consts::PI * i as f32 / 19_200.0).sin().powi(2) * lp.run(hp.run(r.f())); }
        t += (FS * (1.5 + 1.5 * r.u())) as usize;
    }
    x
}
/// Rascheln (Ärmel, Papier): viele winzige helle Knackser in unregelmäßigen Schüben
fn rustling(len: usize, r: &mut Rng) -> Vec<f32> {
    let mut x = vec![0f32; len];
    let mut hp = Biquad::highpass(FS, 2000.0);
    let mut t = 6000;
    while t + 48_000 < len {
        let end = t + (FS * (0.2 + 0.4 * r.u())) as usize;
        let mut c = t;
        while c < end { let a = 0.06 * r.u() * r.u(); for i in 0..96 { x[c + i] += a * hp.run(r.f()) * (-(i as f32) / 25.0).exp(); } c += (FS * 0.012 * r.u()) as usize + 20; }
        t = end + (FS * (0.8 + r.u())) as usize;
    }
    x
}
/// Stuhl quietscht: ein gleitender Ton mit Obertönen, 250 ms
fn squeaking(len: usize, r: &mut Rng) -> Vec<f32> {
    let mut x = vec![0f32; len];
    let mut t = 9000;
    while t + 48_000 < len {
        let (f, a, mut ph) = (700.0 + 900.0 * r.u(), 0.02 + 0.02 * r.u(), 0f32);
        for i in 0..12_000 { let k = i as f32 / 12_000.0; ph += 6.283 * f * (1.0 + 0.3 * k) / FS; x[t + i] += a * (std::f32::consts::PI * k).sin() * (ph.sin() + 0.5 * (2.0 * ph).sin() + 0.3 * (3.0 * ph).sin()); }
        t += (FS * (1.5 + 1.5 * r.u())) as usize;
    }
    x
}
/// Jemand redet im Raum: dumpfer und mit Raumhall, weit vom Mikrofon
fn background(src: &[f32], len: usize) -> Vec<f32> {
    let mut lp = Biquad::lowpass(FS, 3500.0);
    let mut x: Vec<f32> = (0..len).map(|i| lp.run(src[i % src.len()])).collect();
    for (d, g) in [(1100usize, 0.5f32), (2300, 0.35), (3900, 0.25), (6100, 0.15)] { for i in (d..len).rev() { x[i] += x[i - d] * g; } }
    x
}

fn run(x: &[f32]) -> (Vec<f32>, Vec<bool>) {
    // wie im Mischer: Tiefenfilter, dann der Störfilter
    let mut hp = Biquad::highpass(FS, 90.0);
    let mut d = Denoiser::new();
    let mut y = Vec::with_capacity(x.len());
    let mut open = Vec::with_capacity(x.len());
    for v in x.iter().chain(std::iter::repeat(&0.0).take(LATENCY)) { y.push(d.run(hp.run(*v))); open.push(d.is_open()); }
    y.drain(..LATENCY); open.drain(..LATENCY);
    (y, open)
}
fn scale(x: &[f32], target_db: f32) -> Vec<f32> { let g = 10f32.powf((target_db - db(rms(x))) / 20.0); x.iter().map(|v| v * g).collect() }

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let speech = scale(&read_wav(Path::new(&a[0])), -24.0);
    let whisper = scale(&read_wav(Path::new(&a[1])), -38.0);
    let other = read_wav(Path::new(&a[2]));
    let out = a.get(3).map(Path::new);
    let len = speech.len();
    let mut r = Rng(12345);
    let mut room = Rng(777);
    let floor: Vec<f32> = (0..len).map(|_| room.f() * 0.0012).collect();
    let noises: Vec<(&str, Vec<f32>)> = vec![
        ("Trommeln auf dem Tisch", drumming(len, &mut r)),
        ("Etwas fällt herunter", falling(len, &mut r)),
        ("Tastatur", typing(len, &mut r)),
        ("Mausklicks", clicks(len, &mut r)),
        ("Schnaufen", breathing(len, &mut r)),
        ("Rascheln", rustling(len, &mut r)),
        ("Stuhl quietscht", squeaking(len, &mut r)),
        ("Reden im Hintergrund", scale(&background(&other, len), -52.0)),
    ];
    if let Ok(w) = std::env::var("EINZEL") {
        let x: Vec<f32> = if w == "stimme" { speech.iter().zip(&floor).map(|(a, b)| a + b).collect() } else { noises.iter().find(|n| n.0.starts_with(&w)).unwrap().1.iter().zip(&floor).map(|(a, b)| a + b).collect() };
        let (_, open) = run(&x);
        let mut last = false;
        for (i, o) in open.iter().enumerate() { if *o != last { eprintln!("{:7.3} Tor {}", i as f32 / FS, if *o { "auf" } else { "zu" }); last = *o; } }
        return;
    }
    // Stimme allein: was der Filter von ihr übrig lässt (Bezug für alles Weitere)
    let clean: Vec<f32> = speech.iter().zip(&floor).map(|(a, b)| a + b).collect();
    let (ys, _) = run(&clean);
    // Sprechstellen (10-ms-Blöcke mit Stimme) und Pausen
    let blk = 480;
    let peak = speech.chunks(blk).map(rms).fold(0f32, f32::max);
    let talk: Vec<bool> = speech.chunks(blk).map(|c| rms(c) > peak * 0.03).collect();
    let near = |k: usize| (k.saturating_sub(30)..(k + 30).min(talk.len())).any(|j| talk[j]);
    let (mut a_in, mut a_out) = (0f32, 0f32);
    for (k, c) in speech.chunks(blk).enumerate() { if talk[k] { a_in += c.iter().map(|v| v * v).sum::<f32>(); a_out += ys[k * blk..(k * blk + c.len()).min(ys.len())].iter().map(|v| v * v).sum::<f32>(); } }
    // Einsätze nach mindestens 300 ms Pause: wie viel von den ersten 300 ms fehlt
    let (mut on_in, mut on_out, mut ons, mut worst) = (0f32, 0f32, 0, 0f32);
    for k in 30..talk.len() {
        if talk[k] && !talk[k - 30..k].iter().any(|t| *t) {
            let (s, e) = (k * blk - 480, (k * blk + 14400).min(len));
            let i: f32 = speech[s..e].iter().map(|v| v * v).sum(); let o: f32 = ys[s..e].iter().map(|v| v * v).sum();
            on_in += i; on_out += o; ons += 1; worst = worst.min(10.0 * (o / i).log10());
            if std::env::var_os("ONSETS").is_some() { eprintln!("Einsatz {:.3} {:+.1} dB", k as f32 * 0.01, 10.0 * (o / i).log10()); }
        }
    }
    println!("Stimme allein: Pegel nach dem Filter {:+.1} dB, Wortanfänge, erste 300 ms ({ons}) {:+.1} dB, schlechtester {:+.1} dB", 10.0 * (a_out / a_in).log10(), 10.0 * (on_out / on_in).log10(), worst);
    let sp_e: f32 = a_in / talk.iter().filter(|t| **t).count() as f32 / blk as f32;
    // Erst 8 s eigene Stimme (so kennt der Filter ihren Pegel), dann das Eigentliche
    let lead = 8 * FS as usize;
    let primed = |x: &[f32]| -> (Vec<f32>, Vec<bool>) {
        let v: Vec<f32> = clean[..lead].iter().chain(x).copied().collect();
        let (mut y, mut o) = run(&v);
        (y.split_off(lead), o.split_off(lead))
    };
    let (yw, ow) = primed(&whisper.iter().zip(floor.iter().cycle()).map(|(a, b)| a + b).collect::<Vec<_>>());
    let wpk = whisper.chunks(blk).map(rms).fold(0f32, f32::max);
    let wt: Vec<bool> = whisper.chunks(blk).map(|c| rms(c) > wpk * 0.1).collect();
    let wo = wt.iter().enumerate().filter(|(k, t)| **t && ow[k * blk + blk / 2]).count() as f32 / wt.iter().filter(|t| **t).count() as f32;
    for quiet in [-10.0f32, -15.0] {
        let g = 10f32.powf(quiet / 20.0);
        let q: Vec<f32> = speech[lead..].iter().zip(&floor[lead..]).map(|(a, b)| a * g + b).collect();
        let (yq, oq) = primed(&q);
        let tq = &talk[lead / blk..];
        let on = tq.iter().enumerate().filter(|(k, t)| **t && oq.get(k * blk + blk / 2).copied().unwrap_or(false)).count() as f32 / tq.iter().filter(|t| **t).count() as f32;
        let sp: Vec<f32> = speech[lead..].iter().map(|v| v * g).collect();
        println!("Leiser gesprochen ({quiet:+.0} dB): Tor offen bei {:.0} % der Sprechstellen, Pegel {:+.1} dB", on * 100.0, db(rms(&yq)) - db(rms(&sp)));
    }
    println!("Flüstern (nach eigener Stimme): Tor offen bei {:.0} % der Silben, Pegel {:+.1} dB", wo * 100.0, db(rms(&yw)) - db(rms(&whisper)));
    if let Some(o) = out { write_wav(&o.join("stimme.wav"), &ys); }
    println!("{:<24} {:>10} {:>14} {:>14} {:>12}", "Störung", "allein", "Pausen*", "beim Reden*", "Stimme");
    for (name, n) in &noises {
        // allein, nachdem die eigene Stimme bekannt ist
        let x: Vec<f32> = n.iter().zip(&floor).map(|(a, b)| a + b).collect();
        let (y, open) = primed(&x);
        // die erste Sekunde gehört noch zum Reden davor (Haltezeit)
        let (y, open, nn) = (&y[FS as usize..], &open[FS as usize..], &n[FS as usize..]);
        let alone = db(rms(y)) - db(rms(nn));
        let opened = open.iter().filter(|v| **v).count() as f32 / open.len() as f32;
        // zusammen mit Stimme: was kommt zusätzlich zur Stimme heraus (* in dB unter dem Pegel der Stimme)
        let mix: Vec<f32> = clean.iter().zip(n).map(|(a, b)| a + b).collect();
        let (ym, _) = run(&mix);
        let (mut np, mut cp, mut nt, mut ct, mut sv, mut sl) = (0f32, 0, 0f32, 0, 0f32, 0f32);
        for k in 0..talk.len() {
            let s = k * blk; let e = (s + blk).min(len);
            let res: f32 = (s..e).map(|i| (ym[i] - ys[i]).powi(2)).sum();
            if near(k) { nt += res; ct += e - s; } else { np += res; cp += e - s; if std::env::var_os("PAUSE").is_some() && res / ((e - s) as f32) / sp_e > 0.001 { eprintln!("{name} Pause {:.2} s {:.1} dB", k as f32 * 0.01, 10.0 * (res / (e - s) as f32 / sp_e).log10()); } }
            if talk[k] { sv += (s..e).map(|i| ys[i] * ys[i]).sum::<f32>(); sl += (s..e).map(|i| ym[i] * ym[i]).sum::<f32>(); }
        }
        let rel = |e: f32, c: usize| 10.0 * (e / c.max(1) as f32 / sp_e).log10();
        println!("{:<24} {:>7.1} dB {:>11.1} dB {:>11.1} dB {:>9.1} dB   (Tor offen {:.0} %)", name, alone, rel(np, cp), rel(nt, ct), 10.0 * (sl / sv).log10(), opened * 100.0);
        if let Some(o) = out { let f: String = name.chars().filter(|c| c.is_alphanumeric()).collect(); write_wav(&o.join(format!("{f}.wav")), &ym); write_wav(&o.join(format!("{f}-roh.wav")), &mix); }
    }
}
