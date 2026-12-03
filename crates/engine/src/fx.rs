//! Stimmkette: Tonhöhe, Funk-Klang, Verzerrung, Rauschen, Rotor.
use crate::{FS, biquad::Biquad, db_to_lin, dynamics::Compressor, pitch::{self, Shifter}};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct VoiceParams {
    /// Halbtöne
    pub pitch: f32,
    /// Klangfarbe in Halbtönen, negativ = größerer Kopf
    pub formant: f32,
    pub low_cut: f32,
    pub high_cut: f32,
    /// 0..1
    pub drive: f32,
    /// 0..1, Mittenbetonung bei 1,6 kHz
    pub presence: f32,
    /// 0..1
    pub noise: f32,
    /// 0..1, Klick und Rauschfahne beim Sprechen
    pub squelch: f32,
    /// 0..1
    pub rotor: f32,
    /// 0..1
    pub compress: f32,
    pub gain_db: f32,
}

impl VoiceParams {
    pub const CLEAN: Self = Self { pitch: 0.0, formant: 0.0, low_cut: 0.0, high_cut: 0.0, drive: 0.0, presence: 0.0, noise: 0.0, squelch: 0.0, rotor: 0.0, compress: 0.0, gain_db: 0.0 };
    pub const CRIME: Self = Self { pitch: -7.0, formant: -3.5, high_cut: 6500.0, compress: 0.45, drive: 0.06, gain_db: 1.0, ..Self::CLEAN };
    pub const BRIGHT: Self = Self { pitch: 5.0, formant: 2.5, ..Self::CLEAN };
    pub const DARK: Self = Self { pitch: -4.0, formant: -2.0, ..Self::CLEAN };
    pub const MEGAPHONE: Self = Self { low_cut: 480.0, high_cut: 3800.0, drive: 0.55, presence: 0.9, compress: 0.7, gain_db: -1.0, ..Self::CLEAN };
    pub const RADIO: Self = Self { low_cut: 350.0, high_cut: 3000.0, drive: 0.35, presence: 0.45, noise: 0.22, squelch: 0.8, compress: 0.8, ..Self::CLEAN };
    pub const HELI: Self = Self { low_cut: 380.0, high_cut: 2900.0, drive: 0.4, presence: 0.5, noise: 0.15, squelch: 0.5, rotor: 0.5, compress: 0.85, ..Self::CLEAN };
    fn shifts(&self) -> bool { self.pitch.abs() > 0.01 || self.formant.abs() > 0.01 }
    pub fn latency(&self) -> usize { if self.shifts() { pitch::LATENCY } else { 0 } }
}

/// Schneller Zufall für Rauschen (xorshift).
struct Rng(u32);
impl Rng {
    #[inline]
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13; self.0 ^= self.0 >> 17; self.0 ^= self.0 << 5;
        self.0 as i32 as f32 / 2_147_483_648.0
    }
}

pub struct VoiceChain {
    p: VoiceParams,
    shift: Shifter,
    hp: [Biquad; 2], lp: [Biquad; 2], pres: Biquad, post: Biquad,
    comp: Compressor,
    rng: Rng, nbp: [Biquad; 2],
    was_open: bool, open_env: f32, click: f32, tail: f32,
    rot_ph: f32, rot_lp: Biquad, rot_bp: [Biquad; 2], whine: f32, rot_gain: f32,
    gain: f32,
}

impl VoiceChain {
    pub fn new() -> Self {
        let mut c = Self {
            p: VoiceParams::CLEAN, shift: Shifter::new(),
            hp: Default::default(), lp: Default::default(), pres: Biquad::default(), post: Biquad::default(),
            comp: Compressor::new(3.0, 90.0), rng: Rng(0x9E37_79B9),
            nbp: [Biquad::highpass(FS, 500.0), Biquad::lowpass(FS, 2800.0)],
            was_open: false, open_env: 0.0, click: 0.0, tail: 0.0,
            rot_ph: 0.0, rot_lp: Biquad::lowpass(FS, 160.0),
            rot_bp: [Biquad::highpass(FS, 250.0), Biquad::lowpass(FS, 1400.0)], whine: 0.0, rot_gain: 0.0, gain: 1.0,
        };
        c.set(VoiceParams::CLEAN);
        c
    }
    pub fn params(&self) -> &VoiceParams { &self.p }
    /// Parameter ändern, ohne den Klangzustand zu verlieren (Regler).
    pub fn set(&mut self, p: VoiceParams) {
        self.p = p;
        self.shift.ratio = (p.pitch / 12.0).exp2();
        self.shift.formant = (p.formant / 12.0).exp2();
        for (i, q) in [0.541f32, 1.306].into_iter().enumerate() {
            if p.low_cut > 0.0 { self.hp[i].set_highpass(FS, p.low_cut, q); }
            if p.high_cut > 0.0 { self.lp[i].set_lowpass(FS, p.high_cut, q); }
        }
        self.pres.set_peak(FS, 1600.0, 0.9, p.presence * 10.0);
        self.post.set_lowpass(FS, if p.high_cut > 0.0 { p.high_cut * 1.15 } else { 18_000.0 }, 0.707);
        self.comp.thr = -20.0 - 8.0 * p.compress;
        self.comp.ratio = 1.0 + 5.0 * p.compress;
        self.comp.makeup = 7.0 * p.compress;
    }
    /// Frisch starten, z. B. beim Wechsel des Presets.
    pub fn restart(&mut self, p: VoiceParams) {
        self.shift.reset();
        self.hp.iter_mut().chain(self.lp.iter_mut()).for_each(Biquad::reset);
        self.pres.reset(); self.post.reset(); self.comp.reset();
        self.click = 0.0; self.tail = 0.0; self.open_env = 0.0; self.was_open = false; self.rot_gain = 0.0;
        self.gain = db_to_lin(p.gain_db);
        self.set(p);
    }

    #[inline]
    pub fn run(&mut self, x: f32, open: bool) -> f32 {
        let p = self.p;
        let mut y = if p.shifts() { self.shift.run(x) } else { x };
        if p.low_cut > 0.0 { y = self.hp[0].run(y); y = self.hp[1].run(y); }
        if p.high_cut > 0.0 { y = self.lp[0].run(y); y = self.lp[1].run(y); }
        if p.presence > 0.0 { y = self.pres.run(y); }
        if p.compress > 0.0 { y = self.comp.run(y); }
        if p.drive > 0.0 {
            let g = 1.0 + 18.0 * p.drive * p.drive;
            let k = 1.0 / (g.powf(0.62));
            // leicht asymmetrisch, klingt nach Lautsprecher statt nach Synthesizer
            let d = (y * g + 0.08 * p.drive).tanh() - (0.08 * p.drive).tanh();
            y = self.post.run(d * k);
        }
        self.open_env += ((open as u8 as f32) - self.open_env) * if open { 0.004 } else { 0.0012 };
        if p.noise > 0.0 || p.squelch > 0.0 {
            if open && !self.was_open { self.click = 1.0; }
            if !open && self.was_open { self.tail = 1.0; }
            let n = self.rng.next();
            let n = self.nbp[0].run(n);
            let n = self.nbp[1].run(n);
            y += n * p.noise * 0.10 * self.open_env;
            if self.click > 0.001 { y += n * self.click * p.squelch * 0.28; self.click *= 0.9985; }
            if self.tail > 0.001 {
                y += n * self.tail.sqrt() * p.squelch * 0.32;
                self.tail *= 0.9994;
            }
        }
        self.was_open = open;
        if p.rotor > 0.0 || self.rot_gain > 1e-4 {
            self.rot_gain += (p.rotor - self.rot_gain) * 0.0001;
            y += self.rotor() * self.rot_gain;
        }
        self.gain += (db_to_lin(p.gain_db) - self.gain) * 0.001;
        y * self.gain
    }

    #[inline]
    fn rotor(&mut self) -> f32 {
        self.rot_ph += 13.2 / FS;
        if self.rot_ph >= 1.0 { self.rot_ph -= 1.0; }
        // steiler Anstieg, langsamer Abfall: der Schlag des Rotorblatts
        let blade = (-(self.rot_ph) * 5.5).exp();
        let n = self.rng.next();
        let thump = self.rot_lp.run(n * blade) * 2.4;
        let m = self.rot_bp[0].run(n);
        let wash = self.rot_bp[1].run(m) * (0.10 + 0.30 * blade);
        self.whine += 1870.0 / FS;
        if self.whine >= 1.0 { self.whine -= 1.0; }
        let w = (self.whine * std::f32::consts::TAU).sin() * 0.012;
        (thump + wash + w) * 0.5
    }
}
