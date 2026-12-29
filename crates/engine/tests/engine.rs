use engine::{calib::*, decode, dynamics::*, fx::*, link::link, loudness::Loudness, mixer::*, pitch, resample::Resampler, stream::*, *};
use std::{f32::consts::TAU, path::PathBuf, sync::Arc, time::Instant};

fn tmp(n: &str) -> PathBuf { let d = std::env::temp_dir().join("sbtest"); std::fs::create_dir_all(&d).unwrap(); d.join(n) }
fn rms(x: &[f32]) -> f32 { (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt() }
/// Pegel einer Frequenz (Goertzel), als Amplitude
fn tone(x: &[f32], f: f32) -> f32 {
    let (mut c, mut s) = (0f64, 0f64);
    for (i, v) in x.iter().enumerate() {
        let w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / x.len() as f64).cos();
        let p = std::f64::consts::TAU * f as f64 * i as f64 / FS as f64;
        c += *v as f64 * w * p.cos(); s += *v as f64 * w * p.sin();
    }
    ((c * c + s * s).sqrt() * 4.0 / x.len() as f64) as f32
}
/// Künstlicher Vokal: Impulse durch Formantfilter
fn vowel(f0: f32, secs: f32) -> Vec<f32> {
    let mut f = [biquad::Biquad::default(); 2];
    f[0].set_peak(FS, 700.0, 4.0, 24.0); f[1].set_peak(FS, 1200.0, 5.0, 18.0);
    let mut lp = biquad::Biquad::lowpass(FS, 1800.0);
    let mut ph = 0.0;
    (0..(secs * FS) as usize).map(|_| { ph += f0 / FS; let x = if ph >= 1.0 { ph -= 1.0; 1.0 } else { 0.0 };
        let y = f[0].run(x); let y = f[1].run(y); lp.run(y) * 0.25 }).collect()
}
fn write_wav(p: &PathBuf, rate: u32, ch: u16, data: &[f32]) {
    let mut b = Vec::new();
    let n = data.len() as u32 * 2;
    b.extend(b"RIFF"); b.extend((36 + n).to_le_bytes()); b.extend(b"WAVEfmt "); b.extend(16u32.to_le_bytes());
    b.extend(1u16.to_le_bytes()); b.extend(ch.to_le_bytes()); b.extend(rate.to_le_bytes()); b.extend((rate * ch as u32 * 2).to_le_bytes());
    b.extend((ch * 2).to_le_bytes()); b.extend(16u16.to_le_bytes()); b.extend(b"data"); b.extend(n.to_le_bytes());
    for v in data { b.extend(((v * 32767.0) as i16).to_le_bytes()); }
    std::fs::write(p, b).unwrap();
}
/// Grundfrequenz per Autokorrelation
fn f0(x: &[f32]) -> f32 {
    let n = 4096;
    let seg = &x[..n + 1400];
    let mut r = vec![0f32; 1400];
    for lag in 59..1400 {
        let (mut c, mut a, mut b) = (0f32, 0f32, 0f32);
        for i in 0..n { c += seg[i] * seg[i + lag]; a += seg[i] * seg[i]; b += seg[i + lag] * seg[i + lag]; }
        r[lag] = c / (a * b).sqrt().max(1e-9);
    }
    // ab dem ersten Nulldurchgang der erste Gipfel nahe am Maximum, sonst Oktavfehler
    let z = (60..1399).find(|&l| r[l] < 0.3).unwrap_or(60);
    let mx = r[z..].iter().fold(0f32, |m, v| m.max(*v));
    let lag = (z..1399).find(|&l| r[l] >= 0.97 * mx && r[l] >= r[l - 1] && r[l] >= r[l + 1]).unwrap_or(1);
    FS / lag as f32
}
/// Größter Sprung der zweiten Differenz, ein Maß für Knackser
fn click(x: &[f32]) -> f32 { x.windows(3).map(|w| (w[0] - 2.0 * w[1] + w[2]).abs()).fold(0.0, f32::max) }

#[test]
fn lautheit_referenz() {
    // EBU Tech 3341: 997 Hz, -23 dBFS Spitze, beide Kanäle -> -23 LUFS
    let a = 10f32.powf(-23.0 / 20.0);
    let mut l = Loudness::new();
    for i in 0..48_000 * 20 { let v = a * (TAU * 997.0 * i as f32 / FS % TAU).sin(); l.push(v, v); }
    let r = l.integrated();
    assert!((r + 23.0).abs() < 0.2, "{r}");
}

#[test]
fn begrenzer_haelt_grenze() {
    let mut l: Limiter<1> = Limiter::new(-1.5);
    let c = db_to_lin(-1.5);
    let mut seed = 7u32;
    let mut mx = 0f32;
    for i in 0..480_000 {
        seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5;
        let burst = if (i / 4000) % 3 == 0 { 4.0 } else { 0.5 };
        let y = l.run([seed as i32 as f32 / 2147483648.0 * burst])[0];
        mx = mx.max(y.abs());
    }
    assert!(mx <= c * 1.0001, "{mx} > {c}");
    // Unter der Grenze unverändert, nur verzögert
    let mut l: Limiter<1> = Limiter::new(-1.5);
    let x: Vec<f32> = (0..9600).map(|i| 0.5 * (TAU * 300.0 * i as f32 / FS).sin()).collect();
    let y: Vec<f32> = x.iter().map(|v| l.run([*v])[0]).collect();
    for i in 1000..9000 { assert!((y[i] - x[i + 1 - LOOKAHEAD]).abs() < 1e-5, "{i}"); }
}

#[test]
fn tonhoehe_stimmt() {
    for base in [90.0f32, 120.0, 180.0, 240.0] {
        for st in [-7.0f32, -4.0, 5.0] {
            let x = vowel(base, 2.0);
            let mut s = pitch::Shifter::new();
            s.ratio = (st / 12.0).exp2(); s.formant = (st * 0.5 / 12.0).exp2();
            let y: Vec<f32> = x.iter().map(|v| s.run(*v)).collect();
            let got = f0(&y[48_000..]);
            let want = base * s.ratio;
            let lvl = lin_to_db(rms(&y[48_000..]) / rms(&x[48_000..]));
            println!("f0 {base} {st:+} HT: {got:.1} Hz (soll {want:.1}), Pegel {lvl:+.1} dB");
            assert!((got / want - 1.0).abs() < 0.03, "{base} {st}: {got} statt {want}");
            assert!(lvl.abs() < 6.0, "Pegel {lvl}");
        }
    }
}

#[test]
fn krimi_laesst_die_echte_stimme_nie_durch() {
    // Geprüft wird das Verstellen selbst; Telefon und Verzerrer kämen ohnehin erst danach
    let full = VoiceParams::CRIME;
    let p = VoiceParams { pitch: full.pitch, formant: full.formant, mask: full.mask, ..VoiceParams::CLEAN };
    let lat = p.latency();
    let run_with = |p: VoiceParams, x: &[f32]| -> Vec<f32> {
        let mut c = VoiceChain::new();
        c.restart(p);
        let mut y: Vec<f32> = x.iter().chain(std::iter::repeat(&0.0).take(lat)).map(|v| c.run(*v, true)).collect();
        y.drain(..lat);
        y
    };
    let run = |x: &[f32]| run_with(p, x);
    let same = |x: &[f32], y: &[f32]| {
        let (mut c, mut a, mut b) = (0f32, 0f32, 0f32);
        for (p, q) in x.iter().zip(y) { c += p * q; a += p * p; b += q * q; }
        c / (a * b).sqrt().max(1e-9)
    };
    // Tiefe Männerstimme am Satzende: 64 Hz lag früher unter der Erkennung und kam unverändert durch
    let x = vowel(64.0, 2.0);
    let y = run(&x);
    let got = f0(&y[48_000..]);
    let want = 64.0 * (p.pitch / 12.0).exp2();
    println!("krimi tiefe Stimme: {got:.1} Hz (soll {want:.1})");
    assert!((got / want - 1.0).abs() < 0.04, "tiefe Stimme: {got} statt {want}");
    // Flüstern und Hauchlaute: ohne Tonhöhe, trotzdem verstellt statt durchgereicht
    let mut seed = 77u32;
    let mut f = [biquad::Biquad::default(); 2];
    f[0].set_peak(FS, 900.0, 3.0, 18.0); f[1].set_peak(FS, 2400.0, 4.0, 14.0);
    let x: Vec<f32> = (0..96_000).map(|_| { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5;
        let n = seed as i32 as f32 / 2.147e9 * 0.05; let a = f[0].run(n); f[1].run(a) }).collect();
    let y = run(&x);
    let (s, e) = (24_000, 90_000);
    let r = same(&x[s..e], &y[s..e]);
    let lvl = lin_to_db(rms(&y[s..e]) / rms(&x[s..e]));
    println!("krimi Flüstern: Übereinstimmung mit dem Original {r:.2}, Pegel {lvl:+.1} dB");
    assert!(r.abs() < 0.2, "Flüstern kommt unverändert durch: {r}");
    assert!(lvl > -9.0, "Flüstern verschluckt: {lvl}");
    // auch mit jeder Art Stimmverzerrer bleibt Flüstern hörbar und verstellt
    for full in [full, VoiceParams::CRIME_DIGITAL, VoiceParams::CRIME_METAL, VoiceParams::CRIME_FEMALE, VoiceParams::CRIME_METAL_FEMALE] {
        let y = run_with(full, &x);
        let (r, lvl) = (same(&x[s..e], &y[s..e]), lin_to_db(rms(&y[s..e]) / rms(&x[s..e])));
        println!("krimi ganz (Art {}), Flüstern: Übereinstimmung {r:.2}, Pegel {lvl:+.1} dB", full.device_kind);
        assert!(r.abs() < 0.2 && lvl > -9.0, "Flüstern mit ganzer Kette: {r} {lvl}");
    }
    // Wortanfänge: kurze Silben mit Pausen, keine einzige darf mit der echten Tonhöhe beginnen
    let mut x = vec![0f32; 0];
    for _ in 0..12 { x.extend(vowel(220.0, 0.18)); x.extend(vec![0.0; 9_600]); }
    let y = run(&x);
    let mut worst = -99f32;
    for k in 0..12 {
        let s = k * (8_640 + 9_600);
        let seg = &y[s..s + 2_400];
        // Anteil der echten Tonhöhe (220 Hz) gegen die verschobene in den ersten 50 ms. Nur Teiltöne, die
        // nicht zusammenfallen: bei einer Quinte tiefer wäre der dritte verschobene der zweite echte, bei einer
        // Quarte der vierte verschobene der dritte echte. Darum je zwei Teiltöne, die keinem der anderen nahe sind.
        let m = (p.pitch / 12.0).exp2();
        let apart = |f: f32, g: f32| (1..=8).all(|j| ((j as f32 * g) / f - 1.0).abs() > 0.04);
        let rp: Vec<f32> = (1..=4).map(|k| k as f32 * 220.0).filter(|&f| apart(f, 220.0 * m)).take(2).collect();
        let mp: Vec<f32> = (1..=4).map(|k| k as f32 * 220.0 * m).filter(|&f| apart(f, 220.0)).take(2).collect();
        assert_eq!((rp.len(), mp.len()), (2, 2));
        let real = |x: &[f32]| rp.iter().map(|&f| tone(x, f)).sum::<f32>();
        let moved = |x: &[f32]| mp.iter().map(|&f| tone(x, f)).sum::<f32>();
        let st = &y[s + 4_800..s + 7_200];
        let steady = lin_to_db(real(st) / moved(st).max(1e-9));
        let (real, moved) = (real(seg), moved(seg));
        println!("  Silbe {k}: {:+.1} dB, später {steady:+.1} dB", lin_to_db(real / moved.max(1e-9)));
        worst = worst.max(lin_to_db(real / moved.max(1e-9)));
    }
    println!("krimi Wortanfänge: echte Tonhöhe höchstens {worst:+.1} dB gegen die verstellte");
    assert!(worst < -6.0, "Wortanfang mit echter Stimme: {worst} dB");
    // Dasselbe mit der Fassung für weibliche Stimmen, deren Abstand nicht fest ist. Gemessen werden die
    // Stimmstöße (Hüllkurve, unabhängig vom Klang des Mundraums): Wiederholen sie sich im Abstand der echten oder
    // der verstellten Periode? 1 = genau, 0 oder negativ = gar nicht.
    let pulses = |x: &[f32]| -> Vec<f32> {
        let mut l = [biquad::Biquad::lowpass(FS, 400.0); 2];
        x.iter().map(|v| { let a = l[0].run(v.abs()); l[1].run(a) }).collect()
    };
    let period = |x: &[f32], hz: f32| {
        let m = x.iter().sum::<f32>() / x.len() as f32;
        let x: Vec<f32> = x.iter().map(|v| v - m).collect();
        let c = (FS / hz) as usize;
        (c - c / 40..=c + c / 40).map(|l| {
            let (a, b) = (&x[..x.len() - l], &x[l..]);
            a.iter().zip(b).map(|(p, q)| p * q).sum::<f32>() / (energy(a) * energy(b)).sqrt().max(1e-12)
        }).fold(-1.0, f32::max)
    };
    for real in [185.0f32, 196.0, 220.0, 262.0] {
        let mut x = vec![0f32; 0];
        for _ in 0..12 { x.extend(vowel(real, 0.18)); x.extend(vec![0.0; 9_600]); }
        let (y, x) = (pulses(&run_with(VoiceParams { female: true, ..p }, &x)), pulses(&x));
        let (mut plain, mut worst, mut weak) = (1f32, -1f32, 1f32);
        for k in 0..12 {
            let at = k * 18_240 + 480..k * 18_240 + 3_360;
            plain = plain.min(period(&x[at.clone()], real));
            worst = worst.max(period(&y[at.clone()], real));
            weak = weak.min(period(&y[at], engine::pitch::HOME * (p.pitch / 12.0).exp2()));
        }
        println!("krimi Wortanfänge {real} Hz: echte Tonhöhe höchstens {worst:.2} (unverstellt {plain:.2}), verstellte mindestens {weak:.2}");
        assert!(plain > 0.8, "das Maß erkennt die echte Stimme nicht: {plain}");
        assert!(worst < 0.3 && weak > worst, "Wortanfang mit echter Stimme: {real} Hz, {worst} {weak}");
    }
}

/// Die Krimi-Fassungen für weibliche Stimmen verstellen tiefe Stimmen genau um den Regler, hohe holen sie vorher in
/// die Lage einer Männerstimme.
#[test]
fn krimi_holt_hohe_stimmen_in_die_maennerlage() {
    for full in [VoiceParams::CRIME_FEMALE, VoiceParams::CRIME_METAL_FEMALE] {
        // ohne Schnarren, das absichtlich jede zweite Periode schwächt
        let p = VoiceParams { device: 0.0, ..full };
        let low = (p.pitch / 12.0).exp2();
        // (230 Hz fehlt: Bei diesem künstlichen Vokal trifft dort der dritte Teilton genau den Formanten, und die
        // Erkennung liest eine Quinte zu hoch. Echte Stimmen klingen nie so scharf.)
        for real in [85.0f32, 100.0, 120.0, 145.0, 190.0, 200.0, 220.0, 250.0, 280.0] {
            let x = vowel(real, 1.5);
            let mut c = VoiceChain::new();
            c.restart(p);
            let y: Vec<f32> = x.iter().map(|v| c.run(*v, true)).collect();
            let got = f0(&y[36_000..]);
            let want = if real <= 145.0 { real * low } else { engine::pitch::HOME * low };
            println!("krimi {real} Hz: {got:.1} Hz (soll {want:.1})");
            assert!((got / want - 1.0).abs() < 0.05, "{real}: {got} statt {want}");
            // gleich laut und ohne Aussetzer
            let lvl = lin_to_db(rms(&y[36_000..]) / rms(&x[36_000..]));
            let min = y[36_000..].chunks(2_400).map(rms).fold(f32::MAX, f32::min);
            assert!(lvl.abs() < 6.0 && min > 0.5 * rms(&y[36_000..]), "{real}: Pegel {lvl} dB, leiseste Stelle {min}");
        }
    }
    // Erster Laut zu hoch (Quietscher), dann eine Männerstimme: nach kurzer Zeit wieder genau beim Regler
    {
        let p = VoiceParams { device: 0.0, ..VoiceParams::CRIME_FEMALE };
        let mut c = VoiceChain::new();
        c.restart(p);
        let mut x = vowel(220.0, 0.1);
        x.extend(vowel(100.0, 1.4));
        let y: Vec<f32> = x.iter().map(|v| c.run(*v, true)).collect();
        let (got, want) = (f0(&y[36_000..]), 100.0 * (p.pitch / 12.0).exp2());
        println!("krimi nach Quietscher: {got:.1} Hz (soll {want:.1})");
        assert!((got / want - 1.0).abs() < 0.03, "{got} statt {want}");
    }
    // Alle Reglerstellungen mit hoher Stimme: kein Absturz, nichts läuft davon
    for pitch in [-12.0f32, -5.0, -1.0, 0.0, 6.0] {
        for formant in [-12.0f32, 0.0, 12.0] {
            let mut c = VoiceChain::new();
            c.restart(VoiceParams { pitch, formant, ..VoiceParams::CRIME_FEMALE });
            let pk = vowel(260.0, 0.5).iter().map(|v| c.run(*v, true).abs()).fold(0f32, f32::max);
            assert!(pk.is_finite() && pk < 2.0, "{pitch} {formant}: {pk}");
        }
    }
    // Andere Effekte bleiben beim festen Abstand
    for p in [VoiceParams::DARK, VoiceParams::BRIGHT, VoiceParams { device: 0.0, ..VoiceParams::CRIME }, VoiceParams { device: 0.0, ..VoiceParams::CRIME_METAL }] {
        let mut c = VoiceChain::new();
        c.restart(p);
        let y: Vec<f32> = vowel(220.0, 1.5).iter().map(|v| c.run(*v, true)).collect();
        let (got, want) = (f0(&y[36_000..]), 220.0 * (p.pitch / 12.0).exp2());
        assert!((got / want - 1.0).abs() < 0.03, "{got} statt {want}");
    }
}

#[test]
fn presets_sind_sauber() {
    // Alle Presets: endlich, hörbar, nicht übersteuert, still bei Stille (gemessen, wenn Pegelautomatik
    // und Verdichtung eingeschwungen sind)
    let x = vowel(130.0, 5.0);
    for (n, p) in [("klar", VoiceParams::CLEAN), ("krimi", VoiceParams::CRIME), ("krimi digital", VoiceParams::CRIME_DIGITAL), ("krimi metall", VoiceParams::CRIME_METAL),
                   ("krimi telefon weiblich", VoiceParams::CRIME_FEMALE), ("krimi normal weiblich", VoiceParams::CRIME_METAL_FEMALE), ("heller", VoiceParams::BRIGHT), ("dunkler", VoiceParams::DARK), ("megafon", VoiceParams::MEGAPHONE), ("funk", VoiceParams::RADIO), ("heli", VoiceParams::HELI)] {
        let mut lev = Leveler::new(TARGET_LUFS);
        let mut c = VoiceChain::new();
        c.restart(p);
        let y: Vec<f32> = x.iter().map(|v| { let v = lev.run(*v, true); c.run(v, true) }).collect();
        assert!(y.iter().all(|v| v.is_finite()));
        let mut l = Loudness::new();
        for v in &y[144_000..] { l.push(*v, *v); }
        let lu = l.integrated();
        let pk = y[144_000..].iter().fold(0f32, |m, v| m.max(v.abs()));
        println!("{n:8} {lu:6.1} LUFS, Spitze {pk:.2}");
        assert!((-26.0..-10.0).contains(&lu), "{n}: {lu} LUFS");
        let mut t = Vec::new();
        for _ in 0..96_000 { t.push(c.run(0.0, false)); }
        if p.rotor == 0.0 { assert!(rms(&t[72_000..]) < 1e-3, "{n} rauscht bei Stille: {}", rms(&t[72_000..])); }
    }
}

#[test]
fn resampler_qualitaet() {
    for (rin, f) in [(44_100u32, 1000.0f32), (44_100, 10_000.0), (96_000, 1000.0)] {
        let k = rin as f64 / RATE as f64;
        let mut r: Resampler<1> = Resampler::new(64, k);
        let mut i = 0;
        let mut y = Vec::new();
        while y.len() < 48_000 {
            let o = r.next(k, || { i += 1; Some([0.5 * (std::f64::consts::TAU * f as f64 * i as f64 / rin as f64).sin() as f32]) });
            y.push(o.unwrap()[0]);
        }
        let y = &y[1000..];
        // Sinus per Ausgleichsrechnung abziehen, der Rest ist der Fehler
        let w = std::f64::consts::TAU * f as f64 / FS as f64;
        let (mut ss, mut cc, mut sc, mut ys, mut yc) = (0f64, 0f64, 0f64, 0f64, 0f64);
        for (i, v) in y.iter().enumerate() {
            let (s, c) = (w * i as f64).sin_cos();
            ss += s * s; cc += c * c; sc += s * c; ys += *v as f64 * s; yc += *v as f64 * c;
        }
        let det = ss * cc - sc * sc;
        let (p, q) = ((ys * cc - yc * sc) / det, (yc * ss - ys * sc) / det);
        let a = (p * p + q * q).sqrt();
        let res = (y.iter().enumerate().map(|(i, v)| { let (s, c) = (w * i as f64).sin_cos(); (*v as f64 - p * s - q * c).powi(2) }).sum::<f64>() / y.len() as f64).sqrt();
        let db = 20.0 * (res / (a / 2f64.sqrt())).log10();
        println!("{rin} Hz, {f} Hz: Amplitude {a:.4}, Restfehler {db:.1} dB");
        assert!((a - 0.5).abs() < 0.005);
        assert!(db < -80.0);
    }
}

#[test]
fn takt_drift_ohne_knackser() {
    // Zwei Geräte, die 300 ppm auseinanderlaufen, über 5 Minuten, mit schwankenden Blöcken
    for ppm in [-300.0f64, 0.0, 300.0] {
        let (mut tx, mut rx) = link::<1>(48_000, 48_000, 14.0);
        let rate_in = 48_000.0 * (1.0 + ppm * 1e-6);
        let (mut made, mut t) = (0u64, 0.0f64);
        let mut y = Vec::new();
        let mut out = [[0f32; 1]; 256];
        let mut seed = 3u32;
        while y.len() < 48_000 * 300 {
            seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5;
            t += 256.0 / 48_000.0;
            let jitter = (seed % 1000) as f64 / 1000.0 * 0.003;
            let due = ((t - jitter).max(0.0) * rate_in / 480.0) as u64 * 480;
            while made < due { tx.push([0.5 * (std::f64::consts::TAU * 440.0 * made as f64 / rate_in).sin() as f32]); made += 1; }
            rx.read(&mut out);
            y.extend(out.iter().map(|o| o[0]));
        }
        let u = rx.stats.underruns.load(std::sync::atomic::Ordering::Relaxed);
        let o = rx.stats.overruns.load(std::sync::atomic::Ordering::Relaxed);
        let tail = &y[48_000 * 5..];
        let smooth = 0.5 * (TAU * 440.0 / FS).powi(2);
        println!("{ppm:+} ppm: Aussetzer {u}, Überläufe {o}, Knackmaß {:.2} (1 = perfekt)", click(tail) / smooth);
        assert_eq!((u, o), (0, 0));
        assert!(click(tail) < smooth * 1.5);
    }
}

#[test]
fn geraete_mit_grossen_happen() {
    // VB-CABLE und Bluetooth liefern oft in großen Paketen. Nach kurzer Eingewöhnung darf nichts mehr abreißen.
    for (chunk_in, chunk_out) in [(480usize, 256usize), (2048, 256), (4096, 441), (7168, 480), (480, 2048)] {
        let (mut tx, mut rx) = link::<1>(48_000, 44_100, 14.0);
        let mut y = Vec::new();
        let mut out = vec![[0f32; 1]; chunk_out];
        let (mut made, mut read) = (0u64, 0u64);
        let (mut u0, mut o0) = (0, 0);
        while y.len() < 44_100 * 60 {
            // Zeit läuft in Schritten des Lesers; der Schreiber liefert, sobald ein Paket voll ist
            read += chunk_out as u64;
            let due = (read as f64 * 48_000.0 / 44_100.0) as u64 / chunk_in as u64 * chunk_in as u64 + chunk_in as u64;
            while made < due { tx.push([0.5 * (std::f64::consts::TAU * 440.0 * made as f64 / 48_000.0).sin() as f32]); made += 1; }
            rx.read(&mut out);
            y.extend(out.iter().map(|o| o[0]));
            if y.len() == 44_100 * 10 / chunk_out * chunk_out {
                u0 = rx.stats.underruns.load(std::sync::atomic::Ordering::Relaxed);
                o0 = rx.stats.overruns.load(std::sync::atomic::Ordering::Relaxed);
            }
        }
        let u = rx.stats.underruns.load(std::sync::atomic::Ordering::Relaxed) - u0;
        let o = rx.stats.overruns.load(std::sync::atomic::Ordering::Relaxed) - o0;
        let tail = &y[44_100 * 10..];
        let smooth = 0.5 * (TAU * 440.0 / 44_100.0).powi(2);
        println!("Pakete {chunk_in}/{chunk_out}: Aussetzer {u}, Überläufe {o}, Knackmaß {:.2}, Vorrat {:.0} ms", click(tail) / smooth, rx.latency_ms());
        assert_eq!((u, o), (0, 0));
        assert!(click(tail) < smooth * 1.5);
    }
}

#[test]
fn import_und_wiedergabe() {
    let (src, dst) = (tmp("a.wav"), tmp("a.sbc"));
    let secs = 3.0;
    let d: Vec<f32> = (0..(44_100.0 * secs) as usize).flat_map(|i| { let v = 0.05 * (std::f64::consts::TAU * 500.0 * i as f64 / 44_100.0).sin() as f32; [v, v] }).collect();
    write_wav(&src, 44_100, 2, &d);
    let info = decode::import(&src, &dst).unwrap();
    assert_eq!(info, decode::read_info(&dst).unwrap());
    assert!((info.seconds() - secs).abs() < 0.01, "{}", info.seconds());
    let head: Arc<[i16]> = decode::read_head(&dst, HEAD_FRAMES).unwrap().into();
    let st = Streamer::start();
    let mut v = st.open(1, &dst, Some(head), 0, info.gain(), 0.0).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(50));
    let mut y = Vec::new();
    let mut alive = true;
    let mut spins = 0;
    while alive && spins < 5000 {
        let mut b = [0f32; 512];
        alive = v.mix(&mut b);
        y.extend(b.iter().step_by(2));
        std::thread::sleep(std::time::Duration::from_micros(2000));
        spins += 1;
    }
    assert!(!alive, "Sound endet nicht");
    let frames = v.status.pos.load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(frames, info.frames);
    assert_eq!(v.status.underruns.load(std::sync::atomic::Ordering::Relaxed), 0);
    let mid = &y[24_000..120_000];
    let want = 10f32.powf(TARGET_LUFS / 20.0) / 1.0;
    println!("Lautheit vorher {:.1}, Amplitude nachher {:.3} (Ziel etwa {:.3})", info.lufs, tone(mid, 500.0), want);
    assert!(click(mid) < tone(mid, 500.0) * (TAU * 500.0 / FS).powi(2) * 1.3, "Knackser an der Nahtstelle");
    // Kaputte Datei sauber ablehnen
    std::fs::write(tmp("x.mp3"), b"kein ton").unwrap();
    assert!(decode::import(&tmp("x.mp3"), &tmp("x.sbc")).is_err());
    assert!(!tmp("x.tmp").exists() && !tmp("x.sbc").exists());
}

/// Manipulierte Dateien: erfundene Abtastraten dürfen weder Arbeitsspeicher noch Festplatte füllen.
#[test]
fn import_wehrt_manipulierte_dateien_ab() {
    let t = std::time::Instant::now();
    for rate in [1u32, 8, 1_000_000, 1_607_356_800, u32::MAX / 2] {
        let (src, dst) = (tmp(&format!("boese{rate}.wav")), tmp(&format!("boese{rate}.sbc")));
        write_wav(&src, 48_000, 1, &vec![0.1; 48_000]);
        let mut b = std::fs::read(&src).unwrap();
        b[24..28].copy_from_slice(&rate.to_le_bytes());
        std::fs::write(&src, b).unwrap();
        assert!(decode::import(&src, &dst).is_err(), "{rate} Hz angenommen");
        assert!(!dst.exists() && !dst.with_extension("tmp").exists());
    }
    assert!(t.elapsed().as_secs() < 5);
    // übliche Raten gehen weiterhin
    for rate in [8_000u32, 11_025, 22_050, 96_000, 192_000] {
        let (src, dst) = (tmp(&format!("gut{rate}.wav")), tmp(&format!("gut{rate}.sbc")));
        write_wav(&src, rate, 1, &vec![0.1; rate as usize]);
        assert!((decode::import(&src, &dst).unwrap().seconds() - 1.0).abs() < 0.02, "{rate} Hz");
    }
}

#[test]
fn takt_ausgleich_misst_richtig() {
    for (delay, noise) in [(1234usize, 0.0f32), (4800, 0.002), (9000, 0.01)] {
        let mut c = Box::new(Calibration::new());
        let mut line = vec![0f32; 20_000];
        let mut w = 0;
        let mut seed = 5u32;
        while !c.done() {
            seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5;
            let mic = line[(w + 20_000 - delay) % 20_000] * 0.2 + noise * (seed as i32 as f32 / 2147483648.0);
            line[w] = c.tick(mic);
            w = (w + 1) % 20_000;
        }
        let d = c.analyse().unwrap();
        println!("Verzögerung {delay}, gemessen {d}");
        assert!((d - delay as f32).abs() <= 2.0);
    }
    let mut c = Calibration::new();
    while !c.done() { c.tick(0.0); }
    assert_eq!(c.analyse(), Err(CalibError::TooQuiet));
}

/// Lage eines Tons im Signal: Zeitpunkt (in Samples), ab dem seine Stärke die Hälfte des Höchstwerts erreicht.
/// Gleiches Fenster für alle Frequenzen, damit der Vergleich fair ist.
fn tone_onset(x: &[f32], f: f32, from: usize, to: usize) -> Option<usize> {
    let w = 480;
    let amp: Vec<(usize, f32)> = (from..to.min(x.len() - w)).step_by(12).map(|t| (t + w / 2, tone(&x[t..t + w], f))).collect();
    let max = amp.iter().map(|a| a.1).fold(0f32, f32::max);
    if max < 1e-3 { return None }
    amp.iter().find(|a| a.1 >= max * 0.5).map(|a| a.0)
}

/// Wer im Kopfhörer einen Schlag hört und genau dann singt, muss bei den anderen genau auf dem Schlag liegen.
/// Die Stimme selbst wird dabei nie verzögert.
#[test]
fn gesang_liegt_auf_dem_takt() {
    let mut d = vec![0f32; 48_000 * 5 * 2];
    for k in 1..9 { for i in 0..480 { let v = 0.8 * (TAU * 1000.0 * i as f32 / FS).sin() * (1.0 - i as f32 / 480.0); let p = (k * 24_000 + i) * 2; d[p] = v; d[p + 1] = v; } }
    write_wav(&tmp("klick.wav"), 48_000, 2, &d);
    decode::import(&tmp("klick.wav"), &tmp("klick.sbc")).unwrap();
    // Letzter Fall ist die Gegenprobe: ohne bekannten Weg muss der Gesang zu spät liegen
    for (name, preset, known, extra) in [("Klar", VoiceParams::CLEAN, true, 0.0), ("Dunkler", VoiceParams::DARK, true, 0.0),
                                          ("Klar, Messung korrigiert", VoiceParams::CLEAN, true, 700.0), ("Klar, Weg unbekannt", VoiceParams::CLEAN, false, 0.0)] {
        let (mut m, mut h) = mixer();
        let route = 3600.0; // 75 ms vom Kopfhörersignal bis zurück ans Mikrofon, wie die Geräte melden
        let delay = (route + extra) as usize; // tatsächlicher Weg (die Messung hat `extra` mehr gefunden)
        let _ = h.cmd.push(Cmd::Settings(Settings { sync: if known { extra } else { 0.0 }, gate: false, auto_level: false, music_db: 0.0, ..Default::default() }));
        let _ = h.cmd.push(Cmd::Preset(preset));
        let st = Streamer::start();
        let _ = h.cmd.push(Cmd::PlayMusic(st.open(1, &tmp("klick.sbc"), None, 0, 1.0, 0.0).unwrap()));
        std::thread::sleep(std::time::Duration::from_millis(30));
        let (mut heard, mut out_all, mut sing) = (vec![0f32; 0], vec![0f32; 0], None::<usize>);
        for b in 0..(48_000 * 5 / 240) {
            if known { m.set_route(route) } else { m.set_route(0.0) }
            // Sänger: hört er einen Schlag, singt er sofort einen eigenen Ton (300 Hz, gleiche Hüllkurve wie der Schlag)
            let mic: Vec<f32> = (0..240).map(|i| {
                let t = b * 240 + i;
                if t >= delay + 1 {
                    let (p, q) = (heard.get(t - delay - 1).copied().unwrap_or(0.0), heard.get(t - delay).copied().unwrap_or(0.0));
                    if q.abs() > 0.2 && sing.is_none_or(|s| t - s > 12_000) && p.abs() <= 0.2 { sing = Some(t) }
                }
                match sing { Some(s) if t - s < 480 => 0.5 * (TAU * 300.0 * (t - s) as f32 / FS).sin() * (1.0 - (t - s) as f32 / 480.0), _ => 0.0 }
            }).collect();
            let (mut o, mut mo) = ([0f32; 240], [[0f32; 2]; 240]);
            m.render(&mic, &mut o, &mut mo);
            heard.extend(mo.iter().map(|v| v[0]));
            out_all.extend(o);
            std::thread::sleep(std::time::Duration::from_millis(5)); // Echtzeit, sonst kommt der Nachschub nicht mit
        }
        // Schläge 4 bis 7: Abstand zwischen Schlag und Gesang bei den anderen
        let mut offs = Vec::new();
        for k in 4..8 {
            let beat = k * 24_000;
            let sung = 300.0 * 2f32.powf(preset.pitch / 12.0); // so hoch kommt der Gesang nach dem Stimmeffekt heraus
            let (Some(a), Some(v)) = (tone_onset(&out_all, 1000.0, beat, beat + 9000), tone_onset(&out_all, sung, beat, beat + 12_000)) else { panic!("{name}: Schlag {k} fehlt") };
            offs.push((v as f32 - a as f32) / 48.0);
        }
        println!("{name}: Gesang liegt {:?} ms neben dem Schlag", offs.iter().map(|v| (v * 10.0).round() / 10.0).collect::<Vec<_>>());
        // Mit Tonhöhen-Effekt kann ein Einsatz um eine Schwingung wandern (hier 4 ms), hörbar wird es erst ab etwa 20 ms
        let tol = if preset.pitch != 0.0 { 1000.0 / (300.0 * 2f32.powf(preset.pitch / 12.0)) + 1.0 } else { 1.5 };
        if known { assert!(offs.iter().all(|v| v.abs() < tol), "{name}: Gesang liegt daneben") } else { assert!(offs.iter().all(|v| *v > 50.0)) }
    }
}

/// Die eigene Stimme kommt ohne Wartezeit durch: nur der Begrenzer (2 ms) und, wenn an, RNNoise (20 ms).
#[test]
fn stimme_kommt_sofort() {
    assert_eq!(engine::denoise::LATENCY, 960);
    for echo in [false, true] {
        let (mut m, mut h) = mixer();
        let _ = h.cmd.push(Cmd::Settings(Settings { gate: false, auto_level: false, echo, music_db: 0.0, ..Default::default() }));
        // Ton im Kopfhörer, damit die Echo-Entfernung arbeitet
        let st = Streamer::start();
        if echo {
            let d: Vec<f32> = (0..48_000 * 4 * 2).map(|i| 0.2 * (TAU * 523.0 * (i / 2) as f32 / FS).sin()).collect();
            write_wav(&tmp("ton.wav"), 48_000, 2, &d);
            decode::import(&tmp("ton.wav"), &tmp("ton.sbc")).unwrap();
            let _ = h.cmd.push(Cmd::PlayMusic(st.open(2, &tmp("ton.sbc"), None, 0, 1.0, 0.0).unwrap()));
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        let x = talk(150.0, 3.0);
        let mut out = Vec::new();
        for (b, c) in x.chunks_exact(240).enumerate() {
            m.set_route(2400.0);
            let (mut o, mut mo) = ([0f32; 240], [[0f32; 2]; 240]);
            m.render(c, &mut o, &mut mo);
            out.extend(o);
            if echo && b % 4 == 0 { std::thread::sleep(std::time::Duration::from_millis(5)) }
        }
        // Musik herausrechnen: nur der Stimmanteil zählt (Ton 523 Hz ist im Ausgang verzögert enthalten)
        let (a, b) = (48_000, 3 * 48_000 - 2000);
        let lag = (0..400).max_by(|&p, &q| {
            let c = |l: usize| (a..b).map(|i| out[i + l] * x[i]).sum::<f32>();
            c(p).total_cmp(&c(q))
        }).unwrap();
        println!("Echo-Entfernung {}: Stimme kommt nach {lag} Samples ({:.1} ms)", if echo { "an " } else { "aus" }, lag as f32 / 48.0);
        // Hochpass gegen Trittschall verschiebt die Phase um ein, zwei Samples
        assert!(lag.abs_diff(engine::dynamics::LOOKAHEAD) <= 4);
    }
}

/// Mithören als Spiegel: im Kopfhörer genau der Mix der anderen, nur das Lied ohne den Versatz.
#[test]
fn mithoeren_ist_ein_spiegel() {
    let (mut m, mut h) = mixer();
    let _ = h.cmd.push(Cmd::Settings(Settings { gate: false, auto_level: false, self_listen: true, echo: false, music_db: 0.0, ..Default::default() }));
    let x = talk(150.0, 2.0);
    let (mut out, mut mon) = (Vec::new(), Vec::new());
    for c in x.chunks_exact(240) {
        m.set_route(2400.0);
        let (mut o, mut mo) = ([0f32; 240], [[0f32; 2]; 240]);
        m.render(c, &mut o, &mut mo);
        out.extend(o);
        mon.extend(mo);
    }
    // ohne Musik ist der Spiegel genau das, was die anderen hören, auf beiden Ohren
    let tail = 48_000..96_000 - 480;
    let diff = tail.clone().map(|i| (mon[i][0] - out[i]).abs().max((mon[i][1] - out[i]).abs())).fold(0f32, f32::max);
    println!("Spiegel weicht höchstens {diff:.5} vom Mix der anderen ab");
    assert!(diff < 0.01 && rms(&out[tail]) > 0.02);
}

/// Megafon mit Hall im Freien: die Stimme kommt sofort, der Hall erst danach, und er verklingt wieder.
#[test]
fn megafon_hallt_ohne_wartezeit() {
    let burst = vowel(140.0, 0.3);
    let mut x = burst.clone();
    x.resize(48_000 * 3, 0.0);
    let run = |p: VoiceParams| { let mut c = VoiceChain::new(); c.restart(p); x.iter().map(|v| c.run(*v * 0.3, true)).collect::<Vec<f32>>() };
    let wet = run(VoiceParams::MEGAPHONE);
    let dry = run(VoiceParams { space: 0.0, ..VoiceParams::MEGAPHONE });
    // die ersten 30 ms gleich: der Hall hält nichts zurück
    let early = (0..1440).map(|i| (wet[i] - dry[i]).abs()).fold(0f32, f32::max);
    let n = burst.len();
    let e = |v: &[f32]| v.iter().map(|s| s * s).sum::<f32>();
    let voice = e(&dry[..n]) / n as f32;
    let tail = e(&wet[n + 2400..n + 24_000]) / 21_600.0;
    let late = e(&wet[n + 96_000..]) / (wet.len() - n - 96_000) as f32;
    println!("Megafon: Abweichung am Anfang {early:.6}, Nachhall {:.1} dB, nach 2 s {:.1} dB unter der Stimme", 10.0 * (voice / tail).log10(), 10.0 * (voice / late.max(1e-20)).log10());
    assert!(early < 1e-6);
    assert!((6.0..24.0).contains(&(10.0 * (voice / tail).log10())), "Hall zu leise oder zu laut");
    assert!(10.0 * (voice / late.max(1e-20)).log10() > 50.0, "Hall klingt nicht aus");
}

#[test]
fn mischer_wechsel_ohne_knacken_und_grenze() {
    let (mut m, mut h) = mixer();
    let _ = h.cmd.push(Cmd::Settings(Settings { gate: false, reverb: 0.4, ..Default::default() }));
    let x = vowel(140.0, 12.0);
    let ps = [VoiceParams::CRIME, VoiceParams::CRIME_FEMALE, VoiceParams::RADIO, VoiceParams::CRIME_METAL_FEMALE, VoiceParams::CRIME_DIGITAL, VoiceParams::HELI, VoiceParams::CLEAN, VoiceParams::CRIME_METAL, VoiceParams::MEGAPHONE, VoiceParams::BRIGHT];
    let mut all = Vec::new();
    for (b, c) in x.chunks_exact(256).enumerate() {
        if b % 350 == 100 { let _ = h.cmd.push(Cmd::Preset(ps[(b / 350) % ps.len()])); }
        let (mut o, mut mo) = ([0f32; 256], [[0f32; 2]; 256]);
        m.render(c, &mut o, &mut mo);
        assert!(o.iter().all(|v| v.is_finite() && v.abs() <= db_to_lin(-1.5) + 1e-6));
        all.extend(o);
    }
    assert!(rms(&all) > 0.02);
}

#[test]
fn rechenlast() {
    let (low, high) = (vowel(130.0, 20.0), vowel(220.0, 20.0));
    for (n, p) in [("klar", VoiceParams::CLEAN), ("krimi", VoiceParams::CRIME), ("krimi telefon weiblich, hohe Stimme", VoiceParams::CRIME_FEMALE), ("krimi normal weiblich, hohe Stimme", VoiceParams::CRIME_METAL_FEMALE), ("krimi digital", VoiceParams::CRIME_DIGITAL), ("krimi metall", VoiceParams::CRIME_METAL),
                   ("megafon", VoiceParams::MEGAPHONE), ("funk", VoiceParams::RADIO), ("heli", VoiceParams::HELI)] {
        let (mut m, mut h) = mixer();
        let _ = h.cmd.push(Cmd::Settings(Settings { reverb: 0.3, ..Default::default() }));
        let _ = h.cmd.push(Cmd::Preset(p));
        let x = if n.contains("hohe") { &high } else { &low };
        let t = Instant::now();
        for c in x.chunks_exact(240) { let (mut o, mut mo) = ([0f32; 240], [[0f32; 2]; 240]); m.render(c, &mut o, &mut mo); }
        println!("{n:6}: {:.2} % eines Kerns (dieser Rechner)", t.elapsed().as_secs_f64() / 20.0 * 100.0);
    }
}

#[test]
fn klar_bleibt_klar_nach_allen_effekten() {
    // Sprechähnlich: Vokal mit Silben, Zischlaute, Pausen. Echte Einstellungen mit Gate und Automatik.
    let v = vowel(125.0, 16.0);
    let mut seed = 99u32;
    let x: Vec<f32> = v.iter().enumerate().map(|(i, s)| {
        seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5;
        let t = i as f32 / FS;
        let syl = (0.5 + 0.5 * (TAU * 3.5 * t).sin()).powi(2);
        let pause = if (t % 2.0) > 1.6 { 0.0 } else { 1.0 };
        let hiss = if (t % 0.7) > 0.6 { seed as i32 as f32 / 2.1e9 * 0.05 } else { 0.0 };
        (s * syl + hiss) * pause
    }).collect();
    let run = |cycle: bool| {
        let (mut m, mut h) = mixer();
        let _ = h.cmd.push(Cmd::Settings(Settings::default()));
        let ps = [VoiceParams::CRIME, VoiceParams::CRIME_FEMALE, VoiceParams::CRIME_METAL_FEMALE, VoiceParams::CRIME_METAL, VoiceParams::BRIGHT, VoiceParams::DARK, VoiceParams::MEGAPHONE, VoiceParams::RADIO, VoiceParams::HELI, VoiceParams::CLEAN];
        let mut out = Vec::new();
        for (b, c) in x.chunks_exact(240).enumerate() {
            // alle 0,6 s ein anderes Preset, ab 4,2 s wieder Klar
            if cycle && b % 120 == 0 && b / 120 < ps.len() { let _ = h.cmd.push(Cmd::Preset(ps[b / 120])); }
            let (mut o, mut mo) = ([0f32; 240], [[0f32; 2]; 240]);
            m.render(c, &mut o, &mut mo);
            out.extend(o);
        }
        out
    };
    let (a, b) = (run(false), run(true));
    let from = (6.0 * FS) as usize;
    let diff: Vec<f32> = a[from..].iter().zip(&b[from..]).map(|(p, q)| p - q).collect();
    println!("Klar frisch {:.4}, Klar nach Effekten {:.4}, Unterschied {:.6}", rms(&a[from..]), rms(&b[from..]), rms(&diff));
    assert!(rms(&diff) < 1e-4 * rms(&a[from..]).max(1e-3));
}

/// Musikähnliches Stereo-Kopfhörersignal: Akkorde, Bass, Rauschteppich, Schlagzeug; links und rechts verschieden
fn music(secs: f32, seed: u32) -> Vec<[f32; 2]> {
    let mut r = seed;
    let mut rnd = move || { r ^= r << 13; r ^= r >> 17; r ^= r << 5; r as i32 as f32 / 2_147_483_648.0 };
    let mut hp = biquad::Biquad::highpass(FS, 2000.0);
    let mut bed = [biquad::Biquad::lowpass(FS, 1200.0), biquad::Biquad::lowpass(FS, 4000.0)];
    let chords = [[220.0f32, 277.2, 329.6], [196.0, 246.9, 293.7], [174.6, 220.0, 261.6], [246.9, 311.1, 370.0]];
    (0..(secs * FS) as usize).map(|i| {
        let t = i as f32 / FS;
        let c = chords[(t * 2.0) as usize % 4];
        let pad: f32 = c.iter().map(|f| (TAU * f * t).sin() + 0.3 * (TAU * 2.0 * f * t).sin()).sum::<f32>() * 0.04;
        let bass = 0.12 * (TAU * c[0] * 0.5 * t).sin();
        let beat = (t * 4.0).fract();
        let drums = hp.run(rnd()) * 0.25 * (-beat * 30.0).exp();
        let (a, b) = (bed[0].run(rnd()) * 0.08, bed[1].run(rnd()) * 0.05);
        // Gitarre links, Flächen rechts, Bass und Schlagzeug in der Mitte
        let gtr = 0.05 * (TAU * c[1] * 2.0 * t).sin() * (0.5 + 0.5 * (TAU * 3.0 * t).sin());
        [bass + drums + pad * 0.6 + a + gtr, bass + drums + pad * 1.2 + b - gtr * 0.2]
    }).collect()
}
/// Kopfhörer → Mikrofon: Umweg `delay`, Klangfärbung, zweite Reflexion; linkes Ohr näher am Mikrofon
fn leak(x: &[[f32; 2]], delay: usize, gain: f32) -> Vec<f32> {
    let mut lp = [biquad::Biquad::lowpass(FS, 3500.0), biquad::Biquad::lowpass(FS, 2500.0)];
    let mut pk = biquad::Biquad::default();
    pk.set_peak(FS, 900.0, 1.5, 6.0);
    let mut y = vec![0f32; x.len()];
    for i in delay + 150..x.len() {
        let (l, r) = (x[i - delay], x[i - delay - 40]);
        y[i] = (pk.run(lp[0].run(l[0])) + 0.35 * lp[1].run(r[1])) * gain + x[i - delay - 150][0] * gain * 0.3;
    }
    y
}
/// Sprechähnlich: Vokal mit wandernder Tonhöhe, in Silben an und aus
fn talk(f0: f32, secs: f32) -> Vec<f32> {
    let mut f = [biquad::Biquad::default(); 2];
    f[0].set_peak(FS, 700.0, 4.0, 24.0); f[1].set_peak(FS, 1200.0, 5.0, 18.0);
    let mut lp = biquad::Biquad::lowpass(FS, 1800.0);
    let mut ph = 0.0;
    (0..(secs * FS) as usize).map(|i| {
        let t = i as f32 / FS;
        ph += f0 * (1.0 + 0.12 * (TAU * 0.7 * t).sin() + 0.04 * (TAU * 5.0 * t).sin()) / FS;
        let x = if ph >= 1.0 { ph -= 1.0; 1.0 } else { 0.0 };
        let a = f[0].run(x); let b = f[1].run(a); let v = lp.run(b) * 0.75;
        let s = (t * 3.3).fract();
        v * if s < 0.65 { (s / 0.05).min(1.0) } else { 0.0 }
    }).collect()
}
fn db(a: f32, b: f32) -> f32 { 10.0 * (a / b.max(1e-20)).log10() }
fn energy(x: &[f32]) -> f32 { x.iter().map(|v| v * v).sum() }
/// Gelernter Stand übersteht den Neustart: schon die erste Sekunde ist sauber.
/// Passt er nicht (anderes Headset), schadet er nicht und wird ersetzt.
#[test]
fn echo_gelernt_beim_start() {
    use engine::echo::Echo;
    let r = music(8.0, 7);
    let e = leak(&r, 4320, 0.15);
    let mut ec = Echo::new();
    run_echo(&mut ec, &e, &r, None);
    let st = ec.save().expect("gelernt");
    // Neustart, anderes Lied, gleicher Weg
    let r2 = music(4.0, 11);
    let e2 = leak(&r2, 4320, 0.15);
    let mut fresh = Echo::new();
    let cold = run_echo(&mut fresh, &e2, &r2, None);
    let mut warm = Echo::new();
    assert!(warm.load(&st));
    let hot = run_echo(&mut warm, &e2, &r2, None);
    let s1 = |x: &[f32]| db(energy(&e2[..48_000]), energy(&x[..48_000]));
    println!("Erste Sekunde nach dem Start: ohne gespeicherten Stand {:.1} dB, mit {:.1} dB", s1(&cold), s1(&hot));
    assert!(s1(&hot) > 12.0 && s1(&hot) > s1(&cold) + 5.0);
    // Anderes Headset: ganz anderer Weg. Der alte Stand darf das Echo nicht verstärken
    let e3 = leak(&r2, 1900, 0.4);
    let mut other = Echo::new();
    assert!(other.load(&st));
    let out = run_echo(&mut other, &e3, &r2, None);
    let per = |a: usize, b: usize| db(energy(&e3[a..b]), energy(&out[a..b]));
    println!("Anderes Headset: erste halbe Sekunde {:.1} dB, Sekunde 3 bis 4 {:.1} dB", per(0, 24_000), per(3 * 48_000, 4 * 48_000));
    assert!(per(0, 24_000) > -1.5 && per(3 * 48_000, 4 * 48_000) > 8.0);
    assert!(!Echo::new().load(&st[1..]));
}

fn run_echo(ec: &mut engine::echo::Echo, mic: &[f32], r: &[[f32; 2]], talk: Option<&[bool]>) -> Vec<f32> {
    (0..mic.len()).map(|i| { if let Some(t) = talk { ec.talk = if t[i] { 0.0 } else { 1.0 } } let o = ec.run(mic[i]); ec.reference(r[i]); o }).collect()
}

#[test]
fn echo_ohne_wartezeit() {
    use engine::echo::Echo;
    // Ohne Kopfhörerton kommt das Mikrofon unverändert und ohne Versatz durch
    let near = talk(140.0, 2.0);
    let mut ec = Echo::new();
    let out = run_echo(&mut ec, &near, &vec![[0.0; 2]; near.len()], None);
    assert!(out.iter().zip(&near).all(|(a, b)| a == b), "Stimme verändert oder verzögert");
    // Mit Musik: die eigene Stimme liegt ohne Versatz im Ausgang
    let r = music(8.0, 3);
    let e = leak(&r, 3000, 0.1);
    let near = talk(140.0, 8.0);
    let mic: Vec<f32> = (0..r.len()).map(|i| e[i] + if i > 5 * 48_000 { near[i] } else { 0.0 }).collect();
    let out = run_echo(&mut Echo::new(), &mic, &r, None);
    let (a, b) = (6 * 48_000, 8 * 48_000);
    let best = (0..64).map(|lag| (lag, (a..b).map(|i| out[i] * near[i - lag]).sum::<f32>())).max_by(|x, y| x.1.total_cmp(&y.1)).unwrap();
    println!("Versatz der Stimme: {} Samples", best.0);
    assert_eq!(best.0, 0);
}

#[test]
fn echo_wird_entfernt() {
    use engine::echo::Echo;
    let secs = 16.0;
    let r = music(secs, 7);
    let e = leak(&r, 4320, 0.15);
    let near = talk(140.0, secs);
    // ab 11 s spricht man selbst dazwischen
    let start = (11.0 * FS) as usize;
    let mic: Vec<f32> = (0..r.len()).map(|i| e[i] + if i >= start { near[i] } else { 0.0 } + 1e-4 * ((i * 7919 % 1000) as f32 / 500.0 - 1.0)).collect();
    let t0 = std::time::Instant::now();
    let out = run_echo(&mut Echo::new(), &mic, &r, None);
    let cpu = t0.elapsed().as_secs_f32() / secs * 100.0;
    let per_s: Vec<String> = (0..11).map(|s| format!("{:.0}", db(energy(&e[s * 48_000..(s + 1) * 48_000]), energy(&out[s * 48_000..(s + 1) * 48_000])))).collect();
    println!("Entfernt je Sekunde (dB): {}", per_s.join(" "));
    let (a, b) = ((7.0 * FS) as usize, start);
    let erle = db(energy(&e[a..b]), energy(&out[a..b]));
    let (c, d) = (start + (1.0 * FS) as usize, r.len());
    let rest: Vec<f32> = (c..d).map(|i| out[i] - near[i]).collect();
    let echo_dt = db(energy(&e[c..d]), energy(&rest));
    let voice = db(energy(&near[c..d]), energy(&rest));
    println!("Echo entfernt: {erle:.1} dB allein, {echo_dt:.1} dB beim Dazwischensprechen; Stimme {voice:.1} dB über dem Rest; Rechenlast {cpu:.2} % eines Kerns");
    assert!(erle > 15.0, "zu wenig entfernt: {erle:.1} dB");
    assert!(echo_dt > 15.0 && voice > 20.0);
}

#[test]
fn mithoeren_frisst_die_stimme_nicht() {
    // Beim Mithören geht die eigene Stimme (verarbeitet) in den Kopfhörer und läuft leise zurück.
    // Die Echo-Entfernung darf dabei die eigene Stimme nicht wegrechnen, auch nicht bei langen Tönen.
    use engine::echo::Echo;
    let secs = 16.0;
    let mut near = talk(130.0, secs);
    for v in &mut near[..8 * 48_000] { *v = 0.0 }
    // gehaltener Ton von 12 bis 15 s, wie beim Singen
    let mut ph = 0f32;
    let mut f = biquad::Biquad::default();
    f.set_peak(FS, 700.0, 4.0, 24.0);
    for i in 12 * 48_000..15 * 48_000 { ph = (ph + 220.0 / FS).fract(); near[i] = f.run(if ph < 220.0 / FS { 1.0 } else { 0.0 }) * 0.6 }
    let lat = 2400;
    let mut env = 0f32;
    let talking: Vec<bool> = near.iter().map(|v| { env = (env * 0.9999).max(v.abs()); env > 0.01 }).collect();
    for with_music in [false, true] {
        let m = music(secs, 5);
        // Kopfhörer: eigene Stimme (nach der Verarbeitung) und eventuell Musik
        let r: Vec<[f32; 2]> = (0..near.len()).map(|i| {
            let v = if i >= lat { near[i - lat] } else { 0.0 };
            if with_music { [v + m[i][0] * 0.5, v + m[i][1] * 0.5] } else { [v, v] }
        }).collect();
        let e = leak(&r, 3360, 0.1);
        let mic: Vec<f32> = (0..near.len()).map(|i| near[i] + e[i]).collect();
        let out = run_echo(&mut Echo::new(), &mic, &r, Some(&talking));
        let (a, b) = (9 * 48_000, near.len());
        let rest: Vec<f32> = (a..b).map(|i| out[i] - near[i]).collect();
        let voice = db(energy(&near[a..b]), energy(&rest));
        let echo_red = db(energy(&e[a..b]), energy(&rest));
        let held: Vec<f32> = (13 * 48_000..15 * 48_000).map(|i| out[i] - near[i]).collect();
        let held_db = db(energy(&near[13 * 48_000..15 * 48_000]), energy(&held));
        let what = if with_music { "mit Musik" } else { "nur Stimme" };
        println!("Mithören {what}: Stimme {voice:.1} dB über dem Rest, gehaltener Ton {held_db:.1} dB, Echo um {echo_red:.1} dB gesenkt");
        // Nie schlechter als ganz ohne Echo-Entfernung, gehaltene Töne bleiben heil
        assert!(echo_red > -0.5 && held_db > 15.0, "eigene Stimme beschädigt");
        if with_music { assert!(echo_red > 10.0 && voice > 20.0, "Echo kaum entfernt") }
    }
}

#[test]
fn echo_bei_wechselndem_umweg() {
    use engine::echo::Echo;
    let secs = 14.0;
    let r = music(secs, 11);
    // Umweg 60 ms bis 7 s, dann wachsen die Puffer um 40 ms
    let switch = 7 * 48_000;
    let e1 = leak(&r, 2880 + 1500, 0.12);
    let e2 = leak(&r, 2880 + 1500 + 1920, 0.12);
    let mic: Vec<f32> = (0..r.len()).map(|i| if i < switch { e1[i] } else { e2[i] }).collect();
    let mut ec = Echo::new();
    let out: Vec<f32> = (0..r.len()).map(|i| {
        if i % 256 == 0 { ec.set_known_delay(if i < switch { 2880 } else { 2880 + 1920 }) }
        let o = ec.run(mic[i]); ec.reference(r[i]); o
    }).collect();
    let before = db(energy(&e1[5 * 48_000..switch]), energy(&out[5 * 48_000..switch]));
    let after = db(energy(&e2[switch + 48_000..switch + 3 * 48_000]), energy(&out[switch + 48_000..switch + 3 * 48_000]));
    println!("Umweg wechselt: vorher {before:.1} dB, danach {after:.1} dB (Verschiebung {})", ec.known_delay());
    assert!(before > 12.0 && after > 12.0);
}

#[test]
fn fluestern_kommt_durch_den_filter_tippen_nicht() {
    use engine::denoise::Denoiser;
    let mut seed = 31u32;
    let mut rnd = move || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed as i32 as f32 / 2.147e9 };
    // Flüstern: Rauschen mit Formanten, in Silben gesprochen, dazu leises Raumrauschen
    let mut f = [biquad::Biquad::default(); 3];
    f[0].set_peak(FS, 700.0, 2.5, 20.0); f[1].set_peak(FS, 1800.0, 3.0, 18.0); f[2].set_peak(FS, 3000.0, 3.0, 12.0);
    let mut hp = biquad::Biquad::highpass(FS, 400.0);
    let len = 6 * 48_000;
    let mut x = Vec::with_capacity(len);
    let mut on = Vec::with_capacity(len);
    // wechselnde Laute wie in echter Sprache: a, i, u, e, o, sch
    let vowels = [(800.0, 1250.0, 2600.0), (300.0, 2300.0, 3000.0), (330.0, 850.0, 2300.0), (500.0, 1900.0, 2600.0), (550.0, 900.0, 2500.0), (1800.0, 2900.0, 4200.0)];
    for i in 0..len {
        if i % 13_200 == 0 {
            let (a, b, c) = vowels[(i / 13_200) % vowels.len()];
            f[0].set_peak(FS, a, 2.5, 20.0); f[1].set_peak(FS, b, 3.0, 18.0); f[2].set_peak(FS, c, 3.0, 12.0);
        }
        let ph = (i % 13_200) as f32 / 13_200.0; // Silbe 200 ms, Pause 75 ms
        let env = if ph < 0.73 { (std::f32::consts::PI * ph / 0.73).sin().powf(0.4) } else { 0.0 };
        let n = f.iter_mut().fold(rnd(), |y, b| b.run(y));
        x.push(hp.run(n) * env * 0.004 + rnd() * 0.0012);
        on.push(env > 0.5);
    }
    let mut d = Denoiser::new();
    let lat = engine::denoise::LATENCY;
    let (mut talk, mut open) = (0, 0);
    for (i, v) in x.iter().enumerate() {
        d.run(*v);
        if i > 48_000 && i >= lat && on[i - lat] && i % 240 == 0 { talk += 1; if d.is_open() { open += 1 } }
    }
    let share = open as f32 / talk as f32;
    println!("Flüstern: Tor offen bei {:.0} %", share * 100.0);
    assert!(share > 0.8, "Flüstern wird verschluckt: {share}");
    // Tippen: kurze, harte Klicks
    let mut x = vec![0f32; len];
    let mut t = 0;
    while t < len - 2000 {
        let a = 0.15 + 0.25 * rnd().abs();
        for i in 0..1200 { let e = if i < 48 { i as f32 / 48.0 } else { (-(i as f32 - 48.0) / 240.0).exp() }; x[t + i] += rnd() * a * e; }
        t += (FS * (0.07 + 0.2 * rnd().abs())) as usize;
    }
    let mut d = Denoiser::new();
    let mut open = 0;
    for (i, v) in x.iter().enumerate() { d.run(*v); if i % 480 == 0 && d.is_open() { open += 1 } }
    println!("Tippen: Tor offen bei {open} von {} Blöcken", len / 480);
    assert!(open * 50 < len / 480, "Tippen öffnet das Tor: {open}");
}

/// Schlag auf die Tischplatte: kurzer Anstoß, dann klingen die Eigenschwingungen von Tisch und Ständer ab
fn desk_hit(out: &mut [f32], at: usize, amp: f32, seed: &mut u32) {
    let mut rnd = || { *seed ^= *seed << 13; *seed ^= *seed >> 17; *seed ^= *seed << 5; *seed as i32 as f32 / 2.147e9 };
    for (f, tau, g) in [(105.0, 0.05, 1.0), (185.0, 0.035, 0.8), (330.0, 0.02, 0.6), (690.0, 0.01, 0.35), (1400.0, 0.004, 0.25f32)] {
        let f = f * (1.0 + 0.04 * rnd());
        let ph = rnd() * 3.14;
        for i in 0..(tau * 6.0 * FS) as usize {
            if at + i >= out.len() { break }
            let t = i as f32 / FS;
            out[at + i] += amp * g * (i as f32 / 24.0).min(1.0) * (-t / tau).exp() * (TAU * f * t + ph).sin();
        }
    }
    let mut hp = biquad::Biquad::highpass(FS, 2500.0);
    for i in 0..96 { if at + i < out.len() { out[at + i] += amp * 0.6 * hp.run(rnd()) * (-(i as f32) / 20.0).exp(); } }
}

/// Nur die eigene Stimme: Klopfen und Trommeln auf dem Tisch, Herunterfallendes und jemand, der weiter weg
/// spricht, kommen nicht durch; leiser gesprochen kommt durch, und ohne zusätzliche Wartezeit.
#[test]
fn nur_die_eigene_stimme_kommt_durch() {
    use engine::denoise::{Denoiser, LATENCY};
    let mut seed = 77u32;
    let mut room = 5u32;
    let mut noise = move || { room ^= room << 13; room ^= room >> 17; room ^= room << 5; room as i32 as f32 / 2.147e9 * 0.0012 };
    // Gate über ein Signal laufen lassen, Anteil offener Blöcke wo `want` gilt (am Ausgang ausgerichtet)
    let mut d = Denoiser::new();
    let mut feed = |x: &[f32], d: &mut Denoiser| -> (Vec<f32>, Vec<bool>) {
        let mut y = Vec::with_capacity(x.len()); let mut o = Vec::with_capacity(x.len());
        for v in x { y.push(d.run(v + noise())); o.push(d.is_open()); }
        (y, o)
    };
    let share = |o: &[bool], on: &dyn Fn(usize) -> bool| {
        let idx: Vec<usize> = (LATENCY..o.len()).step_by(240).filter(|&i| on(i - LATENCY)).collect();
        idx.iter().filter(|&&i| o[i]).count() as f32 / idx.len().max(1) as f32
    };
    // eigene Stimme lernen
    let me = talk(110.0, 4.0);
    let (_, o) = feed(&me, &mut d);
    let syl = |s: &[f32], i: usize| s[i.saturating_sub(240)..(i + 240).min(s.len())].iter().any(|v| v.abs() > 0.01);
    let open_me = share(&o, &|i| i > 48_000 && syl(&me, i));
    println!("eigene Stimme: offen {:.0} %", open_me * 100.0);
    assert!(open_me > 0.85, "eigene Stimme verschluckt: {open_me}");
    // eine Sekunde Ruhe, dann Trommeln und Fallenlassen
    let len = 6 * 48_000;
    let mut knocks = vec![0f32; len];
    let mut t = 48_000;
    while t < len - 30_000 {
        for _ in 0..4 { desk_hit(&mut knocks, t, 0.05 + 0.08 * (seed % 100) as f32 / 100.0, &mut seed); t += 3500 + (seed % 2000) as usize; }
        t += 10_000 + (seed % 20_000) as usize;
    }
    desk_hit(&mut knocks, len - 25_000, 0.35, &mut seed);
    let (y, o) = feed(&knocks, &mut d);
    let left = db(energy(&y[48_000..]), energy(&knocks[48_000..]));
    let opened = share(&o, &|i| i > 48_000);
    println!("Tisch: {left:.1} dB, offen {:.1} %", opened * 100.0);
    assert!(left < -40.0 && opened < 0.02, "Schläge auf den Tisch kommen durch: {left:.1} dB, offen {opened}");
    // jemand redet weiter weg (28 dB leiser)
    let far: Vec<f32> = talk(190.0, 3.0).iter().map(|v| v * 0.04).collect();
    let (_, o) = feed(&far, &mut d);
    let opened = share(&o, &|i| i > 24_000 && syl(&far, i));
    println!("andere Stimme weiter weg: offen {:.0} %", opened * 100.0);
    assert!(opened < 0.05, "andere Stimme kommt durch: {opened}");
    // selbst leiser gesprochen (12 dB) kommt durch
    let quiet: Vec<f32> = talk(110.0, 3.0).iter().map(|v| v * 0.25).collect();
    let (_, o) = feed(&quiet, &mut d);
    let opened = share(&o, &|i| i > 24_000 && syl(&quiet, i));
    println!("leiser gesprochen: offen {:.0} %", opened * 100.0);
    assert!(opened > 0.85, "leises Sprechen verschluckt: {opened}");
}

/// Musik für den Sprachkanal: gleich laut wie vorher, beim Reden macht sie in den Mitten deutlich Platz,
/// Bass läuft spürbar weiter, danach kommt sie zurück; was nur in der Stereobreite steckt, geht in Mono nicht verloren.
#[test]
fn musik_macht_der_stimme_platz() {
    use engine::{broadcast::{Fold, MusicTx}, loudness::KWeight};
    let x = music(16.0, 3);
    let (mut fold, mut tx) = (Fold::new(), MusicTx::new());
    let talk = |i: usize| (10 * 48_000..13 * 48_000).contains(&i);
    let mut y = Vec::with_capacity(x.len());
    let mut plain = Vec::with_capacity(x.len());
    for (i, v) in x.iter().enumerate() {
        plain.push((v[0] + v[1]) * 0.5);
        y.push(tx.run(fold.run(v[0], v[1]), talk(i)));
    }
    assert!(y.iter().all(|v| v.is_finite() && v.abs() < 1.0));
    let loud = |x: &[f32]| { let mut k = KWeight::new(); 10.0 * (x.iter().map(|v| { let w = k.run(*v); w * w }).sum::<f32>() / x.len() as f32).log10() };
    let s = |a: f32, b: f32| (a * 48_000.0) as usize..(b * 48_000.0) as usize;
    let same = loud(&y[s(6.0, 9.5)]) - loud(&plain[s(6.0, 9.5)]);
    println!("Lautheit gegenüber vorher: {same:+.1} dB");
    assert!(same.abs() < 1.5, "Bearbeitung verstellt die Lautstärke: {same:+.1} dB");
    let band = |x: &[f32], lo: f32, hi: f32| {
        let mut f = [biquad::Biquad::highpass(FS, lo), biquad::Biquad::highpass(FS, lo), biquad::Biquad::lowpass(FS, hi), biquad::Biquad::lowpass(FS, hi)];
        x.iter().map(|v| f.iter_mut().fold(*v, |y, b| b.run(y))).collect::<Vec<f32>>()
    };
    let (mid, low) = (band(&y, 300.0, 3400.0), band(&y, 40.0, 180.0));
    let mid_down = db(energy(&mid[s(10.5, 12.5)]) / 2.0, energy(&mid[s(7.5, 9.5)]) / 2.0);
    let low_down = db(energy(&low[s(10.5, 12.5)]) / 2.0, energy(&low[s(7.5, 9.5)]) / 2.0);
    let back = db(energy(&mid[s(14.5, 16.0)]) / 1.5, energy(&mid[s(7.5, 9.5)]) / 2.0);
    println!("beim Reden: Mitten {mid_down:.1} dB, Bass {low_down:.1} dB; danach {back:+.1} dB");
    assert!(mid_down < -8.0, "Musik macht der Stimme zu wenig Platz: {mid_down:.1} dB");
    assert!(low_down > -7.0, "Bass verschwindet beim Reden: {low_down:.1} dB");
    assert!(back.abs() < 1.5, "Musik kommt nach dem Reden nicht zurück: {back:+.1} dB");
    // nur Breite (links = -rechts): (L+R)/2 wäre still
    let mut fold = Fold::new();
    let side: Vec<f32> = x.iter().map(|v| (v[0] - v[1]) * 0.5).collect();
    let kept: Vec<f32> = side.iter().map(|v| fold.run(*v, -*v)).collect();
    let k = db(energy(&kept[48_000..]), energy(&band(&side, 150.0, 20_000.0)[48_000..]));
    println!("Stereobreite in Mono: {k:.1} dB");
    assert!(k > -8.0, "Stereobreite geht verloren: {k:.1} dB");
}

/// Jeder Regler der Feinabstimmung verändert jede Stimme hörbar: ganz links gegen ganz rechts mindestens
/// 3 dB in einem Terzband (beim Sprechen oder in den Pausen). Früher ging z. B. der Brustton beim Krimi im
/// Telefonfilter unter, und die Verdichtung erreichte gefilterte Stimmen gar nicht.
#[test]
fn jeder_regler_wirkt() {
    use engine::fx::{VoiceChain, VoiceParams};
    let x = talk(115.0, 4.0);
    let mut on = vec![false; x.len()];
    let mut hold = 0;
    for (i, v) in x.iter().enumerate() { if v.abs() > 0.01 { hold = 4800 } if hold > 0 { hold -= 1; on[i] = true } }
    let bands = |y: &[f32]| -> Vec<f32> {
        let mut out = Vec::new();
        let mut f = 100.0f32;
        while f < 10_500.0 {
            for talk in [true, false] {
                let mut b = [biquad::Biquad::bandpass(FS, f, 4.3), biquad::Biquad::bandpass(FS, f, 4.3)];
                let e: f64 = y.iter().zip(&on).map(|(v, o)| { let a = b[0].run(*v); let a = b[1].run(a); if *o == talk { (a as f64).powi(2) } else { 0.0 } }).sum();
                out.push((10.0 * (e + 1e-12).log10()) as f32);
            }
            f *= 2f32.powf(1.0 / 3.0);
        }
        out
    };
    type Set = fn(&mut VoiceParams, f32);
    let sliders: [(&str, f32, f32, Set); 15] = [
        ("Tonhöhe", -12.0, 12.0, |p, v| p.pitch = v), ("Klangfarbe", -8.0, 8.0, |p, v| p.formant = v),
        ("Brustton", 0.0, 1.0, |p, v| p.body = v), ("Lautstärke", -12.0, 12.0, |p, v| p.gain_db = v),
        ("Tiefen abschneiden", 0.0, 1500.0, |p, v| p.low_cut = v), ("Höhen abschneiden", 1200.0, 0.0, |p, v| p.high_cut = v),
        ("Verzerrung", 0.0, 1.0, |p, v| p.drive = v), ("Mitten betonen", 0.0, 1.0, |p, v| p.presence = v),
        ("Stimmverzerrer", 0.0, 1.0, |p, v| p.device = v), ("Hall im Freien", 0.0, 1.0, |p, v| p.space = v),
        ("Verdichtung", 0.0, 1.0, |p, v| p.compress = v), ("Rauschen", 0.0, 1.0, |p, v| p.noise = v),
        ("Funkklick", 0.0, 1.0, |p, v| p.squelch = v), ("Rotor", 0.0, 1.0, |p, v| p.rotor = v),
        ("Trichter", 0.0, 1.0, |p, v| p.horn = v),
    ];
    let mut weak = Vec::new();
    for (name, base) in [("Krimi", VoiceParams::CRIME), ("Krimi Digital", VoiceParams::CRIME_DIGITAL), ("Krimi Metall", VoiceParams::CRIME_METAL), ("Krimi Telefon weiblich", VoiceParams::CRIME_FEMALE), ("Krimi Normal weiblich", VoiceParams::CRIME_METAL_FEMALE), ("Heller", VoiceParams::BRIGHT), ("Dunkler", VoiceParams::DARK),
                         ("Megafon", VoiceParams::MEGAPHONE), ("Funkgerät", VoiceParams::RADIO), ("Helikopter", VoiceParams::HELI)] {
        for (label, lo, hi, set) in sliders {
            if label == "Verdichtung" { continue }
            let b: Vec<Vec<f32>> = [lo, hi].iter().map(|v| {
                let mut p = base; set(&mut p, *v);
                let mut c = VoiceChain::new(); c.restart(p);
                bands(&x.iter().zip(&on).map(|(v, o)| c.run(*v, *o)).collect::<Vec<f32>>())
            }).collect();
            let top = b[0].iter().chain(&b[1]).cloned().fold(-200.0, f32::max);
            let d = b[0].iter().zip(&b[1]).filter(|(a, c)| a.max(**c) > top - 60.0).map(|(a, c)| (a - c).abs()).fold(0.0, f32::max);
            if d < 3.0 { weak.push(format!("{name}/{label}: {d:.1} dB")) }
        }
        // Verdichtung ändert nicht den Klang, sondern bringt laute und leise Silben näher zusammen
        // (jede zweite Silbe 12 dB leiser)
        let y = |c: f32| { let mut ch = VoiceChain::new(); ch.restart(VoiceParams { compress: c, ..base });
            x.iter().enumerate().map(|(i, v)| ch.run(if (i as f32 / FS * 3.3) as usize % 2 == 1 { v * 0.25 } else { *v }, on[i])).collect::<Vec<f32>>() };
        let gap = |y: &[f32]| { let (mut e, mut n) = ([0f64; 2], [0usize; 2]);
            for i in 48_000..y.len() { if on[i] { let k = (i as f32 / FS * 3.3) as usize % 2; e[k] += (y[i] as f64).powi(2); n[k] += 1 } }
            10.0 * ((e[0] / n[0] as f64) / (e[1] / n[1] as f64)).log10() };
        let (g0, g1) = (gap(&y(0.0)), gap(&y(1.0)));
        if g0 - g1 < 3.0 { weak.push(format!("{name}/Verdichtung: Abstand laut/leise {g0:.1} → {g1:.1} dB")) }
    }
    assert!(weak.is_empty(), "Regler ohne hörbare Wirkung: {weak:?}");
}

/// Einen laufenden Sound vorzeitig beenden: Er verstummt binnen 20 ms ohne Knacken, ein anderer
/// gleichzeitig laufender Sound spielt ungestört weiter.
#[test]
fn sound_vorzeitig_stoppen() {
    let mk = |name: &str, f: f64| {
        let (src, dst) = (tmp(&format!("{name}.wav")), tmp(&format!("{name}.sbc")));
        let d: Vec<f32> = (0..48_000 * 3).flat_map(|i| { let v = 0.2 * (std::f64::consts::TAU * f * i as f64 / 48_000.0).sin() as f32; [v, v] }).collect();
        write_wav(&src, 48_000, 2, &d);
        decode::import(&src, &dst).unwrap();
        dst
    };
    let (a, b) = (mk("stopp_a", 440.0), mk("stopp_b", 1000.0));
    let (mut m, mut h) = mixer();
    let _ = h.cmd.push(Cmd::Settings(Settings { gate: false, auto_level: false, ..Default::default() }));
    let st = Streamer::start();
    let va = st.open(1, &a, None, 0, 1.0, 0.0).unwrap();
    let ida = va.id;
    let _ = h.cmd.push(Cmd::PlaySound(va));
    let _ = h.cmd.push(Cmd::PlaySound(st.open(2, &b, None, 0, 1.0, 0.0).unwrap()));
    std::thread::sleep(std::time::Duration::from_millis(60));
    let mut out = Vec::new();
    let stop_at = 48_000 / 2;
    for k in 0..(48_000 / 240) {
        if k * 240 == stop_at { let _ = h.cmd.push(Cmd::StopSound(ida)); }
        let (mut o, mut mo) = ([0f32; 240], [[0f32; 2]; 240]);
        m.render(&[0.0; 240], &mut o, &mut mo);
        out.extend(o);
        std::thread::sleep(std::time::Duration::from_millis(4));
    }
    let before = (tone(&out[12_000..stop_at], 440.0), tone(&out[12_000..stop_at], 1000.0));
    let after = (tone(&out[stop_at + 960..], 440.0), tone(&out[stop_at + 960..], 1000.0));
    println!("440 Hz: {:.3} → {:.4}, 1 kHz: {:.3} → {:.3}", before.0, after.0, before.1, after.1);
    assert!(after.0 < before.0 * 0.01, "gestoppter Sound läuft weiter");
    assert!((after.1 / before.1 - 1.0).abs() < 0.05, "anderer Sound wurde mit gestoppt");
    let w = &out[stop_at - 480..stop_at + 1500];
    assert!(click(w) < click(&out[12_000..stop_at]) * 1.2, "Knacken beim Stoppen");
}

/// Kopf weg vom Mikrofon, in den Raum gesprochen: leiser, dumpfer, mit Raumhall und Lüfterrauschen. Der Filter
/// muss die eigene Stimme trotzdem durchlassen (in 0.1.5 nur zu einem Viertel).
#[test]
fn stimme_auf_abstand_kommt_durch() {
    use engine::{denoise::Denoiser, reverb::Reverb};
    let mut seed = 77u32;
    let mut rnd = move || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed as i32 as f32 / 2.147e9 };
    let near = talk(125.0, 6.0);
    let far = talk(125.0, 6.0);
    let (mut rev, mut lp, mut fan) = (Reverb::new(), biquad::Biquad::lowpass(FS, 2500.0), biquad::Biquad::lowpass(FS, 400.0));
    // nah -24 dBFS, auf Abstand 22 dB leiser
    let s = 0.063 / rms(&near);
    let g = 0.08;
    let mut x: Vec<f32> = near.iter().map(|v| v * s).collect();
    x.extend(far.iter().map(|v| { let v = v * s; (lp.run(v) * 0.6 + v * 0.4 + rev.run(v, 0.6) * 1.6) * g }));
    let x: Vec<f32> = x.iter().map(|v| v + rnd() * 0.0009 + fan.run(rnd()) * 0.02).collect();
    let mut d = Denoiser::new();
    let lat = engine::denoise::LATENCY;
    let n = near.len();
    let (mut talking, mut open) = (0, 0);
    for (i, v) in x.iter().enumerate() {
        d.run(*v);
        // nur kräftige Stellen der Silben, erst nach einer halben Sekunde auf Abstand
        if i >= n + 24_000 + lat && i % 240 == 0 && far[i - lat - n].abs() > 0.0 {
            let k = i - lat - n;
            let lvl = far[k.saturating_sub(240)..k + 1].iter().fold(0f32, |m, v| m.max(v.abs()));
            if lvl > 0.1 { talking += 1; if d.is_open() { open += 1 } }
        }
    }
    let share = open as f32 / talking as f32;
    println!("auf Abstand: Tor offen bei {:.0} %", share * 100.0);
    assert!(share > 0.85, "Stimme auf Abstand wird verschluckt: {share}");
}

/// Erst lange weit weg (die Pegelautomatik dreht hoch), dann wieder nah und laut: Sie muss sofort zurücknehmen,
/// sonst drückt der Begrenzer die Stimme platt und es klingt übersteuert.
#[test]
fn pegelautomatik_faengt_lauter_werden_sofort_ab() {
    let quiet = talk(125.0, 8.0);
    let loud = talk(125.0, 1.0);
    let mut lev = Leveler::new(TARGET_LUFS);
    // weit weg: -40 dBFS, dann nah und laut: -10 dBFS
    let s = 0.01 / rms(&quiet);
    for v in &quiet { lev.run(v * s, true); }
    let high = lev.gain_db();
    // 30 dB lauter; nach 100 ms muss die Automatik den Großteil davon zurückgenommen haben
    for v in &loud[..4800] { lev.run(v * s * 31.6, true); }
    let after = lev.gain_db();
    println!("Automatik: {high:+.1} dB, 100 ms nach dem Lauterwerden {after:+.1} dB");
    assert!(high > 15.0 && after < high - 15.0, "Automatik reagiert zu langsam: {high} -> {after}");
}

/// „Musik nur für dich“ ändert nur den eigenen Kopfhörer; was die anderen hören, bleibt genau gleich.
#[test]
fn musik_nur_fuer_mich() {
    let d: Vec<f32> = (0..48_000 * 3 * 2).map(|i| 0.2 * (TAU * 440.0 * (i / 2) as f32 / FS).sin()).collect();
    write_wav(&tmp("me.wav"), 48_000, 2, &d);
    decode::import(&tmp("me.wav"), &tmp("me.sbc")).unwrap();
    let run = |me: f32, mirror: bool| {
        let (mut m, mut h) = mixer();
        let _ = h.cmd.push(Cmd::Settings(Settings { gate: false, auto_level: false, echo: false, music_db: 0.0, music_me_db: me, self_listen: mirror, ..Default::default() }));
        let st = Streamer::start();
        let _ = h.cmd.push(Cmd::PlayMusic(st.open(3, &tmp("me.sbc"), None, 0, 1.0, 0.0).unwrap()));
        std::thread::sleep(std::time::Duration::from_millis(50));
        let (mut out, mut mon) = (Vec::new(), Vec::new());
        for b in 0..400 {
            let (mut o, mut mo) = ([0f32; 240], [[0f32; 2]; 240]);
            m.render(&[0.0; 240], &mut o, &mut mo);
            if b >= 200 { out.extend(o); mon.extend(mo.iter().map(|f| f[0])); }
            if b % 4 == 0 { std::thread::sleep(std::time::Duration::from_millis(4)) }
        }
        (rms(&out), rms(&mon))
    };
    for mirror in [false, true] {
        let (o0, h0) = run(0.0, mirror);
        let (o1, h1) = run(-12.0, mirror);
        println!("Spiegel {mirror}: andere {:.1} → {:.1} dB, Kopfhörer {:.1} → {:.1} dB", 20.0 * o0.log10(), 20.0 * o1.log10(), 20.0 * h0.log10(), 20.0 * h1.log10());
        assert!(o0 > 0.01 && h0 > 0.01, "Musik läuft");
        assert!((20.0 * (o1 / o0).log10()).abs() < 0.2, "die anderen hören gleich laut");
        assert!((20.0 * (h0 / h1).log10() - 12.0).abs() < 1.0, "im Kopfhörer 12 dB leiser");
    }
}

/// Wortanfänge nach einer Pause sind vollständig da: hart einsetzende Vokale, Zischlaute (s, sch) und gehauchte
/// Anfänge (t). Früher hielt die Stoßsperre harte Anfänge für einen Schlag, und Zischlaute warteten auf RNNoise.
#[test]
fn wortanfaenge_werden_nicht_verschluckt() {
    use engine::denoise::{Denoiser, LATENCY};
    let mut seed = 4711u32;
    let mut rnd = move || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed as i32 as f32 / 2.147e9 };
    let hiss = |hz: f32, secs: f32, rise: f32, amp: f32, rnd: &mut dyn FnMut() -> f32| -> Vec<f32> {
        let mut hp = biquad::Biquad::highpass(FS, hz);
        (0..(secs * FS) as usize).map(|i| amp * (i as f32 / (rise * FS)).min(1.0) * hp.run(rnd())).collect()
    };
    let loud = 0.08 / rms(&vowel(120.0, 0.3));
    let v = |secs: f32| -> Vec<f32> { vowel(120.0, secs).iter().map(|x| x * loud).collect() };
    let mut x: Vec<f32> = talk(120.0, 4.0);
    let s = 0.08 / rms(&x);
    x.iter_mut().for_each(|v| *v *= s);
    let mut at = vec![];
    for (name, start) in [("s", hiss(4000.0, 0.14, 0.02, 0.06, &mut rnd)), ("sch", hiss(1800.0, 0.12, 0.01, 0.05, &mut rnd)), ("t", hiss(2500.0, 0.06, 0.0005, 0.06, &mut rnd)), ("Vokal", v(0.1))] {
        for _ in 0..5 {
            x.extend(vec![0.0; 57_600]);
            at.push((name, x.len(), start.len()));
            x.extend(&start);
            x.extend(v(0.25));
        }
    }
    x.extend(vec![0.0; LATENCY]);
    let mut d = Denoiser::new();
    let y: Vec<f32> = x.iter().map(|v| d.run(v + rnd() * 0.0009)).collect();
    for (name, a, n) in at {
        let kept = db(energy(&y[a + LATENCY - 1..a + LATENCY - 1 + n]), energy(&x[a..a + n]));
        println!("Wortanfang {name}: {kept:+.1} dB");
        // Reines Rauschen senkt RNNoise bis auf seine Grenze ab (-10,5 dB), ganz fehlen darf es nie
        assert!(kept > if name == "Vokal" { -3.0 } else { -12.0 }, "Wortanfang {name} verschluckt: {kept:.1} dB");
    }
}

/// Auch Heller, Dunkler und eigene Stimmen setzen sofort ein: Der Anfang einer Silbe hat schon die verstellte Tonhöhe.
#[test]
fn heller_und_dunkler_verstellen_ab_dem_ersten_laut() {
    for (name, full) in [("Heller", VoiceParams::BRIGHT), ("Dunkler", VoiceParams::DARK)] {
        let p = VoiceParams { pitch: full.pitch, formant: full.formant, ..VoiceParams::CLEAN };
        let lat = p.latency();
        for real in [110.0f32, 150.0, 210.0] {
            let mut x = vec![0f32; 9_600];
            for _ in 0..10 { x.extend(vowel(real, 0.2)); x.extend(vec![0.0; 9_600]); }
            let mut c = VoiceChain::new();
            c.restart(p);
            let y: Vec<f32> = x.iter().chain(std::iter::repeat(&0.0).take(lat)).map(|v| c.run(*v, true)).collect();
            let mut worst = 0f32;
            for k in 0..10 {
                let s = 9_600 + k * 19_200;
                // erste 25 ms: steckt die echte Stimme noch darin (gleiche Wellenform, höchstens 1 ms versetzt)?
                let a = &x[s..s + 1_200];
                let same = (0..=96).map(|o| {
                    let b = &y[s + lat + o - 48..s + lat + o - 48 + 1_200];
                    a.iter().zip(b).map(|(p, q)| p * q).sum::<f32>() / (energy(a) * energy(b)).sqrt().max(1e-9)
                }).fold(0f32, f32::max);
                worst = worst.max(same);
            }
            println!("{name}, {real} Hz: Übereinstimmung mit der echten Stimme am Anfang höchstens {worst:.2}");
            assert!(worst < 0.6, "{name}: Anfang noch in der echten Stimme ({worst:.2})");
        }
    }
}
