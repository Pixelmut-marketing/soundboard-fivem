//! Zerlegt eine Aufnahme (z. B. einen echten Hubschrauber) in messbare Eigenschaften:
//! Klangverteilung in Terzbändern, feste Töne, Takt und Form der Schläge je Band, Pumpen und Schwankung.
//! Aufruf: cargo run --release --example klang_analyse -- datei.wav [von_s] [bis_s]
use engine::{FS, biquad::Biquad};
use std::{f32::consts::PI, path::Path};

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
fn db(x: f32) -> f32 { 10.0 * x.max(1e-20).log10() }
fn rms(x: &[f32]) -> f32 { (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt() }

fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 { j ^= bit; bit >>= 1; }
        j |= bit;
        if i < j { re.swap(i, j); im.swap(i, j); }
    }
    let mut len = 2;
    while len <= n {
        let a = -2.0 * PI / len as f32;
        for s in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (wr, wi) = ((a * k as f32).cos(), (a * k as f32).sin());
                let (u, v) = (s + k, s + k + len / 2);
                let (tr, ti) = (re[v] * wr - im[v] * wi, re[v] * wi + im[v] * wr);
                re[v] = re[u] - tr; im[v] = im[u] - ti; re[u] += tr; im[u] += ti;
            }
        }
        len <<= 1;
    }
}
/// Gemitteltes Leistungsspektrum, Fenster `n`
fn spectrum(x: &[f32], n: usize) -> Vec<f32> {
    let mut acc = vec![0f32; n / 2];
    let mut count = 0;
    let w: Vec<f32> = (0..n).map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / n as f32).cos()).collect();
    for s in (0..x.len().saturating_sub(n)).step_by(n / 2) {
        let mut re: Vec<f32> = x[s..s + n].iter().zip(&w).map(|(a, b)| a * b).collect();
        let mut im = vec![0f32; n];
        fft(&mut re, &mut im);
        for k in 0..n / 2 { acc[k] += re[k] * re[k] + im[k] * im[k]; }
        count += 1;
    }
    acc.iter().map(|v| v / count.max(1) as f32).collect()
}

fn band(x: &[f32], lo: f32, hi: f32) -> Vec<f32> {
    let mut f = [Biquad::highpass(FS, lo), Biquad::highpass(FS, lo), Biquad::lowpass(FS, hi), Biquad::lowpass(FS, hi)];
    x.iter().map(|v| { let mut y = *v; for b in f.iter_mut() { y = b.run(y); } y }).collect()
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let mut x = read_wav(Path::new(&a[0]));
    let from = a.get(1).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
    let to = a.get(2).and_then(|v| v.parse::<f32>().ok()).unwrap_or(x.len() as f32 / FS);
    x = x[(from * FS) as usize..((to * FS) as usize).min(x.len())].to_vec();
    println!("Länge {:.1} s, Pegel {:.1} dBFS", x.len() as f32 / FS, 20.0 * rms(&x).max(1e-9).log10());

    // Terzbänder, relativ zum stärksten
    let sp = spectrum(&x, 8192);
    let df = FS / 8192.0;
    let mut bands = Vec::new();
    let mut f = 20.0f32;
    while f < 16_000.0 {
        let (lo, hi) = (f / 2f32.powf(1.0 / 6.0), f * 2f32.powf(1.0 / 6.0));
        let e: f32 = sp.iter().enumerate().filter(|(k, _)| { let ff = *k as f32 * df; ff >= lo && ff < hi }).map(|(_, v)| v).sum();
        bands.push((f, e));
        f *= 2f32.powf(1.0 / 3.0);
    }
    let mx = bands.iter().map(|b| b.1).fold(0f32, f32::max);
    println!("Terzbänder (dB unter dem stärksten):");
    for (f, e) in &bands { print!(" {:.0}:{:.0}", f, db(*e / mx)); }
    println!();

    // Feine Linien bis 3 kHz: Töne, die deutlich über ihrer Umgebung liegen
    let n = 65_536;
    let sp = spectrum(&x, n);
    let df = FS / n as f32;
    let mut peaks = Vec::new();
    for k in 8..(3000.0 / df) as usize {
        let v = sp[k];
        if v < sp[k - 1] || v < sp[k + 1] { continue }
        let w = (k as f32 * 0.08 / 1.0).max(20.0) as usize; // Umgebung ±8 %
        let lo = k.saturating_sub(w); let hi = (k + w).min(sp.len() - 1);
        let mut around: Vec<f32> = sp[lo..hi].to_vec(); around.sort_by(|a, b| a.total_cmp(b));
        let med = around[around.len() / 2];
        let prom = db(v / med);
        if prom > 10.0 { peaks.push((k as f32 * df, prom, db(v))); }
    }
    peaks.sort_by(|a, b| b.1.total_cmp(&a.1));
    println!("Feste Töne (Frequenz, so viel dB über der Umgebung):");
    for p in peaks.iter().take(30) { print!(" {:.1}Hz:+{:.0}", p.0, p.1); }
    println!();

    // Hüllkurven je Band: Taktfrequenz aus dem Spektrum der Hüllkurve, Pumpen, Form eines Schlags
    for (lo, hi) in [(20.0, 120.0), (120.0, 400.0), (400.0, 1200.0), (1200.0, 4000.0), (4000.0, 12000.0)] {
        let y = band(&x, lo, hi);
        let hop = 48; // 1 kHz Hüllkurve
        let env: Vec<f32> = y.chunks(hop).map(rms).collect();
        let m = env.iter().sum::<f32>() / env.len() as f32;
        // Spektrum der Hüllkurve 1..60 Hz
        let en = 16_384.min(env.len().next_power_of_two() / 2);
        let e0: Vec<f32> = env.iter().map(|v| v - m).collect();
        let es = spectrum(&e0, en);
        let edf = 1000.0 / en as f32;
        let mut best = (0.0f32, 0f32);
        let tot: f32 = es[(1.0 / edf) as usize..(60.0 / edf) as usize].iter().sum();
        let mut lines = Vec::new();
        for k in (1.0 / edf) as usize..(60.0 / edf) as usize {
            if es[k] > best.1 { best = (k as f32 * edf, es[k]); }
            if es[k] > es[k - 1] && es[k] >= es[k + 1] && es[k] > 0.02 * tot { lines.push((k as f32 * edf, es[k] / tot)); }
        }
        lines.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut s = env.clone(); s.sort_by(|a, b| a.total_cmp(b));
        let (p10, p90) = (s[s.len() / 10], s[s.len() * 9 / 10]);
        print!("Band {lo:.0}-{hi:.0} Hz: Anteil {:.0} dB, Takt {:.2} Hz, Pumpen 10..90 % {:.1} dB, Taktlinien",
            db(rms(&y).powi(2) / rms(&x).powi(2)), best.0, 20.0 * (p90 / p10.max(1e-9)).log10());
        for l in lines.iter().take(6) { print!(" {:.2}Hz({:.0}%)", l.0, l.1 * 100.0); }
        println!();
        // Form eines Schlags: Hüllkurve über eine Taktperiode gefaltet (nur wenn Takt deutlich)
        if best.0 > 3.0 {
            let per = 1000.0 / best.0;
            let bins = 20;
            let mut fold = vec![(0f32, 0usize); bins];
            for (i, v) in env.iter().enumerate() {
                let ph = (i as f32 / per).fract();
                let b = ((ph * bins as f32) as usize).min(bins - 1);
                fold[b].0 += v; fold[b].1 += 1;
            }
            let f: Vec<f32> = fold.iter().map(|(s, c)| s / *c.max(&1) as f32).collect();
            let fm = f.iter().cloned().fold(0f32, f32::max);
            print!("    Schlagform ({:.0} ms je Schritt):", per / bins as f32);
            for v in &f { print!(" {:.0}", 20.0 * (v / fm).log10()); }
            println!();
        }
    }
    // Wie gleichmäßig ist der Takt? Abstände der Schläge im Band 120-1200 Hz
    let y = band(&x, 120.0, 1200.0);
    let env: Vec<f32> = y.chunks(48).map(rms).collect();
    let mut sm = 0f32;
    let envs: Vec<f32> = env.iter().map(|v| { sm += (v - sm) * 0.3; sm }).collect();
    let mean = envs.iter().sum::<f32>() / envs.len() as f32;
    let mut on = Vec::new();
    let mut last = 0usize;
    for i in 2..envs.len() - 2 {
        if envs[i] > mean * 1.1 && envs[i] >= envs[i - 1] && envs[i] >= envs[i + 1] && envs[i] >= envs[i - 2] && envs[i] >= envs[i + 2] && i - last > 25 { on.push(i); last = i; }
    }
    let d: Vec<f32> = on.windows(2).map(|w| (w[1] - w[0]) as f32).filter(|v| *v < 400.0).collect();
    if !d.is_empty() {
        let m = d.iter().sum::<f32>() / d.len() as f32;
        let sd = (d.iter().map(|v| (v - m).powi(2)).sum::<f32>() / d.len() as f32).sqrt();
        println!("Schlagabstand {:.1} ms ± {:.1} ms ({} Schläge)", m, sd, d.len());
    }
    // Form eines Schlags, an jedem einzelnen Schlag ausgerichtet; dazu, wie verschieden aufeinanderfolgende Schläge sind
    for (lo, hi) in [(30.0, 120.0), (120.0, 400.0), (400.0, 1200.0), (1200.0, 4000.0), (4000.0, 12000.0)] {
        let y = band(&x, lo, hi);
        let env: Vec<f32> = y.chunks(48).map(rms).collect();
        let r = band(&x, 120.0, 1200.0);
        let refe: Vec<f32> = r.chunks(48).map(rms).collect();
        let mut sm = 0f32;
        let refs: Vec<f32> = refe.iter().map(|v| { sm += (v - sm) * 0.25; sm }).collect();
        let mut peaks = Vec::new();
        for i in 45..refs.len() - 95 {
            let w = &refs[i - 40..=i + 40];
            if refs[i] >= w.iter().cloned().fold(0f32, f32::max) { peaks.push(i); }
        }
        let mut shape = vec![0f32; 28];
        for &p in &peaks { for (k, s) in shape.iter_mut().enumerate() { let i = p - 45 + k * 5; *s += env[i..i + 5].iter().sum::<f32>() / 5.0; } }
        let mx = shape.iter().cloned().fold(0f32, f32::max);
        let amps: Vec<f32> = peaks.iter().map(|&p| env[p.saturating_sub(5)..p + 5].iter().cloned().fold(0f32, f32::max)).collect();
        let alt = amps.windows(2).map(|w| (20.0 * (w[1] / w[0].max(1e-9)).log10()).abs()).sum::<f32>() / amps.len().max(2) as f32;
        let gaps: Vec<f32> = peaks.windows(2).map(|w| (w[1] - w[0]) as f32).collect();
        let gm = gaps.iter().sum::<f32>() / gaps.len().max(1) as f32;
        let gsd = (gaps.iter().map(|v| (v - gm).powi(2)).sum::<f32>() / gaps.len().max(1) as f32).sqrt();
        print!("Schlag {lo:.0}-{hi:.0} Hz (-45..+90 ms):");
        for v in &shape { print!(" {:.0}", 20.0 * (v / mx).log10()); }
        println!("  | Abstand {gm:.1}±{gsd:.1} ms, Nachbarn unterscheiden sich um {alt:.1} dB");
    }
    // Pegelverlauf in 5-s-Schritten (Anflug, Vorbeiflug)
    print!("Pegel je 5 s:");
    for c in x.chunks((5.0 * FS) as usize) { print!(" {:.0}", 20.0 * rms(c).max(1e-9).log10()); }
    println!();
}
