//! Abtastratenwandlung: gefensterter Sinc, polyphasig.
use std::f64::consts::PI;

const PHASES: usize = 1024;

struct Table { taps: usize, t: Vec<f32> }
impl Table {
    fn new(taps: usize, cutoff: f64) -> Self {
        let mut t = vec![0f32; taps * (PHASES + 1)];
        let half = taps as f64 / 2.0;
        for p in 0..=PHASES {
            let frac = p as f64 / PHASES as f64;
            let row = &mut t[p * taps..(p + 1) * taps];
            let mut sum = 0.0;
            for (k, v) in row.iter_mut().enumerate() {
                let x = k as f64 - (half - 1.0) - frac;
                let s = if x.abs() < 1e-9 { cutoff } else { (PI * x * cutoff).sin() / (PI * x) };
                let u = (x / half).clamp(-1.0, 1.0);
                // Blackman-Harris
                let w = 0.35875 + 0.48829 * (PI * u).cos() + 0.14128 * (2.0 * PI * u).cos() + 0.01168 * (3.0 * PI * u).cos();
                let h = s * w;
                sum += h;
                *v = h as f32;
            }
            row.iter_mut().for_each(|v| *v = (*v as f64 / sum) as f32);
        }
        Self { taps, t }
    }
    #[inline]
    fn row(&self, frac: f64) -> (&[f32], &[f32], f32) {
        let pf = frac * PHASES as f64;
        let p = (pf as usize).min(PHASES - 1);
        (&self.t[p * self.taps..(p + 1) * self.taps], &self.t[(p + 1) * self.taps..(p + 2) * self.taps], (pf - p as f64) as f32)
    }
}

/// Wandler mit laufend veränderbarem Verhältnis (Eingang/Ausgang).
pub struct Resampler<const CH: usize> { tab: Table, hist: Vec<[f32; CH]>, w: usize, frac: f64 }
impl<const CH: usize> Resampler<CH> {
    /// `ratio` = Eingangsrate / Ausgangsrate, nur zur Wahl der Grenzfrequenz.
    pub fn new(taps: usize, ratio: f64) -> Self {
        let taps = if ratio > 1.0 { ((taps as f64 * ratio) as usize + 1) & !1 } else { taps };
        let cutoff = 0.94 / ratio.max(1.0);
        Self { tab: Table::new(taps, cutoff), hist: vec![[0.0; CH]; taps * 2], w: 0, frac: 0.0 }
    }
    /// Verzögerung in Eingangswerten.
    pub fn delay(&self) -> f64 { self.tab.taps as f64 / 2.0 }
    #[inline]
    fn push(&mut self, f: [f32; CH]) {
        let n = self.tab.taps;
        self.hist[self.w] = f;
        self.hist[self.w + n] = f;
        self.w = (self.w + 1) % n;
    }
    /// Ein Ausgangswert. `pull` liefert Eingangswerte oder None, wenn keine da sind.
    #[inline]
    pub fn next(&mut self, ratio: f64, mut pull: impl FnMut() -> Option<[f32; CH]>) -> Option<[f32; CH]> {
        while self.frac >= 1.0 {
            let f = pull()?;
            self.push(f);
            self.frac -= 1.0;
        }
        let (a, b, t) = self.tab.row(self.frac);
        let h = &self.hist[self.w..self.w + self.tab.taps];
        let mut o = [0f32; CH];
        for ((x, &ca), &cb) in h.iter().zip(a).zip(b) {
            let c = ca + (cb - ca) * t;
            for ch in 0..CH { o[ch] += x[ch] * c; }
        }
        self.frac += ratio;
        Some(o)
    }
}
