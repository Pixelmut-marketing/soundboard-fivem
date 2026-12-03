//! Stimmverschiebung in Echtzeit: Tonhöhenerkennung + TD-PSOLA.
//! Tonhöhe und Klangfarbe (Formanten) lassen sich getrennt einstellen.
use crate::{FS, biquad::Biquad};

const N: usize = 8192;
const MASK: u64 = N as u64 - 1;
/// Feste Verzögerung in Samples (32 ms).
pub const LATENCY: usize = 1536;
const DEC: usize = 4;
const WIN: usize = 360; // 30 ms bei 12 kHz
const LAG_MIN: usize = 24; // 500 Hz
const LAG_MAX: usize = 160; // 75 Hz
const DN: usize = 1024;

pub struct Shifter {
    inp: Vec<f32>, low: Vec<f32>, out: Vec<f32>, n: u64,
    dec: Vec<f32>, dn: usize, lp: [Biquad; 2],
    period: f32, voiced: bool,
    mark: f64,  // letzte Analysemarke (Eingangszeit)
    ts: f64,    // nächste Synthesemarke (Eingangszeit)
    pub ratio: f32, pub formant: f32,
}

impl Shifter {
    pub fn new() -> Self {
        Self {
            inp: vec![0.0; N], low: vec![0.0; N], out: vec![0.0; N], n: N as u64,
            dec: vec![0.0; DN], dn: 0, lp: [Biquad::lowpass(FS, 900.0); 2],
            period: 240.0, voiced: false, mark: N as f64, ts: N as f64, ratio: 1.0, formant: 1.0,
        }
    }
    pub fn reset(&mut self) {
        self.inp.fill(0.0); self.low.fill(0.0); self.out.fill(0.0); self.dec.fill(0.0);
        self.lp.iter_mut().for_each(Biquad::reset);
        self.voiced = false;
        self.period = 240.0;
        self.ts = self.n as f64;
        self.mark = self.n as f64;
    }
    /// Erkannte Grundfrequenz, 0 wenn stimmlos.
    pub fn f0(&self) -> f32 { if self.voiced { FS / self.period } else { 0.0 } }

    fn detect(&mut self) {
        let need = WIN + LAG_MAX;
        let at = |k: usize| self.dec[(self.dn + DN - need + k) & (DN - 1)];
        let mut buf = [0f32; WIN + LAG_MAX];
        for (k, b) in buf.iter_mut().enumerate() { *b = at(k); }
        let x = &buf[LAG_MAX..];
        let ex: f32 = x.iter().map(|v| v * v).sum();
        if ex < WIN as f32 * 1e-7 { self.voiced = false; return; }
        let mut r = [0f32; LAG_MAX + 2];
        let mut best = 0f32;
        for lag in LAG_MIN - 1..=LAG_MAX {
            let y = &buf[LAG_MAX - lag..LAG_MAX - lag + WIN];
            let (mut c, mut e) = (0f32, 0f32);
            for (a, b) in x.iter().zip(y) { c += a * b; e += b * b; }
            r[lag] = 2.0 * c / (ex + e + 1e-9);
            if lag >= LAG_MIN { best = best.max(r[lag]); }
        }
        if best < 0.6 { self.voiced = false; return; }
        // erster lokaler Gipfel nahe am Maximum, vermeidet Oktavfehler
        let mut pick = 0;
        for lag in LAG_MIN..LAG_MAX {
            if r[lag] >= 0.9 * best && r[lag] >= r[lag - 1] && r[lag] >= r[lag + 1] { pick = lag; break; }
        }
        if pick == 0 { self.voiced = false; return; }
        let (a, b, c) = (r[pick - 1], r[pick], r[pick + 1]);
        let d = a - 2.0 * b + c;
        let off = if d.abs() > 1e-9 { (0.5 * (a - c) / d).clamp(-0.5, 0.5) } else { 0.0 };
        let p = (pick as f32 + off) * DEC as f32;
        self.period = if self.voiced && (p / self.period - 1.0).abs() < 0.2 { self.period + (p - self.period) * 0.6 } else { p };
        self.voiced = true;
    }

    #[inline]
    fn read(&self, pos: f64) -> f32 {
        let i = pos.floor();
        let t = (pos - i) as f32;
        let i = i as u64;
        let g = |k: u64| self.inp[(k & MASK) as usize];
        let (a, b, c, d) = (g(i.wrapping_sub(1)), g(i), g(i + 1), g(i + 2));
        let c1 = 0.5 * (c - a);
        let c2 = a - 2.5 * b + 2.0 * c - 0.5 * d;
        let c3 = 0.5 * (d - a) + 1.5 * (b - c);
        ((c3 * t + c2) * t + c1) * t + b
    }

    fn grain(&mut self) {
        let f = self.formant.clamp(0.5, 2.0) as f64;
        let maxp = (LATENCY as f64 - 16.0) / (1.15 + 1.0 / f);
        let p = if self.voiced { (self.period as f64).min(maxp) } else { 240.0 };
        // Analysemarke in Periodenschritten bis höchstens ts führen
        while self.mark + p <= self.ts {
            let mut m = self.mark + p;
            if self.voiced {
                let s = (p * 0.12) as i64;
                let (c, mut bi, mut bv) = (m.round() as i64, 0, f32::MIN);
                for k in -s..=s {
                    let idx = c + k;
                    if idx >= self.n as i64 { break; }
                    let v = self.low[(idx as u64 & MASK) as usize] - (k as f32 / (s.max(1) as f32)).powi(2) * 1e-4;
                    if v > bv { bv = v; bi = k; }
                }
                // Gipfel zwischen den Samples, sonst wackelt die Periode um ein Sample
                let g = |k: i64| self.low[((c + k) as u64 & MASK) as usize];
                let (a, b, d) = (g(bi - 1), g(bi), g(bi + 1));
                let q = a - 2.0 * b + d;
                let off = if q < -1e-9 { (0.5 * (a - d) / q).clamp(-0.5, 0.5) } else { 0.0 };
                m = (c + bi) as f64 + off as f64;
            }
            self.mark = m;
        }
        let ratio = if self.voiced { self.ratio.clamp(0.4, 2.5) as f64 } else { 1.0 };
        let half = p / f;
        let spacing = p / ratio;
        let gain = (spacing / half) as f32;
        let center = self.ts + LATENCY as f64;
        let start = (center - half).ceil() as u64;
        let end = (center + half).floor() as u64;
        for o in start..=end {
            let d = o as f64 - center;
            let w = 0.5 + 0.5 * (std::f64::consts::PI * d / half).cos();
            if o >= self.n {
                let v = self.read(self.mark + d * f) * w as f32 * gain;
                self.out[(o & MASK) as usize] += v;
            }
        }
        self.ts += spacing;
    }

    #[inline]
    pub fn run(&mut self, x: f32) -> f32 {
        let i = (self.n & MASK) as usize;
        self.inp[i] = x;
        let y = self.lp[0].run(x);
        let l = self.lp[1].run(y);
        self.low[i] = l;
        if self.n % DEC as u64 == 0 {
            self.dec[self.dn & (DN - 1)] = l;
            self.dn = (self.dn + 1) & (DN - 1);
            if self.n % 256 == 0 { self.detect(); }
        }
        let o = self.out[i];
        self.out[i] = 0.0;
        self.n += 1;
        let f = self.formant.clamp(0.5, 2.0) as f64;
        let maxp = (LATENCY as f64 - 16.0) / (1.15 + 1.0 / f);
        loop {
            let p = if self.voiced { (self.period as f64).min(maxp) } else { 240.0 };
            // Eine Periode Fensterhälfte plus 0,12 Perioden Suchbereich müssen vorliegen
            if self.ts + p * 1.13 + 4.0 > self.n as f64 { break; }
            self.grain();
        }
        o
    }
}
