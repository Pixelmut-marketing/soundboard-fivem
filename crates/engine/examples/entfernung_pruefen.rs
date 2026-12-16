//! Prüfstand: Abstand zum Mikrofon wechselt. Erst nah, dann Kopf weg, dann weit weg in den Raum gesprochen,
//! dann wieder herankommen und dabei lauter werden, zuletzt nah und laut. Gemessen je Abschnitt: wie viel der
//! Stimme durchkommt, wie oft das Tor mitten im Reden zufällt, ob die Stoßsperre in die Stimme greift,
//! wie stark der Begrenzer am Ende eingreifen muss und wie unruhig die Verstärkung von Millisekunde zu
//! Millisekunde ist (das hört man als elektronisches Knistern).
//! Aufruf: cargo run --release --example entfernung_pruefen -- sprache.wav [ausgabeordner]
use engine::{FS, TARGET_LUFS, biquad::Biquad, denoise::{Denoiser, LATENCY}, dynamics::{Leveler, Limiter}, fx::{VoiceChain, VoiceParams}, reverb::Reverb};
use realfft::RealFftPlanner;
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
impl Rng { fn f(&mut self) -> f32 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 17; self.0 ^= self.0 << 5; self.0 as i32 as f32 / 2.147e9 } }

/// Abschnitt: Name, Dauer (s), Pegel am Anfang und Ende (dB gegenüber nah), Raumanteil 0..1 (weg vom Mikrofon)
const PARTS: [(&str, f32, f32, f32, f32); 6] = [
    ("nah (lernt die Stimme)", 10.0, 0.0, 0.0, 0.0),
    ("Kopf weggedreht", 8.0, -12.0, -12.0, 0.6),
    ("weit weg in den Raum", 8.0, -22.0, -22.0, 1.0),
    ("herankommen, lauter", 6.0, -22.0, 9.0, 1.0),
    ("nah und laut", 6.0, 9.0, 9.0, 0.0),
    ("wieder normal", 6.0, 0.0, 0.0, 0.0),
];

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let src = read_wav(Path::new(&a[0]));
    let out = a.get(1).map(Path::new);
    let g0 = 10f32.powf((-24.0 - db(rms(&src))) / 20.0);
    let total: usize = PARTS.iter().map(|p| (p.1 * FS) as usize).sum();
    let dry: Vec<f32> = src.iter().cycle().take(total).map(|v| v * g0).collect();
    // Mikrofon: Stimme mit Abstand (leiser, dumpfer, mehr Raum) plus Raumrauschen (Lüfter, Rechner)
    let mut rev = Reverb::new();
    let mut lp = Biquad::lowpass(FS, 2500.0);
    let mut fan = Biquad::lowpass(FS, 400.0);
    let mut r = Rng(4242);
    let mut mic = Vec::with_capacity(total);
    let mut noise = Vec::with_capacity(total);
    let mut gain_db = Vec::with_capacity(total);
    let mut bounds = vec![0usize];
    let mut i = 0;
    for p in PARTS {
        let n = (p.1 * FS) as usize;
        for k in 0..n {
            let t = k as f32 / n as f32;
            let gd = p.2 + (p.3 - p.2) * t;
            // beim Herankommen nimmt der Raumanteil mit ab
            let room = if p.2 != p.3 { p.4 * (1.0 - t).powi(2) } else { p.4 };
            let x = dry[i];
            let direct = x * (1.0 - 0.6 * room) + lp.run(x) * 0.6 * room;
            let w = rev.run(x, 0.6) * 1.6 * room;
            let v = (direct + w) * 10f32.powf(gd / 20.0);
            let nz = r.f() * 0.0009 + fan.run(r.f()) * 0.02;
            mic.push(v + nz);
            noise.push(nz);
            gain_db.push(gd);
            i += 1;
        }
        bounds.push(i);
    }
    let pk = mic.iter().fold(0f32, |m, v| m.max(v.abs()));
    eprintln!("Mikrofon: Spitze {:.1} dBFS", db(pk));

    // Kette wie in der App: Hochpass, Störfilter, Pegelautomatik, Stimme (Klar), Begrenzer
    let mut hp = Biquad::highpass(FS, 90.0);
    let mut dn = Denoiser::new();
    let mut lev = Leveler::new(TARGET_LUFS);
    let mut ch = VoiceChain::new();
    ch.restart(VoiceParams::CLEAN);
    let mut lim = Limiter::<1>::new(-1.5);
    let ceil = 10f32.powf(-1.5 / 20.0);
    let mut y = Vec::with_capacity(total);
    let mut pre = Vec::with_capacity(total);
    let mut open = Vec::with_capacity(total);
    let mut imp_on = Vec::with_capacity(total);
    let mut imp_g = Vec::with_capacity(total);
    let mut levg = Vec::with_capacity(total);
    let mut dno = Vec::with_capacity(total);
    for v in mic.iter().chain(std::iter::repeat(&0.0).take(LATENCY)) {
        let x = hp.run(*v);
        let d = dn.run(x);
        let o = dn.is_open();
        let (on, g, _) = dn.diag();
        let l = lev.run(d, o);
        let c = ch.run(l, o);
        pre.push(c);
        y.push(lim.run([c])[0]);
        open.push(o); imp_on.push(on); imp_g.push(g); levg.push(lev.gain_db()); dno.push(d);
    }
    // Laufzeit des Störfilters herausnehmen (Begrenzer: weitere 95 Samples)
    let shift = |v: &mut Vec<f32>, n: usize| { v.drain(..n); v.truncate(total) };
    shift(&mut y, LATENCY + 95); shift(&mut pre, LATENCY); shift(&mut dno, LATENCY);
    open.drain(..LATENCY); imp_on.drain(..LATENCY); imp_g.drain(..LATENCY); levg.drain(..LATENCY);
    eprintln!("eigene Stimme gelernt: {:.1} dBFS", 10.0 * (dn.diag().2 / 32768f32.powi(2)).log10());

    if std::env::var_os("STOSS").is_some() {
        let mut k = 1;
        while k < total {
            if !imp_on[k - 1] && imp_on[k] {
                let st = k; let mut mg = 1f32;
                while k < total && imp_on[k] { mg = mg.min(imp_g[k]); k += 1 }
                eprintln!("Stoß {:7.3}s {:4.0} ms, tiefste Durchlässigkeit {:.2}, Tor {}", st as f32 / FS, (k - st) as f32 / 48.0, mg, open[st]);
            }
            k += 1;
        }
    }
    // Spektrale Unruhe (das typische Blubbern und Zwitschern eines Rauschfilters): Verstärkung Ausgang/Eingang je
    // Frequenz und 10-ms-Schritt, wo die Stimme deutlich über dem Rauschen liegt. Gemessen wird, wie stark sie
    // von Schritt zu Schritt springt, und wie oft sie die Stimme um mehr als 10 dB absenkt.
    const N: usize = 1024;
    let fft = RealFftPlanner::<f32>::new().plan_fft_forward(N);
    let win: Vec<f32> = (0..N).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / N as f32).cos()).collect();
    let spec = |x: &[f32], at: usize| -> Vec<f32> {
        let mut b: Vec<f32> = (0..N).map(|i| x.get(at + i).copied().unwrap_or(0.0) * win[i]).collect();
        let mut o = fft.make_output_vec();
        fft.process(&mut b, &mut o).unwrap();
        o.iter().map(|c| c.norm_sqr()).collect()
    };
    let frames = total / 480 - 3;
    let mut npsd = vec![0f32; N / 2 + 1];
    for m in (0..frames).step_by(7) { for (a, b) in npsd.iter_mut().zip(spec(&noise, m * 480)) { *a += b } }
    let cnt = (0..frames).step_by(7).count() as f32;
    npsd.iter_mut().for_each(|v| *v /= cnt);
    let mut gains: Vec<Vec<Option<f32>>> = Vec::with_capacity(frames);
    for m in 0..frames {
        let (xs, ys) = (spec(&mic, m * 480), spec(&dno, m * 480));
        gains.push((0..=N / 2).map(|k| if (6..=86).contains(&k) && xs[k] > 10.0 * npsd[k] { Some((10.0 * (ys[k] / xs[k]).max(1e-3).log10()).min(3.0)) } else { None }).collect());
    }
    let mut ops: Vec<f32> = Vec::new();
    // Sprechstellen aus der trockenen Stimme (10-ms-Blöcke)
    let blk = 480;
    let dpk = dry.chunks(blk).map(rms).fold(0f32, f32::max);
    let talk: Vec<bool> = dry.chunks(blk).map(|c| rms(c) > dpk * 0.06).collect();
    println!("{:<24} {:>7} {:>8} {:>7} {:>8} {:>9} {:>9} {:>9} {:>8} {:>8} {:>6}", "Abschnitt", "offen", "Abbrüche", "Stöße", "Sperre", "Filter", "Automatik", "Begrenzer", "Unruhe", "Blubbern", "Löcher");
    for (pi, p) in PARTS.iter().enumerate() {
        let (s, e) = (bounds[pi], bounds[pi + 1]);
        let (bs, be) = (s / blk, e / blk);
        let tk: Vec<usize> = (bs..be).filter(|k| talk[*k]).collect();
        let op = tk.iter().filter(|k| open[*k * blk + blk / 2]).count() as f32 / tk.len().max(1) as f32;
        // Tor fällt zu, obwohl in den nächsten 300 ms weiter gesprochen wird
        let mut cuts = 0;
        for k in s + 1..e { if open[k - 1] && !open[k] { let b = k / blk; if (b..(b + 30).min(talk.len())).any(|j| talk[j]) { cuts += 1 } } }
        let mut hits = 0;
        for k in s + 1..e { if !imp_on[k - 1] && imp_on[k] { hits += 1 } }
        // Millisekunden mit Sprache, in denen die Stoßsperre die Stimme drückt
        let ms: Vec<usize> = (s / 48..e / 48).filter(|m| talk[m * 48 / blk]).collect();
        let held = ms.iter().filter(|m| imp_g[*m * 48 + 24] < 0.9).count() as f32 / ms.len().max(1) as f32;
        // was der Störfilter von der Stimme übrig lässt (gegenüber dem Mikrofon in Sprechstellen)
        let (mut ei, mut eo) = (0f32, 0f32);
        for k in &tk { for j in k * blk..(k + 1) * blk { ei += mic[j] * mic[j]; eo += dno[j] * dno[j]; } }
        let lg = (s..e).map(|k| levg[k]).fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(v), b.max(v)));
        // Begrenzer: wie weit die Kette darüber liegt (schlimmster Wert)
        let over = (s..e).map(|k| pre[k].abs()).fold(0f32, f32::max) / ceil;
        // wie lange der Begrenzer kräftig (mehr als 3 dB) zupacken muss, in Millisekunden
        let hard = (s / 48..e / 48).filter(|m| pre[m * 48..m * 48 + 48].iter().any(|v| v.abs() > ceil * 1.41)).count();
        eprint!("{hard}ms ");
        // Unruhe: wie stark sich das Verhältnis Ausgang/Eingang des Störfilters von Millisekunde zu Millisekunde
        // ändert, nur wo laut gesprochen wird (mittlere Änderung in dB)
        let (mut jit, mut nj, mut last) = (0f32, 0, None);
        for m in &ms {
            let a = rms(&mic[m * 48..m * 48 + 48]); let b = rms(&dno[m * 48..m * 48 + 48]);
            if a < 0.01 * 10f32.powf(gain_db[*m * 48] / 20.0) || b < 1e-5 { last = None; continue }
            let rr = db(b / a);
            if let Some(l) = last { jit += (rr - l as f32).abs(); nj += 1 }
            last = Some(rr);
        }
        let (mut fl, mut nf, mut holes, mut nh) = (0f32, 0, 0, 0);
        for m in s / 480 + 1..(e / 480).min(frames) {
            if !open[m * 480 + 240] { continue }
            for k in 0..=N / 2 {
                if let Some(g) = gains[m][k] { nh += 1; if g < -10.0 { holes += 1 } if let Some(h) = gains[m - 1][k] { fl += (g - h).abs(); nf += 1 } }
            }
        }
        ops.push(op);
        println!("{:<24} {:>6.0}% {:>8} {:>7} {:>7.1}% {:>+8.1}dB {:>+4.0}..{:<+4.0} {:>+8.1}dB {:>6.2}dB {:>6.2}dB {:>5.1}%",
            p.0, op * 100.0, cuts, hits, held * 100.0, 10.0 * (eo / ei.max(1e-12)).log10(), lg.0, lg.1, db(over), jit / nj.max(1) as f32, fl / nf.max(1) as f32, 100.0 * holes as f32 / nh.max(1) as f32);
    }
    if let Some(o) = out {
        std::fs::create_dir_all(o).unwrap();
        write_wav(&o.join("mikrofon.wav"), &mic);
        write_wav(&o.join("ausgang.wav"), &y);
    }
}
