//! Biquad-Filter nach den RBJ-Formeln, Direktform 2 transponiert.
use std::f32::consts::{PI, SQRT_2};

#[derive(Clone, Copy, Default)]
pub struct Biquad {
    b0: f32, b1: f32, b2: f32, a1: f32, a2: f32,
    z1: f32, z2: f32,
}

impl Biquad {
    fn set(&mut self, b0: f32, b1: f32, b2: f32, a0: f32, a1: f32, a2: f32) {
        let k = 1.0 / a0;
        self.b0 = b0 * k; self.b1 = b1 * k; self.b2 = b2 * k;
        self.a1 = a1 * k; self.a2 = a2 * k;
    }
    pub fn set_lowpass(&mut self, fs: f32, f: f32, q: f32) {
        let w = 2.0 * PI * (f / fs).min(0.49);
        let (s, c) = w.sin_cos();
        let al = s / (2.0 * q);
        self.set((1.0 - c) * 0.5, 1.0 - c, (1.0 - c) * 0.5, 1.0 + al, -2.0 * c, 1.0 - al);
    }
    pub fn set_highpass(&mut self, fs: f32, f: f32, q: f32) {
        let w = 2.0 * PI * (f / fs).min(0.49);
        let (s, c) = w.sin_cos();
        let al = s / (2.0 * q);
        self.set((1.0 + c) * 0.5, -(1.0 + c), (1.0 + c) * 0.5, 1.0 + al, -2.0 * c, 1.0 - al);
    }
    pub fn set_peak(&mut self, fs: f32, f: f32, q: f32, db: f32) {
        let a = 10f32.powf(db / 40.0);
        let w = 2.0 * PI * (f / fs).min(0.49);
        let (s, c) = w.sin_cos();
        let al = s / (2.0 * q);
        self.set(1.0 + al * a, -2.0 * c, 1.0 - al * a, 1.0 + al / a, -2.0 * c, 1.0 - al / a);
    }
    /// Tiefenregal (Steilheit 1): hebt oder senkt alles unterhalb von `f`.
    pub fn set_lowshelf(&mut self, fs: f32, f: f32, db: f32) {
        let a = 10f32.powf(db / 40.0);
        let w = 2.0 * PI * (f / fs).min(0.49);
        let (s, c) = w.sin_cos();
        let al = s / 2.0 * SQRT_2;
        let k = 2.0 * a.sqrt() * al;
        self.set(a * ((a + 1.0) - (a - 1.0) * c + k), 2.0 * a * ((a - 1.0) - (a + 1.0) * c), a * ((a + 1.0) - (a - 1.0) * c - k),
                 (a + 1.0) + (a - 1.0) * c + k, -2.0 * ((a - 1.0) + (a + 1.0) * c), (a + 1.0) + (a - 1.0) * c - k);
    }
    pub fn set_highshelf(&mut self, fs: f32, f: f32, db: f32) {
        let a = 10f32.powf(db / 40.0);
        let w = 2.0 * PI * (f / fs).min(0.49);
        let (s, c) = w.sin_cos();
        let al = s / 2.0 * SQRT_2;
        let k = 2.0 * a.sqrt() * al;
        self.set(a * ((a + 1.0) + (a - 1.0) * c + k), -2.0 * a * ((a - 1.0) + (a + 1.0) * c), a * ((a + 1.0) + (a - 1.0) * c - k),
                 (a + 1.0) - (a - 1.0) * c + k, 2.0 * ((a - 1.0) - (a + 1.0) * c), (a + 1.0) - (a - 1.0) * c - k);
    }
    pub fn bandpass(fs: f32, f: f32, q: f32) -> Self {
        let mut b = Self::default();
        let w = 2.0 * PI * (f / fs).min(0.49);
        let (s, c) = w.sin_cos();
        let al = s / (2.0 * q);
        b.set(al, 0.0, -al, 1.0 + al, -2.0 * c, 1.0 - al);
        b
    }
    pub fn lowpass(fs: f32, f: f32) -> Self { let mut b = Self::default(); b.set_lowpass(fs, f, 1.0 / SQRT_2); b }
    pub fn highpass(fs: f32, f: f32) -> Self { let mut b = Self::default(); b.set_highpass(fs, f, 1.0 / SQRT_2); b }
    /// Direkte Koeffizienten (normiert auf a0 = 1), z. B. für die K-Bewertung.
    pub fn raw(b: [f32; 3], a: [f32; 2]) -> Self {
        Self { b0: b[0], b1: b[1], b2: b[2], a1: a[0], a2: a[1], z1: 0.0, z2: 0.0 }
    }
    pub fn reset(&mut self) { self.z1 = 0.0; self.z2 = 0.0; }
    #[inline]
    pub fn run(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}
