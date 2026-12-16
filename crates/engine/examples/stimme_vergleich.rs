//! Vermisst den Klang einer Stimme, unabhängig davon, was gesagt wird: Klangverteilung, Bandbreite, feste
//! Resonanzen, Tonhöhe und wie periodisch sie ist, Dynamik, Rauschen in Pausen, Schnarren (Pegelschwankung
//! in schnellem Takt), Nachklang und Spuren grober Digitaltechnik. Schreibt dazu ein Spektrogramm.
//! Aufruf: cargo run --release --example stimme_vergleich -- [--bild ordner] a.wav [b.wav ...]
use engine::{FS, biquad::Biquad};
use realfft::RealFftPlanner;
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
fn db(e: f32) -> f32 { 10.0 * e.max(1e-20).log10() }
fn pct(v: &mut [f32], p: f32) -> f32 { v.sort_by(f32::total_cmp); v[((v.len() - 1) as f32 * p) as usize] }

fn spectra(x: &[f32], n: usize, hop: usize) -> Vec<Vec<f32>> {
    let fft = RealFftPlanner::<f32>::new().plan_fft_forward(n);
    let win: Vec<f32> = (0..n).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos()).collect();
    (0..x.len().saturating_sub(n) / hop).map(|m| {
        let mut b: Vec<f32> = (0..n).map(|i| x[m * hop + i] * win[i]).collect();
        let mut o = fft.make_output_vec();
        fft.process(&mut b, &mut o).unwrap();
        o.iter().map(|c| c.norm_sqr()).collect()
    }).collect()
}

/// YIN auf 8 kHz: Grundton (Hz) und wie periodisch (0 = ganz, 1 = Rauschen)
fn yin(x8: &[f32], at: usize) -> (f32, f32) {
    const W: usize = 240; const T: usize = 160;
    if at + W + T > x8.len() { return (0.0, 1.0) }
    let mut sum = 0.0; let mut best = (0usize, 1f32);
    let mut nd = vec![1f32; T + 1];
    for t in 1..=T {
        let d: f32 = (0..W).map(|i| { let a = x8[at + i] - x8[at + i + t]; a * a }).sum();
        sum += d; nd[t] = d * t as f32 / sum.max(1e-12);
    }
    for t in 16..=T { if nd[t] < best.1 { best = (t, nd[t]) } }
    if let Some(mut t) = (16..=T).find(|&t| nd[t] < 0.25) { while t < T && nd[t + 1] < nd[t] { t += 1 } best = (t, nd[t]) }
    (8000.0 / best.0.max(1) as f32, best.1)
}

fn main() {
    let mut a: Vec<String> = std::env::args().skip(1).collect();
    let pic = if a.first().map(String::as_str) == Some("--bild") { a.remove(0); Some(a.remove(0)) } else { None };
    for f in &a {
        let x = read_wav(Path::new(f));
        let name = Path::new(f).file_stem().unwrap().to_string_lossy().to_string();
        println!("══ {name}  ({:.1} s)", x.len() as f32 / FS);
        // 20-ms-Rahmen: Sprechstellen sind höchstens 30 dB unter den lautesten
        let fr = 960;
        let lv: Vec<f32> = x.chunks(fr).map(|c| db(c.iter().map(|v| v * v).sum::<f32>() / c.len() as f32)).collect();
        let top = { let mut v = lv.clone(); pct(&mut v, 0.95) };
        let sp: Vec<bool> = lv.iter().map(|l| *l > top - 30.0).collect();
        let quiet: Vec<bool> = lv.iter().map(|l| *l < top - 40.0).collect();
        let mut sl: Vec<f32> = lv.iter().zip(&sp).filter(|(_, s)| **s).map(|(l, _)| *l).collect();
        let n_sp = sl.len();
        let (p10, p50, p95) = (pct(&mut sl, 0.1), pct(&mut sl, 0.5), pct(&mut sl, 0.95));
        let pk = x.iter().fold(0f32, |m, v| m.max(v.abs()));
        let sp_rms = db(x.chunks(fr).zip(&sp).filter(|(_, s)| **s).map(|(c, _)| c.iter().map(|v| v * v).sum::<f32>()).sum::<f32>() / (n_sp * fr) as f32);
        println!("Pegel Sprechstellen {sp_rms:.1} dBFS, Spitze {:.1} dBFS (Crest {:.1} dB), 20-ms-Pegel p10/p50/p95 {:.1}/{:.1}/{:.1} (Spanne p10..p95 {:.1} dB), Sprechanteil {:.0} %",
            20.0 * pk.log10(), 20.0 * pk.log10() - sp_rms, p10, p50, p95, p95 - p10, 100.0 * n_sp as f32 / sp.len() as f32);
        let nq = quiet.iter().filter(|q| **q).count();
        if nq > 5 {
            let qe = x.chunks(fr).zip(&quiet).filter(|(_, q)| **q).map(|(c, _)| c.iter().map(|v| v * v).sum::<f32>()).sum::<f32>() / (nq * fr) as f32;
            println!("Pausen ({:.1} s): {:.1} dB unter der Sprache", nq as f32 * 0.02, sp_rms - db(qe));
        } else { println!("Pausen: keine echten (Stille unter -40 dB fehlt)") }

        // Klangverteilung über Sprechstellen, Terzbänder
        let n = 4096;
        let sps = spectra(&x, n, 1200);
        let mut ltas = vec![0f32; n / 2 + 1];
        let mut cnt = 0;
        for (m, s) in sps.iter().enumerate() { if sp.get((m * 1200 + n / 2) / fr).copied().unwrap_or(false) { cnt += 1; for (a, b) in ltas.iter_mut().zip(s) { *a += b } } }
        ltas.iter_mut().for_each(|v| *v /= cnt.max(1) as f32);
        let hz = FS / n as f32;
        let centers = [63.0f32, 80.0, 100.0, 125.0, 160.0, 200.0, 250.0, 315.0, 400.0, 500.0, 630.0, 800.0, 1000.0, 1250.0, 1600.0, 2000.0, 2500.0, 3150.0, 4000.0, 5000.0, 6300.0, 8000.0, 10000.0, 12500.0, 16000.0];
        let bands: Vec<f32> = centers.iter().map(|c| { let (lo, hi) = (c / 2f32.powf(1.0 / 6.0), c * 2f32.powf(1.0 / 6.0)); db((((lo / hz) as usize)..=((hi / hz) as usize).min(n / 2)).map(|k| ltas[k]).sum::<f32>()) }).collect();
        let bm = bands.iter().fold(f32::MIN, |m, v| m.max(*v));
        println!("Terzbänder (dB unter dem stärksten):");
        for (c, b) in centers.iter().zip(&bands) { print!("{}{:>5.0}:{:>5.1}", if *c == 1000.0 { "\n" } else { "" }, c, b - bm); }
        println!();
        // Bandkanten: wo es 10 und 20 dB unter das Mittel der stärksten Bänder fällt
        let edge = |d: f32| {
            let lo = centers.iter().zip(&bands).find(|(_, b)| **b > bm - d).map(|(c, _)| *c).unwrap_or(0.0);
            let hi = centers.iter().zip(&bands).rev().find(|(_, b)| **b > bm - d).map(|(c, _)| *c).unwrap_or(0.0);
            (lo, hi)
        };
        let (e10, e20) = (edge(10.0), edge(20.0));
        let cen = (1..n / 2).map(|k| k as f32 * hz * ltas[k]).sum::<f32>() / ltas[1..n / 2].iter().sum::<f32>();
        println!("Band -10 dB: {:.0}..{:.0} Hz, -20 dB: {:.0}..{:.0} Hz, Schwerpunkt {cen:.0} Hz", e10.0, e10.1, e20.0, e20.1);
        // feste Resonanzen: Spitzen im fein aufgelösten Mittel, die deutlich über ihrer Umgebung (±1/3 Oktave) liegen
        let sm: Vec<f32> = (0..=n / 2).map(|k| db(ltas[k])).collect();
        let mut peaks = Vec::new();
        for k in 8..n / 2 - 8 {
            if sm[k] < sm[k - 1] || sm[k] < sm[k + 1] { continue }
            let f = k as f32 * hz;
            if !(150.0..8000.0).contains(&f) { continue }
            let (lo, hi) = ((k as f32 / 1.26) as usize, ((k as f32 * 1.26) as usize).min(n / 2));
            let mut around: Vec<f32> = (lo..=hi).map(|j| sm[j]).collect();
            let med = pct(&mut around, 0.5);
            if sm[k] - med > 8.0 && sm[k] > db(bm.exp()) - 200.0 { peaks.push((f, sm[k] - med, sm[k])) }
        }
        peaks.sort_by(|a, b| b.2.total_cmp(&a.2));
        print!("Spitzen (Hz, dB über Umgebung):");
        for p in peaks.iter().take(10) { print!(" {:.0}/{:.0}", p.0, p.1) }
        println!();

        // Tonhöhe
        let mut lp = [Biquad::lowpass(FS, 1000.0), Biquad::lowpass(FS, 1000.0)];
        let x8: Vec<f32> = x.iter().map(|v| { let a = lp[0].run(*v); lp[1].run(a) }).step_by(6).collect();
        let (mut f0s, mut aps, mut voiced) = (Vec::new(), Vec::new(), 0);
        for (m, s) in sp.iter().enumerate() {
            if !*s { continue }
            let (f, ap) = yin(&x8, m * 160);
            aps.push(ap);
            if ap < 0.25 { voiced += 1; f0s.push(f) }
        }
        if !f0s.is_empty() {
            let nv = f0s.len();
            println!("Grundton p10/p50/p90 {:.0}/{:.0}/{:.0} Hz, stimmhaft {:.0} % der Sprechstellen, Aperiodik p50 {:.2}",
                pct(&mut f0s, 0.1), pct(&mut f0s, 0.5), pct(&mut f0s, 0.9), 100.0 * voiced as f32 / n_sp as f32, pct(&mut aps, 0.5));
            let _ = nv;
        } else { println!("Grundton: keiner erkennbar, Aperiodik p50 {:.2}", pct(&mut aps, 0.5)) }

        // Schnarren: Hüllkurve der Stimme (300 Hz bis 3,4 kHz), wie stark sie in einem festen Takt schwankt
        let (mut hp, mut lp2) = (Biquad::highpass(FS, 300.0), Biquad::lowpass(FS, 3400.0));
        let mut env = 0f32;
        let mut el = Vec::new();
        for (i, v) in x.iter().enumerate() { let b = lp2.run(hp.run(*v)).abs(); env += (b - env) * 0.02; if i % 24 == 0 { el.push(env) } }
        // 2 kHz Abtastung der Hüllkurve, nur Sprechstellen, 1-s-Stücke
        let m = 2048;
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(m);
        let mut ms = vec![0f32; m / 2 + 1];
        let mut k = 0;
        while k + m <= el.len() {
            let i0 = k * 24 / fr; let i1 = (k + m) * 24 / fr;
            if sp[i0..i1.min(sp.len())].iter().filter(|s| **s).count() * 10 > (i1 - i0) * 8 {
                let mean = el[k..k + m].iter().sum::<f32>() / m as f32;
                let mut b: Vec<f32> = el[k..k + m].iter().enumerate().map(|(i, v)| (v - mean) * (0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / m as f32).cos())).collect();
                let mut o = fft.make_output_vec(); fft.process(&mut b, &mut o).unwrap();
                for (a, c) in ms.iter_mut().zip(&o) { *a += c.norm_sqr() / (mean * mean).max(1e-12) }
            }
            k += m / 2;
        }
        let mhz = 2000.0 / m as f32;
        let base: Vec<f32> = (0..ms.len()).map(|j| db(ms[j])).collect();
        let mut mp: Vec<(f32, f32)> = (((15.0 / mhz) as usize)..((400.0 / mhz) as usize)).filter(|&j| base[j] >= base[j - 1] && base[j] >= base[j + 1])
            .map(|j| { let mut r: Vec<f32> = ((j as f32 / 1.3) as usize..=((j as f32 * 1.3) as usize)).map(|q| base[q]).collect(); (j as f32 * mhz, base[j] - pct(&mut r, 0.5)) })
            .filter(|p| p.1 > 6.0).collect();
        mp.sort_by(|a, b| b.1.total_cmp(&a.1));
        // Tiefe der Pegelschwankung beim stärksten Takt (Anteil der Hüllkurve, 100-ms-Stücke mit Stimme)
        if let Some(&(fm, _)) = mp.first() {
            let mut deps = Vec::new();
            let w = 200;
            for c in (0..el.len().saturating_sub(w)).step_by(w) {
                if !sp.get(c * 24 / fr).copied().unwrap_or(false) { continue }
                let mean = el[c..c + w].iter().sum::<f32>() / w as f32;
                let (mut re, mut im) = (0f32, 0f32);
                for (i, v) in el[c..c + w].iter().enumerate() { let ph = std::f32::consts::TAU * fm * (c + i) as f32 / 2000.0; re += v * ph.cos(); im += v * ph.sin(); }
                deps.push(2.0 * (re * re + im * im).sqrt() / w as f32 / mean.max(1e-9));
            }
            if !deps.is_empty() { println!("Pegelschwankung bei {fm:.1} Hz: Tiefe p50 {:.2}", pct(&mut deps, 0.5)) }
        }
        print!("Schnarren (Takt der Hüllkurve, Hz/dB über Umgebung):");
        for p in mp.iter().take(6) { print!(" {:.1}/{:.0}", p.0, p.1) }
        println!();

        // Digitalspuren: gleiche Nachbarwerte (Halten) und Anzahl verschiedener Werte (Bittiefe)
        let same = x.windows(2).filter(|w| w[0] == w[1] && w[0] != 0.0).count() as f32 / x.len() as f32;
        let mut vals: Vec<i32> = x.iter().map(|v| (v * 32768.0) as i32).collect(); vals.sort(); vals.dedup();
        println!("gleiche Nachbarwerte {:.1} %, verschiedene Werte {}", same * 100.0, vals.len());

        // Nachklang: nach dem Ende einer Sprechstelle, wie schnell es in den nächsten 200 ms abfällt
        let mut dec = Vec::new();
        for i in 3..lv.len().saturating_sub(11) {
            if sp[i - 3..i].iter().all(|s| *s) && lv[i] < lv[i - 1] - 6.0 {
                let fall = lv[i - 1] - lv[i + 10];
                dec.push(fall);
            }
        }
        if !dec.is_empty() { println!("Abfall nach Wortende in 200 ms: p50 {:.0} dB ({} Stellen)", pct(&mut dec, 0.5), dec.len()) }

        // Spektrogramm bis 8 kHz
        if let Some(dir) = &pic {
            let env = |k: &str, d: f32| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
            let (n, hop, fmax) = (env("FFT", 2048.0) as usize, env("HOP", 480.0) as usize, env("FMAX", 8000.0));
            let s = spectra(&x, n, hop);
            let h = 360usize; let w = s.len();
            let hzb = FS / n as f32;
            let mx = s.iter().flat_map(|c| c.iter()).fold(0f32, |m, v| m.max(*v));
            let mut img = vec![0u8; w * h * 4];
            for (xx, c) in s.iter().enumerate() {
                for yy in 0..h {
                    let f = fmax * (h - 1 - yy) as f32 / h as f32;
                    let k = ((f / hzb) as usize).min(n / 2);
                    let v = ((db(c[k] / mx) + 80.0) / 80.0).clamp(0.0, 1.0);
                    let (r, g, b) = (v.powf(0.8), (v * v).powf(1.0), (v.powi(4) * 0.8 + (1.0 - v) * 0.15 * v * 4.0).min(1.0));
                    let p = (yy * w + xx) * 4;
                    img[p] = (r * 255.0) as u8; img[p + 1] = (g * 230.0) as u8; img[p + 2] = (b * 200.0) as u8; img[p + 3] = 255;
                }
            }
            // Linien bei 1, 2, 4 kHz
            for f in [1000.0, 2000.0, 4000.0].into_iter().filter(|f| *f < fmax) { let yy = h - 1 - (f / fmax * h as f32) as usize; for xx in (0..w).step_by(4) { let p = (yy * w + xx) * 4; img[p] = 80; img[p + 1] = 160; img[p + 2] = 255; } }
            std::fs::write(format!("{dir}/{name}_{w}x{h}.rgba"), img).unwrap();
        }
    }
}
