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
    let seg = &x[..n + 1100];
    let mut r = vec![0f32; 1100];
    for lag in 59..1100 {
        let (mut c, mut a, mut b) = (0f32, 0f32, 0f32);
        for i in 0..n { c += seg[i] * seg[i + lag]; a += seg[i] * seg[i]; b += seg[i + lag] * seg[i + lag]; }
        r[lag] = c / (a * b).sqrt().max(1e-9);
    }
    // ab dem ersten Nulldurchgang der erste Gipfel nahe am Maximum, sonst Oktavfehler
    let z = (60..1099).find(|&l| r[l] < 0.3).unwrap_or(60);
    let mx = r[z..].iter().fold(0f32, |m, v| m.max(*v));
    let lag = (z..1099).find(|&l| r[l] >= 0.97 * mx && r[l] >= r[l - 1] && r[l] >= r[l + 1]).unwrap_or(1);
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
fn presets_sind_sauber() {
    // Alle Presets: endlich, hörbar, nicht übersteuert, still bei Stille
    let x = vowel(130.0, 3.0);
    for (n, p) in [("klar", VoiceParams::CLEAN), ("krimi", VoiceParams::CRIME), ("heller", VoiceParams::BRIGHT), ("dunkler", VoiceParams::DARK),
                   ("megafon", VoiceParams::MEGAPHONE), ("funk", VoiceParams::RADIO), ("heli", VoiceParams::HELI)] {
        let mut lev = Leveler::new(TARGET_LUFS);
        let mut c = VoiceChain::new();
        c.restart(p);
        let y: Vec<f32> = x.iter().map(|v| { let v = lev.run(*v, true); c.run(v, true) }).collect();
        assert!(y.iter().all(|v| v.is_finite()));
        let mut l = Loudness::new();
        for v in &y[96_000..] { l.push(*v, *v); }
        let lu = l.integrated();
        let pk = y[96_000..].iter().fold(0f32, |m, v| m.max(v.abs()));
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

/// Musik (500 Hz Klick-Impuls) und Gesang (Echo der Musik mit Verzögerung) müssen im Ausgang zusammenfallen.
#[test]
fn gesang_liegt_auf_dem_takt() {
    // Dritter Fall ist die Gegenprobe: ohne Ausgleich muss die Messung durchfallen
    for (preset, sync_on) in [(VoiceParams::CLEAN, true), (VoiceParams::DARK, true), (VoiceParams::CLEAN, false)] {
        let mut d = vec![0f32; 48_000 * 4 * 2];
        for k in 1..7 { for i in 0..480 { let v = 0.8 * (TAU * 1000.0 * i as f32 / FS).sin() * (1.0 - i as f32 / 480.0); let p = (k * 24_000 + i) * 2; d[p] = v; d[p + 1] = v; } }
        write_wav(&tmp("klick.wav"), 48_000, 2, &d);
        decode::import(&tmp("klick.wav"), &tmp("klick.sbc")).unwrap();
        let (mut m, mut h) = mixer();
        let delay = 3600usize; // 75 ms Hörweg und Mikrofonweg
        let _ = h.cmd.push(Cmd::Settings(Settings { sync: if sync_on { delay as f32 } else { 0.0 }, gate: false, auto_level: false, music_db: 0.0, ..Default::default() }));
        let _ = h.cmd.push(Cmd::Preset(preset));
        let st = Streamer::start();
        let _ = h.cmd.push(Cmd::PlayMusic(st.open(1, &tmp("klick.sbc"), None, 0, 1.0, 0.0).unwrap()));
        std::thread::sleep(std::time::Duration::from_millis(30));
        let (mut mon_hist, mut out_all) = (vec![0f32; 0], vec![0f32; 0]);
        for b in 0..(48_000 * 4 / 240) {
            // Stimme spielt exakt, was im Kopfhörer zu hören war, um `delay` später
            let mic: Vec<f32> = (0..240).map(|i| { let t = b * 240 + i; if t >= delay { mon_hist.get(t - delay).copied().unwrap_or(0.0) } else { 0.0 } }).collect();
            let (mut o, mut mo) = ([0f32; 240], [[0f32; 2]; 240]);
            m.render(&mic, &mut o, &mut mo);
            mon_hist.extend(mo.iter().map(|v| v[0]));
            out_all.extend(o);
            std::thread::sleep(std::time::Duration::from_millis(5)); // Echtzeit, sonst kommt der Nachschub nicht mit
        }
        // Energie um den 4. Schlag: Musik und Gesang müssen in einem Fenster liegen
        let beat = 4 * 24_000 + delay + preset.latency();
        let w = |a: usize, b: usize| out_all[a..b].iter().map(|v| v * v).sum::<f32>();
        let near = w(beat - 480, beat + 1200);
        let all = w(beat - 12_000, beat + 12_000);
        println!("Anteil der Energie im Schlagfenster: {:.1} %", near / all * 100.0);
        if sync_on { assert!(near / all > 0.97) } else { assert!(near / all < 0.9) }
    }
}

#[test]
fn mischer_wechsel_ohne_knacken_und_grenze() {
    let (mut m, mut h) = mixer();
    let _ = h.cmd.push(Cmd::Settings(Settings { gate: false, reverb: 0.4, ..Default::default() }));
    let x = vowel(140.0, 12.0);
    let ps = [VoiceParams::CRIME, VoiceParams::RADIO, VoiceParams::HELI, VoiceParams::CLEAN, VoiceParams::MEGAPHONE, VoiceParams::BRIGHT];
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
    let x = vowel(130.0, 20.0);
    for (n, p) in [("klar", VoiceParams::CLEAN), ("krimi", VoiceParams::CRIME), ("funk", VoiceParams::RADIO), ("heli", VoiceParams::HELI)] {
        let (mut m, mut h) = mixer();
        let _ = h.cmd.push(Cmd::Settings(Settings { reverb: 0.3, ..Default::default() }));
        let _ = h.cmd.push(Cmd::Preset(p));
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
        let ps = [VoiceParams::CRIME, VoiceParams::BRIGHT, VoiceParams::DARK, VoiceParams::MEGAPHONE, VoiceParams::RADIO, VoiceParams::HELI, VoiceParams::CLEAN];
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
