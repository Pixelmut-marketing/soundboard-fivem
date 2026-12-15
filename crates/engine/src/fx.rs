//! Stimmkette: Tonhöhe, Fülle, Funk-Klang, Trichter, Verzerrung, Rauschen, Rotor.
use crate::{FS, biquad::Biquad, db_to_lin, dynamics::Compressor, pitch::{self, Shifter}};
use std::f32::consts::TAU;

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
    /// 0..1, Brustton: hebt die Tiefen um bis zu 7 dB
    pub body: f32,
    /// 0..1, Trichter: metallische Resonanzen und kurzer Nachklang im Horn
    pub horn: f32,
}

impl VoiceParams {
    pub const CLEAN: Self = Self { pitch: 0.0, formant: 0.0, low_cut: 0.0, high_cut: 0.0, drive: 0.0, presence: 0.0, noise: 0.0, squelch: 0.0, rotor: 0.0, compress: 0.0, gain_db: 0.0, body: 0.0, horn: 0.0 };
    /// Verfremdete Zeugenstimme wie im Fernsehen: deutlich tiefer, aber sauber
    pub const CRIME: Self = Self { pitch: -6.0, formant: -3.0, high_cut: 7500.0, compress: 0.35, body: 0.25, gain_db: 1.0, ..Self::CLEAN };
    pub const BRIGHT: Self = Self { pitch: 4.0, formant: 2.0, ..Self::CLEAN };
    /// Dieselbe Person, nur tiefer und voller: Klangfarbe kaum verschoben, dafür Brustton
    pub const DARK: Self = Self { pitch: -3.0, formant: -1.0, body: 0.6, compress: 0.25, ..Self::CLEAN };
    pub const MEGAPHONE: Self = Self { low_cut: 600.0, high_cut: 5500.0, drive: 0.6, presence: 0.45, horn: 1.0, compress: 0.7, gain_db: -1.5, ..Self::CLEAN };
    pub const RADIO: Self = Self { low_cut: 350.0, high_cut: 3000.0, drive: 0.35, presence: 0.45, noise: 0.22, squelch: 0.8, compress: 0.8, ..Self::CLEAN };
    pub const HELI: Self = Self { low_cut: 300.0, high_cut: 3200.0, drive: 0.4, presence: 0.5, noise: 0.12, squelch: 0.5, rotor: 0.6, compress: 0.85, ..Self::CLEAN };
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

const COMB: usize = 64;

/// Hubschrauber: Blattschlag, Rauschfahne, Heckrotor, Turbine.
struct Rotor {
    ph: f32, wob: f32, slap: f32, thump: f32, thump_ph: f32, tail: f32, turb: f32,
    slap_bp: [Biquad; 2], wash_bp: [Biquad; 2], tail_bp: Biquad,
}
impl Rotor {
    fn new() -> Self {
        Self { ph: 0.0, wob: 0.0, slap: 0.0, thump: 0.0, thump_ph: 0.0, tail: 0.0, turb: 0.0,
               slap_bp: [Biquad::highpass(FS, 350.0), Biquad::lowpass(FS, 2600.0)], wash_bp: [Biquad::highpass(FS, 180.0), Biquad::lowpass(FS, 1300.0)],
               tail_bp: Biquad::bandpass(FS, 900.0, 1.2) }
    }
    /// Liefert Geräusch und die Blattform (1 direkt nach dem Schlag, fällt dann ab).
    #[inline]
    fn run(&mut self, rng: &mut Rng) -> (f32, f32) {
        // Drehzahl schwankt leicht, sonst klingt es nach Maschine
        self.wob += 0.31 / FS;
        if self.wob >= 1.0 { self.wob -= 1.0 }
        let rate = 12.5 * (1.0 + 0.015 * (TAU * self.wob).sin());
        self.ph += rate / FS;
        if self.ph >= 1.0 { self.ph -= 1.0; self.slap = 1.0; self.thump = 1.0; self.thump_ph = 0.0; }
        let blade = (-self.ph * 6.0).exp();
        let n = rng.next();
        // Schlag: kurzer, harter Rauschstoß im Mittenband, dazu der dumpfe Druckstoß
        let a = self.slap_bp[0].run(n);
        let s = self.slap_bp[1].run(a) * self.slap * self.slap * 2.2;
        self.slap *= 0.99905;
        self.thump_ph += 68.0 / FS;
        let th = (TAU * self.thump_ph).sin() * self.thump * 0.5;
        self.thump *= 0.9993;
        // Luftrauschen, im Takt der Blätter moduliert
        let a = self.wash_bp[0].run(n);
        let w = self.wash_bp[1].run(a) * (0.25 + 0.75 * blade) * 0.9;
        // Heckrotor: schnelles Flattern
        self.tail += rate * 5.2 / FS;
        if self.tail >= 1.0 { self.tail -= 1.0 }
        let tr = self.tail_bp.run(n) * (0.5 + 0.5 * (TAU * self.tail).sin()) * 0.35;
        // Turbine: leiser Pfeifton mit Oberton
        self.turb += 1240.0 / FS;
        if self.turb >= 1.0 { self.turb -= 1.0 }
        let tu = (TAU * self.turb).sin() * 0.012 + (2.0 * TAU * self.turb).sin() * 0.006;
        (s + th + w + tr + tu, blade)
    }
}

pub struct VoiceChain {
    p: VoiceParams,
    shift: Shifter,
    hp: [Biquad; 2], lp: [Biquad; 2], pres: Biquad, post: Biquad, shelf: Biquad,
    horn: [Biquad; 2], comb: [f32; COMB], cw: usize,
    comp: Compressor,
    rng: Rng, nbp: [Biquad; 2],
    was_open: bool, open_env: f32, click: f32, tail: f32,
    rotor: Rotor, rot_gain: f32,
    gain: f32,
}

impl VoiceChain {
    pub fn new() -> Self {
        let mut c = Self {
            p: VoiceParams::CLEAN, shift: Shifter::new(),
            hp: Default::default(), lp: Default::default(), pres: Biquad::default(), post: Biquad::default(), shelf: Biquad::default(),
            horn: Default::default(), comb: [0.0; COMB], cw: 0,
            comp: Compressor::new(3.0, 90.0), rng: Rng(0x9E37_79B9),
            nbp: [Biquad::highpass(FS, 500.0), Biquad::lowpass(FS, 2800.0)],
            was_open: false, open_env: 0.0, click: 0.0, tail: 0.0,
            rotor: Rotor::new(), rot_gain: 0.0, gain: 1.0,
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
        self.shelf.set_lowshelf(FS, 220.0, p.body * 7.0);
        // Trichter: zwei harte Resonanzen, die den Klang strahlen lassen
        self.horn[0].set_peak(FS, 2350.0, 3.5, p.horn * 9.0);
        self.horn[1].set_peak(FS, 3600.0, 4.5, p.horn * 6.0);
        self.post.set_lowpass(FS, if p.high_cut > 0.0 { p.high_cut * 1.15 } else { 18_000.0 }, 0.707);
        self.comp.thr = -20.0 - 8.0 * p.compress;
        self.comp.ratio = 1.0 + 5.0 * p.compress;
        self.comp.makeup = 7.0 * p.compress;
    }
    /// Frisch starten, z. B. beim Wechsel des Presets.
    pub fn restart(&mut self, p: VoiceParams) {
        self.shift.reset();
        self.hp.iter_mut().chain(self.lp.iter_mut()).chain(self.horn.iter_mut()).chain(self.nbp.iter_mut()).for_each(Biquad::reset);
        self.pres.reset(); self.post.reset(); self.shelf.reset(); self.comp.reset();
        self.comb = [0.0; COMB];
        self.click = 0.0; self.tail = 0.0; self.open_env = 0.0; self.was_open = false;
        self.rotor = Rotor::new(); self.rot_gain = 0.0;
        self.gain = db_to_lin(p.gain_db);
        self.set(p);
    }

    #[inline]
    pub fn run(&mut self, x: f32, open: bool) -> f32 {
        let p = self.p;
        let mut y = if p.shifts() { self.shift.run(x) } else { x };
        if p.body > 0.0 { y = self.shelf.run(y); }
        self.open_env += ((open as u8 as f32) - self.open_env) * if open { 0.004 } else { 0.0012 };
        // Rotor vor den Filtern: er kommt über dasselbe Mikrofon und denselben Funk wie die Stimme
        if p.rotor > 0.0 || self.rot_gain > 1e-4 {
            let target = if open { p.rotor } else { 0.0 };
            self.rot_gain += (target - self.rot_gain) * if open { 1.0 / 2400.0 } else { 1.0 / 14_400.0 };
            let (r, blade) = self.rotor.run(&mut self.rng);
            // die Stimme flattert leicht im Takt der Blätter
            y = y * (1.0 - 0.12 * self.rot_gain * blade) + r * self.rot_gain * 0.16;
        }
        if p.low_cut > 0.0 { y = self.hp[0].run(y); y = self.hp[1].run(y); }
        if p.high_cut > 0.0 { y = self.lp[0].run(y); y = self.lp[1].run(y); }
        if p.presence > 0.0 { y = self.pres.run(y); }
        if p.horn > 0.0 {
            y = self.horn[0].run(y);
            y = self.horn[1].run(y);
            // kurzer Rückwurf im Horn (0,9 ms), gibt den hohlen, metallischen Klang
            let d = self.comb[(self.cw + COMB - 43) % COMB];
            y += d * 0.38 * p.horn;
            self.comb[self.cw] = y;
            self.cw = (self.cw + 1) % COMB;
            y *= 1.0 - 0.25 * p.horn;
        }
        if p.compress > 0.0 { y = self.comp.run(y); }
        if p.drive > 0.0 {
            let g = 1.0 + 18.0 * p.drive * p.drive;
            let k = 1.0 / (g.powf(0.62));
            // leicht asymmetrisch, klingt nach Lautsprecher statt nach Synthesizer
            let d = (y * g + 0.08 * p.drive).tanh() - (0.08 * p.drive).tanh();
            y = self.post.run(d * k);
        }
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
        self.gain += (db_to_lin(p.gain_db) - self.gain) * 0.001;
        y * self.gain
    }
}

impl Default for VoiceChain { fn default() -> Self { Self::new() } }
