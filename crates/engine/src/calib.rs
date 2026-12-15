//! Takt-Ausgleich: misst, wie lange es von der Wiedergabe im Kopfhörer bis zum Mikrofon dauert.
use crate::{FS, RATE};
use std::f32::consts::TAU;

const CHIRP: usize = 2400; // 50 ms
const GAP: usize = 24_000; // 500 ms
const REPEATS: usize = 6;
const MAX_DELAY: usize = 19_200; // 400 ms

pub struct Calibration {
    rec: Vec<f32>, n: usize, chirp: Vec<f32>,
    /// Automatisch ermittelter Weg Kopfhörer → Mikrofon zum Zeitpunkt der Messung (Samples).
    /// Die Messung korrigiert nur, was die Geräte nicht selbst melden.
    pub route: f32,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum CalibError { TooQuiet, Unstable }

impl Calibration {
    pub fn new() -> Self {
        let chirp = (0..CHIRP).map(|i| {
            let t = i as f32 / FS;
            let len = CHIRP as f32 / FS;
            let ph = TAU * (800.0 * t + (5000.0 - 800.0) * t * t / (2.0 * len));
            let w = 0.5 - 0.5 * (TAU * i as f32 / CHIRP as f32).cos();
            ph.sin() * w
        }).collect();
        Self { rec: vec![0.0; GAP * REPEATS + MAX_DELAY], n: 0, chirp, route: 0.0 }
    }
    pub fn done(&self) -> bool { self.n >= self.rec.len() }
    /// Ein Sample: nimmt auf, liefert das Testsignal für den Kopfhörer.
    #[inline]
    pub fn tick(&mut self, mic: f32) -> f32 {
        if self.done() { return 0.0; }
        self.rec[self.n] = mic;
        let k = self.n % GAP;
        let o = if self.n < GAP * REPEATS && k < CHIRP { self.chirp[k] * 0.35 } else { 0.0 };
        self.n += 1;
        o
    }
    /// Verzögerung in Samples.
    pub fn analyse(&self) -> Result<f32, CalibError> {
        let e: f32 = self.chirp.iter().map(|v| v * v).sum();
        let mut found = Vec::new();
        // Der erste Durchlauf dient dem Einschwingen von Kopfhörer und Mikrofon.
        for r in 1..REPEATS {
            let s = r * GAP;
            let seg = &self.rec[s..s + MAX_DELAY + CHIRP];
            let (mut bi, mut bv) = (0, 0f32);
            for d in 0..MAX_DELAY {
                let w = &seg[d..d + CHIRP];
                let (mut c, mut p) = (0f32, 0f32);
                for (a, b) in w.iter().zip(&self.chirp) { c += a * b; p += a * a; }
                let v = c.abs() / ((p * e).sqrt() + 1e-6);
                if v > bv && p > 1e-6 { bv = v; bi = d; }
            }
            if bv > 0.45 { found.push(bi as f32); }
        }
        if found.len() < 3 { return Err(CalibError::TooQuiet); }
        found.sort_by(f32::total_cmp);
        let med = found[found.len() / 2];
        let ok = found.iter().filter(|v| (*v - med).abs() < 0.0015 * RATE as f32).count();
        if ok * 3 < found.len() * 2 { return Err(CalibError::Unstable); }
        Ok(med)
    }
}
