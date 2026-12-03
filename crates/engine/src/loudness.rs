//! Lautheit nach ITU-R BS.1770 (48 kHz).
use crate::biquad::Biquad;

#[derive(Clone, Copy)]
pub struct KWeight { a: Biquad, b: Biquad }
impl KWeight {
    pub fn new() -> Self {
        Self {
            a: Biquad::raw([1.535_124_9, -2.691_696_2, 1.198_392_8], [-1.690_659_3, 0.732_480_8]),
            b: Biquad::raw([1.0, -2.0, 1.0], [-1.990_047_5, 0.990_072_25]),
        }
    }
    #[inline]
    pub fn run(&mut self, x: f32) -> f32 { let y = self.a.run(x); self.b.run(y) }
}

/// Integrierte Lautheit mit absolutem und relativem Gate.
pub struct Loudness { k: [KWeight; 2], sub: f64, n: usize, subs: Vec<f64> }
impl Loudness {
    const SUB: usize = 4800; // 100 ms
    pub fn new() -> Self { Self { k: [KWeight::new(); 2], sub: 0.0, n: 0, subs: Vec::new() } }
    pub fn push(&mut self, l: f32, r: f32) {
        let (a, b) = (self.k[0].run(l) as f64, self.k[1].run(r) as f64);
        self.sub += a * a + b * b;
        self.n += 1;
        if self.n == Self::SUB { self.subs.push(self.sub / Self::SUB as f64); self.sub = 0.0; self.n = 0; }
    }
    pub fn integrated(&self) -> f32 {
        let lu = |p: f64| -0.691 + 10.0 * (p + 1e-15).log10();
        let mut blocks: Vec<f64> = self.subs.windows(4).map(|w| w.iter().sum::<f64>() / 4.0).collect();
        if blocks.is_empty() {
            // Sehr kurzer Sound: alles Vorhandene mitteln.
            let total = self.subs.iter().sum::<f64>() * Self::SUB as f64 + self.sub;
            let n = self.subs.len() * Self::SUB + self.n;
            if n == 0 { return -70.0; }
            blocks.push(total / n as f64);
        }
        blocks.retain(|p| lu(*p) > -70.0);
        if blocks.is_empty() { return -70.0; }
        let mean = blocks.iter().sum::<f64>() / blocks.len() as f64;
        let g = lu(mean) - 10.0;
        let kept: Vec<f64> = blocks.into_iter().filter(|p| lu(*p) > g).collect();
        lu(kept.iter().sum::<f64>() / kept.len() as f64) as f32
    }
}
