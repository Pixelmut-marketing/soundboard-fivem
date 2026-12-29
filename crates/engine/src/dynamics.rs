//! Pegelbearbeitung: Gate, Kompressor, Pegelautomatik und Begrenzer.
use crate::{FS, db_to_lin, lin_to_db, loudness::KWeight};

fn coef(ms: f32) -> f32 { 1.0 - (-1.0 / (ms * 0.001 * FS)).exp() }

/// Gate mit Hysterese und Haltezeit. Öffnet schnell, schließt weich.
pub struct Gate { env: f32, gain: f32, hold: u32, open: bool, thr_open: f32, thr_close: f32, pub enabled: bool }
impl Gate {
    pub fn new() -> Self {
        let mut g = Self { env: 0.0, gain: 0.0, hold: 0, open: false, thr_open: 0.0, thr_close: 0.0, enabled: true };
        g.set_threshold(-50.0);
        g
    }
    pub fn set_threshold(&mut self, db: f32) { self.thr_open = db_to_lin(db); self.thr_close = db_to_lin(db - 6.0); }
    pub fn is_open(&self) -> bool { self.open || !self.enabled }
    #[inline]
    pub fn run(&mut self, x: f32) -> f32 {
        let a = x.abs();
        let k = if a > self.env { 0.02 } else { 0.0008 };
        self.env += (a - self.env) * k;
        if self.env > self.thr_open { self.open = true; self.hold = (0.25 * FS) as u32; }
        else if self.env < self.thr_close {
            if self.hold > 0 { self.hold -= 1 } else { self.open = false }
        }
        if !self.enabled { return x; }
        let t = if self.open { 1.0 } else { 0.0 };
        self.gain += (t - self.gain) * if self.open { 0.02 } else { 0.0006 };
        x * self.gain
    }
}

pub struct Compressor { env: f32, att: f32, rel: f32, pub thr: f32, pub ratio: f32, pub makeup: f32 }
impl Compressor {
    pub fn new(att_ms: f32, rel_ms: f32) -> Self { Self { env: -90.0, att: coef(att_ms), rel: coef(rel_ms), thr: 0.0, ratio: 1.0, makeup: 0.0 } }
    pub fn reset(&mut self) { self.env = -90.0 }
    #[inline]
    pub fn run(&mut self, x: f32) -> f32 {
        let l = lin_to_db(x.abs());
        let k = if l > self.env { self.att } else { self.rel };
        self.env += (l - self.env) * k;
        let over = (self.env - self.thr).max(0.0);
        let db = self.makeup - over * (1.0 - 1.0 / self.ratio);
        // unter der Schwelle (Pausen, leise Stellen) gibt es nichts zu rechnen
        if db == 0.0 { x } else { x * db_to_lin(db) }
    }
}

/// Langsame Pegelautomatik für das Mikrofon, gemessen nach K-Bewertung.
/// Friert bei Stille ein, damit Rauschen nicht hochgezogen wird.
/// Wird es plötzlich viel lauter (wieder nah am Mikrofon, lauter gesprochen), nimmt sie sofort zurück, statt erst
/// nach einer Sekunde: sonst müsste der Begrenzer am Ende die Stimme platt drücken, und das klingt übersteuert.
pub struct Leveler { k: KWeight, pow: f32, fast: f32, gain_db: f32, goal: f32, lin: f32, n: u32, pub target: f32, pub enabled: bool }
/// So weit darf es kurz (30 ms) über dem Ziel liegen, bevor sofort zurückgenommen wird (Vokale liegen darunter)
const FAST_OVER: f32 = 9.0;
impl Leveler {
    pub fn new(target: f32) -> Self { Self { k: KWeight::new(), pow: 1e-6, fast: 1e-6, gain_db: 0.0, goal: 1.0, lin: 1.0, n: 0, target, enabled: true } }
    pub fn gain_db(&self) -> f32 { self.gain_db }
    #[inline]
    pub fn run(&mut self, x: f32, active: bool) -> f32 {
        if !self.enabled { return x; }
        let w = self.k.run(x);
        if active { self.pow += (w * w - self.pow) * 2.1e-5; self.fast += (w * w - self.fast) * 7e-4; } // ca. 1 s und 30 ms
        self.n += 1;
        if self.n >= 480 {
            self.n = 0;
            if active {
                let lf = -0.691 + 10.0 * (2.0 * self.fast + 1e-12).log10();
                if lf + self.gain_db > self.target + FAST_OVER {
                    self.gain_db = (self.target + FAST_OVER - lf).max(-12.0);
                    // auch der langsame Pegel weiß jetzt, dass es lauter geworden ist
                    self.pow = self.pow.max(self.fast);
                }
                // Das Signal liegt später auf beiden Kanälen, daher +3 dB.
                let l = -0.691 + 10.0 * (2.0 * self.pow + 1e-12).log10();
                let want = (self.target - l).clamp(-12.0, 18.0);
                let step = if want < self.gain_db { 0.15 } else { 0.05 };
                self.gain_db += (want - self.gain_db).clamp(-step, step);
                self.goal = db_to_lin(self.gain_db);
            }
        }
        // Verstärkung weich nachführen, sonst knackt es an den Stufen.
        // zurück schneller (5 ms) als hoch (20 ms)
        let g = self.goal;
        self.lin += (g - self.lin) * if g < self.lin { 0.004 } else { 0.001 };
        x * self.lin
    }
}

/// Vorausschau des Begrenzers in Samples (2 ms).
pub const LOOKAHEAD: usize = 96;

/// Begrenzer mit Vorausschau. Garantiert |y| <= ceiling.
pub struct Limiter<const CH: usize> {
    delay: [[f32; CH]; LOOKAHEAD], minq: [(u64, f32); LOOKAHEAD], qh: usize, ql: usize,
    boxb: [f32; LOOKAHEAD], sum: f64, rel: f32, n: u64, ceiling: f32,
}
impl<const CH: usize> Limiter<CH> {
    pub fn new(ceiling_db: f32) -> Self {
        Self { delay: [[0.0; CH]; LOOKAHEAD], minq: [(0, 1.0); LOOKAHEAD], qh: 0, ql: 0,
               boxb: [1.0; LOOKAHEAD], sum: LOOKAHEAD as f64, rel: 1.0, n: 0, ceiling: db_to_lin(ceiling_db) }
    }
    #[inline]
    pub fn run(&mut self, x: [f32; CH]) -> [f32; CH] {
        let l = LOOKAHEAD;
        let pk = x.iter().fold(0f32, |m, v| m.max(v.abs()));
        let g = if pk > self.ceiling { self.ceiling / pk } else { 1.0 };
        // gleitendes Minimum über L+1 Werte
        while self.ql > 0 && self.minq[(self.qh + self.ql - 1) % l].1 >= g { self.ql -= 1; }
        if self.ql == l { self.qh = (self.qh + 1) % l; self.ql -= 1; }
        self.minq[(self.qh + self.ql) % l] = (self.n, g);
        self.ql += 1;
        while self.minq[self.qh].0 + (l as u64) <= self.n { self.qh = (self.qh + 1) % l; self.ql -= 1; }
        let m = self.minq[self.qh].1;
        self.rel = m.min(self.rel + (1.0 - self.rel) * 0.00025);
        let i = (self.n % l as u64) as usize;
        self.sum += (self.rel - self.boxb[i]) as f64;
        self.boxb[i] = self.rel;
        let gain = (self.sum / l as f64).min(1.0) as f32;
        // Ausgabe um L-1 Werte verzögert, damit Mittelwert und Minimum die Spitze abdecken.
        let o = self.delay[(i + 1) % l];
        self.delay[i] = x;
        self.n += 1;
        let c = self.ceiling;
        o.map(|v| (v * gain).clamp(-c, c))
    }
}
