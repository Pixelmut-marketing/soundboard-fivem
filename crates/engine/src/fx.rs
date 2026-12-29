//! Stimmkette: Tonhöhe, Fülle, Funk-Klang, Trichter, Verzerrung, Rauschen, Rotor, Hall im Freien.
use crate::{FS, biquad::Biquad, db_to_lin, dynamics::Compressor, pitch::{self, Shifter}, reverb::Reverb};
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
    /// 0..1, Verdichtung, bezogen auf den eigenen Sprechpegel: wirkt bei jedem Effekt gleich stark
    pub compress: f32,
    pub gain_db: f32,
    /// 0..1, Brustton: hebt den tiefen Teil der Stimme um bis zu 10 dB, bei abgeschnittenen Tiefen
    /// direkt über der Schnittkante (sonst ginge er im Filter verloren)
    pub body: f32,
    /// 0..1, Trichter: metallische Resonanzen und kurzer Nachklang im Horn
    pub horn: f32,
    /// 0..1, Hall im Freien: Rückwürfe von Häuserwänden und Nachklang über die Straße.
    /// Nur Nachklang, die Stimme selbst kommt unverzögert.
    pub space: f32,
    /// 0 oder 1, lückenlos verstellen: auch wo keine Tonhöhe erkannt wird, kommt nie die echte Stimme durch
    pub mask: f32,
    /// 0..1, Stärke des Stimmverzerrers
    pub device: f32,
    /// Art des Stimmverzerrers: 0 Schnarren, 1 Digitalchip, 2 Gehäuse (metallisch)
    pub device_kind: u8,
    /// Für weibliche Stimmen: hohe Stimmen erst in die Männerlage holen (Tonhöhe, Mundraum, Klang), dann der
    /// Effekt. Wirkt nur beim lückenlosen Verstellen; tiefe Stimmen bleiben auch damit unverändert.
    pub female: bool,
}

impl VoiceParams {
    pub const CLEAN: Self = Self { pitch: 0.0, formant: 0.0, low_cut: 0.0, high_cut: 0.0, drive: 0.0, presence: 0.0, noise: 0.0, squelch: 0.0, rotor: 0.0, compress: 0.0, gain_db: 0.0, body: 0.0, horn: 0.0, space: 0.0, mask: 0.0, device: 0.0, device_kind: 0, female: false };
    /// Erpresser mit Stimmverzerrer: tief, voll statt Telefon, hörbar elektronisch, dabei jedes Wort verständlich.
    /// Lückenlos verstellt, auch beim Flüstern kommt nie die echte Stimme durch. Drei Arten des Geräts:
    /// Schnarren (A), Digitalchip (B), metallisches Gehäuse (C).
    pub const CRIME: Self = Self { pitch: -5.0, formant: -2.5, low_cut: 0.0, high_cut: 9000.0, drive: 0.15, presence: 0.0, compress: 0.5, body: 0.2,
        gain_db: 0.0, mask: 1.0, device: 0.7, device_kind: 0, ..Self::CLEAN };
    pub const CRIME_DIGITAL: Self = Self { device_kind: 1, ..Self::CRIME };
    pub const CRIME_METAL: Self = Self { device_kind: 2, ..Self::CRIME };
    /// Krimi für weibliche Stimmen, nach Gehör gewählt: beide tief, mit viel Bass und dunkler Stimmfarbe
    /// (hohe Stimmen sind oben heller), die zweite noch dunkler. Beide klingen im Gehäuse, ohne starkes Schnarren.
    pub const CRIME_FEMALE: Self = Self { female: true, pitch: -6.0, formant: -4.0, high_cut: 4500.0, body: 0.5, ..Self::CRIME_METAL };
    pub const CRIME_METAL_FEMALE: Self = Self { formant: -5.0, high_cut: 3500.0, ..Self::CRIME_FEMALE };
    pub const BRIGHT: Self = Self { pitch: 4.0, formant: 2.0, ..Self::CLEAN };
    /// Dieselbe Person, nur tiefer und voller: Klangfarbe kaum verschoben, dafür Brustton
    pub const DARK: Self = Self { pitch: -3.0, formant: -1.0, body: 0.4, compress: 0.7, gain_db: -3.0, ..Self::CLEAN };
    /// Klang wie in 0.1.1, dazu der Hall einer Straße
    pub const MEGAPHONE: Self = Self { low_cut: 480.0, high_cut: 3800.0, drive: 0.55, presence: 0.9, compress: 0.7, gain_db: -1.0, space: 0.6, ..Self::CLEAN };
    pub const RADIO: Self = Self { low_cut: 350.0, high_cut: 3000.0, drive: 0.35, presence: 0.45, noise: 0.22, squelch: 0.8, compress: 0.45, ..Self::CLEAN };
    pub const HELI: Self = Self { low_cut: 300.0, high_cut: 3200.0, drive: 0.4, presence: 0.5, noise: 0.12, squelch: 0.5, rotor: 0.6, compress: 0.7, ..Self::CLEAN };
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
/// Pegel des Rotors bei 100 %
const ROTOR_LEVEL: f32 = 1.8;

/// Hubschrauber, nach einer echten Aufnahme vermessen und nachgebaut: Die Blätter schlagen 10,7-mal pro
/// Sekunde. Jeder Schlag ist ein kurzer, weicher Luftstoß (etwa 30 ms), zwischen den Schlägen fällt das
/// Geräusch um rund 16 dB ab: das typische Zerhacken. Die Abstände schwanken zufällig um etwa 5 %, jeder
/// Schlag ist ein paar dB anders laut. Der Bass dröhnt breiter nach und brummt mit den Tönen von Getriebe
/// und Antrieb, darüber zischt die Turbine fast gleichmäßig.
struct Rotor {
    /// Zeit seit dem letzten Schlag und Länge des laufenden Abstands (Samples)
    t: f32, gap: f32, amp: f32, drift: f32,
    low: [Biquad; 3], body: [Biquad; 3], slap: [Biquad; 2], hiss: [Biquad; 2],
    tones: [f32; 6],
}
/// Töne von Getriebe und Antrieb (Hz) und ihr Pegel
const ROTOR_TONES: [(f32, f32); 6] = [(45.4, 0.016), (76.2, 0.014), (96.7, 0.010), (109.9, 0.012), (128.2, 0.012), (139.2, 0.011)];
const BLADE_HZ: f32 = 10.75;
impl Rotor {
    fn new() -> Self {
        let mut slap = [Biquad::default(); 2];
        slap[0] = Biquad::bandpass(FS, 1250.0, 0.75);
        slap[1].set_lowpass(FS, 2000.0, 0.707);
        Self { t: 0.0, gap: FS / BLADE_HZ, amp: 1.0, drift: 0.0,
               low: [Biquad::highpass(FS, 38.0), Biquad::lowpass(FS, 110.0), Biquad::lowpass(FS, 110.0)],
               body: [Biquad::highpass(FS, 120.0), Biquad::lowpass(FS, 300.0), Biquad::lowpass(FS, 350.0)],
               slap, hiss: [Biquad::highpass(FS, 3500.0), Biquad::lowpass(FS, 5500.0)], tones: [0.0; 6] }
    }
    /// Hüllkurve eines Luftstoßs: weicher Anstieg über `rise` Sekunden, dann Abfall mit Zeitkonstante `fall`.
    /// Der Stoß liegt mitten im Abstand, so kann er vor dem Höhepunkt anschwellen.
    #[inline]
    fn puff(t: f32, rise: f32, fall: f32) -> f32 {
        let r = rise * FS;
        if t < r { let a = t / r; a * a * (3.0 - 2.0 * a) } else { (-(t - r) / (fall * FS)).exp() }
    }
    /// Liefert Geräusch und die Schlagform (1 im Schlag, fällt dann ab).
    #[inline]
    fn run(&mut self, rng: &mut Rng) -> (f32, f32) {
        self.t += 1.0;
        if self.t >= self.gap {
            self.t -= self.gap;
            // Drehzahl wandert langsam, jeder Abstand schwankt zufällig, jeder Schlag ist anders laut
            self.drift = (self.drift + rng.next() * 0.0015).clamp(-0.006, 0.006);
            self.gap = FS / BLADE_HZ * (1.0 + self.drift + rng.next() * 0.05);
            self.amp = (0.35 * rng.next()).exp();
        }
        let a = self.amp;
        // mittlere und hohe Lagen: kurzer Stoß über tiefem Boden
        let mid = 0.11 + 0.89 * a * Self::puff(self.t, 0.014, 0.007);
        // Bass: breiter, dröhnt länger nach
        let bass = 0.07 + 0.93 * a * Self::puff(self.t, 0.016, 0.040);
        let hi = 0.45 + 0.55 * a * Self::puff(self.t, 0.012, 0.015);
        let n = rng.next();
        let l = self.low.iter_mut().fold(n, |y, f| f.run(y));
        let b = self.body.iter_mut().fold(n, |y, f| f.run(y));
        let s = self.slap.iter_mut().fold(n, |y, f| f.run(y));
        let h = self.hiss.iter_mut().fold(n, |y, f| f.run(y));
        let mut tone = 0.0;
        let rate = 1.0 + self.drift;
        for (ph, (f, g)) in self.tones.iter_mut().zip(ROTOR_TONES) {
            *ph += f * rate / FS;
            if *ph >= 1.0 { *ph -= 1.0 }
            tone += (TAU * *ph).sin() * g;
        }
        let y = l * bass * 0.85 + tone * (0.25 + 0.75 * bass) + b * mid * 1.7 + s * mid * 0.26 + h * hi * 0.015;
        (y, mid)
    }
}

/// Stimmverzerrer: hörbar elektronisch, aber die Vokale behalten ihren Klang, damit jedes Wort verständlich bleibt.
/// Jede Art hat ein leichtes Schnarren: jede zweite Stimmperiode leiser (in der Tonhöhenverstellung, siehe
/// `Shifter::rasp`, damit es in jeder Stimmlage gleich klingt). Dazu je nach Art: A schnarrt deutlicher,
/// B ist ein billiger Digitalchip, der grob abtastet (nur die Höhen über 2,5 kHz werden körnig, die Sprache
/// darunter bleibt unberührt), C hat eine kurze Resonanz im Gehäuse (1,5 ms), die metallisch klingt.
struct Device { ph: f32, smear: [Biquad; SMEAR.len()], hold: f32, n: u32, split: [Biquad; 2], line: [f32; DEV_LINE], w: usize, tone: [Biquad; 2], m: f32 }
/// Allpass (RBJ): ändert nur die Phase, nicht den Klang
fn allpass(f: f32, q: f32) -> Biquad {
    let w = TAU * f / FS;
    let (s, c) = w.sin_cos();
    let al = s / (2.0 * q);
    let k = 1.0 / (1.0 + al);
    Biquad::raw([(1.0 - al) * k, -2.0 * c * k, 1.0], [-2.0 * c * k, (1.0 - al) * k])
}
/// Verschmiert einzelne Stimmstöße (Knarren am Satzende) zeitlich, ohne den Klang zu ändern: sonst behielten
/// sie trotz Verstellen ihre ursprüngliche Form
const SMEAR: [f32; 4] = [80.0, 140.0, 230.0, 380.0];
const SMEAR_Q: f32 = 0.8;
const DEV_LINE: usize = 128;
/// Tiefe des Schnarrens je Art (bei 100 % Stärke): so viel leiser ist jede zweite Periode
const DEV_A: [f32; 3] = [0.5, 0.25, 0.25];
/// Ohne Tonhöhenverstellung (eigene Einstellungen, z. B. Funkgerät mit Stimmverzerrer) gibt es keine
/// Stimmperioden, an die sich das Schnarren hängen kann: dann wie früher ein fester Pegeltakt
const DEV_HZ: f32 = 76.2;
const DEV_AM: [f32; 3] = [0.35, 0.15, 0.15];
/// Digitalchip: jeden fünften Wert halten (9,6 kHz), nur über dieser Grenze
const HOLD_N: u32 = 5;
const HOLD_SPLIT: f32 = 2500.0;
/// Gehäuse: Rückwurf nach 72 Samples (1,5 ms)
const COMB_D: usize = 72;
const COMB_FB: f32 = 0.5;
impl Device {
    fn new() -> Self {
        Self { ph: 0.0, smear: SMEAR.map(|f| allpass(f, SMEAR_Q)), hold: 0.0, n: 0, split: [Biquad::highpass(FS, HOLD_SPLIT), Biquad::highpass(FS, HOLD_SPLIT)],
               line: [0.0; DEV_LINE], w: 0, tone: [Biquad::default(); 2], m: -1.0 }
    }
    #[inline]
    fn run(&mut self, x: f32, m: f32, kind: u8, synced: bool) -> f32 {
        let kind = (kind as usize).min(2);
        let mut y = self.smear.iter_mut().fold(x, |v, f| f.run(v));
        if !synced {
            self.ph += DEV_HZ / FS;
            if self.ph >= 1.0 { self.ph -= 1.0 }
            let a = DEV_AM[kind] * m;
            y *= 1.0 - a + a * (TAU * self.ph).sin();
        }
        if kind == 1 {
            // Digitalchip: grob abgetastet und gehalten, ersetzt wird nur der Anteil über HOLD_SPLIT
            if self.n == 0 { self.hold = y }
            self.n = (self.n + 1) % HOLD_N;
            let h0 = self.split[0].run(self.hold - y);
            y += self.split[1].run(h0) * m.min(1.0);
        }
        if kind == 2 {
            // Gehäuse: kurze Resonanz
            let d = self.line[(self.w + DEV_LINE - COMB_D) % DEV_LINE];
            y += d * COMB_FB * m;
            self.line[self.w] = y;
            self.w = (self.w + 1) % DEV_LINE;
            y *= 1.0 - 0.5 * COMB_FB * m;
        }
        // Klang des Geräts: etwas hohl um 1,2 kHz, heller um 3 kHz
        if m != self.m { self.m = m; self.tone[0].set_peak(FS, 1200.0, 1.2, -3.0 * m); self.tone[1].set_peak(FS, 3000.0, 0.9, 3.0 * m); }
        let t = self.tone[0].run(y);
        self.tone[1].run(t)
    }
}

/// Rückwürfe in einer Straße: die Häuserwände gegenüber werfen den Schall hin und her (Abstände leicht
/// unregelmäßig, sonst klingt es nach Metall), dazu ein später Rückwurf von einem entfernten Gebäude.
/// Jeder Rückwurf kommt dumpfer an als das Original, danach klingt alles über die Straße aus.
const STREET: usize = 24_000;
const TAPS: [(usize, f32); 6] = [(2_256, 0.38), (5_808, 0.27), (8_928, 0.19), (12_624, 0.13), (16_176, 0.09), (20_640, 0.14)];
struct Street { line: Vec<f32>, w: usize, tone: [Biquad; 2], rev: Reverb }
impl Street {
    fn new() -> Self { Self { line: vec![0.0; STREET], w: 0, tone: [Biquad::highpass(FS, 280.0), Biquad::lowpass(FS, 2600.0)], rev: Reverb::new() } }
    fn reset(&mut self) { self.line.fill(0.0); self.tone.iter_mut().for_each(Biquad::reset); self.rev.clear(); }
    /// Liefert nur den Nachklang.
    #[inline]
    fn run(&mut self, x: f32) -> f32 {
        self.line[self.w] = x;
        let mut e = 0.0;
        for (d, g) in TAPS { e += self.line[(self.w + STREET - d) % STREET] * g; }
        self.w = (self.w + 1) % STREET;
        let a = self.tone[0].run(e);
        let e = self.tone[1].run(a);
        e + self.rev.run(x * 0.35 + e, 0.75) * 0.5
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
    street: Street, device: Device,
    gain: f32,
    /// Aus den Reglern vorab gerechnet: Ziel der Lautstärke, Verzerrung (Verstärkung, Versatz, Ausgleich)
    gain_to: f32, drv: [f32; 4],
    /// Sprechpegel vor der Verdichtung (Leistung, über gut 1 s) und Zähler für das Nachführen der Schwelle
    lvl: f32, tick: u32,
    /// Pegel nach der Verdichtung (vor dem Ausgleich) und der Ausgleich selbst: Verdichtung ändert die
    /// Dynamik, nicht die Lautstärke, egal wie spitz die Stimme ist
    lvl_c: f32, makeup: f32,
    /// Wie lange schon gesprochen wurde (Samples): am Anfang lernt der Sprechpegel schneller
    seen: u32,
}
/// Brustton bei 100 %
const BODY_DB: f32 = 10.0;

impl VoiceChain {
    pub fn new() -> Self {
        let mut c = Self {
            p: VoiceParams::CLEAN, shift: Shifter::new(),
            hp: Default::default(), lp: Default::default(), pres: Biquad::default(), post: Biquad::default(), shelf: Biquad::default(),
            horn: Default::default(), comb: [0.0; COMB], cw: 0,
            comp: Compressor::new(3.0, 90.0), rng: Rng(0x9E37_79B9),
            nbp: [Biquad::highpass(FS, 500.0), Biquad::lowpass(FS, 2800.0)],
            was_open: false, open_env: 0.0, click: 0.0, tail: 0.0,
            rotor: Rotor::new(), rot_gain: 0.0, street: Street::new(), device: Device::new(), gain: 1.0, gain_to: 1.0, drv: [0.0; 4],
            lvl: 1e-3, tick: 0, lvl_c: 1e-3, makeup: 1.0, seen: 0,
        };
        c.set(VoiceParams::CLEAN);
        c
    }
    pub fn params(&self) -> &VoiceParams { &self.p }
    /// Beim Wechsel des Effekts: Stimmlage aus der bisherigen Kette mitnehmen
    pub fn adopt(&mut self, o: &Self) { self.shift.adopt(&o.shift) }
    /// Parameter ändern, ohne den Klangzustand zu verlieren (Regler).
    pub fn set(&mut self, p: VoiceParams) {
        // Verdichtung kommt neu dazu: Ausgleich bei 0 dB beginnen
        if self.p.compress == 0.0 && p.compress > 0.0 { self.lvl_c = self.lvl }
        self.p = p;
        self.shift.ratio = (p.pitch / 12.0).exp2();
        self.shift.formant = (p.formant / 12.0).exp2();
        self.shift.mask = p.mask > 0.5;
        self.shift.female = p.female;
        self.shift.rasp = if p.device > 0.0 { DEV_A[(p.device_kind as usize).min(2)] * p.device.min(1.0) } else { 0.0 };
        for (i, q) in [0.541f32, 1.306].into_iter().enumerate() {
            if p.low_cut > 0.0 { self.hp[i].set_highpass(FS, p.low_cut, q); }
            if p.high_cut > 0.0 { self.lp[i].set_lowpass(FS, p.high_cut, q); }
        }
        self.pres.set_peak(FS, 1600.0, 0.9, p.presence * 10.0);
        // Brustton: ohne Tiefenfilter die Tiefen der Stimme, mit Filter direkt über dessen Kante
        if p.low_cut > 0.0 { self.shelf.set_peak(FS, (p.low_cut * 1.35).max(180.0), 0.8, p.body * BODY_DB) }
        else { self.shelf.set_lowshelf(FS, 250.0, p.body * BODY_DB) }
        // Trichter: zwei harte Resonanzen, die den Klang strahlen lassen
        self.horn[0].set_peak(FS, 2350.0, 3.5, p.horn * 9.0);
        self.horn[1].set_peak(FS, 3600.0, 4.5, p.horn * 6.0);
        self.post.set_lowpass(FS, if p.high_cut > 0.0 { p.high_cut * 1.15 } else { 18_000.0 }, 0.707);
        self.gain_to = db_to_lin(p.gain_db);
        let g = 1.0 + 18.0 * p.drive * p.drive;
        self.drv = [g, 1.0 / (g.powf(0.62)), 0.08 * p.drive, (0.08 * p.drive).tanh()];
        // Schwelle folgt dem Sprechpegel (siehe `run`); die Aufholverstärkung gleicht die mittlere Absenkung aus
        self.comp.ratio = 1.0 + 5.0 * p.compress;
        self.comp.makeup = 0.0;
        self.comp.thr = 10.0 * self.lvl.max(1e-9).log10() + 6.0 - 14.0 * p.compress;
    }
    /// Frisch starten, z. B. beim Wechsel des Presets.
    pub fn restart(&mut self, p: VoiceParams) {
        self.shift.reset();
        self.hp.iter_mut().chain(self.lp.iter_mut()).chain(self.horn.iter_mut()).chain(self.nbp.iter_mut()).for_each(Biquad::reset);
        self.pres.reset(); self.post.reset(); self.shelf.reset(); self.comp.reset();
        self.comb = [0.0; COMB];
        self.click = 0.0; self.tail = 0.0; self.open_env = 0.0; self.was_open = false;
        self.rotor = Rotor::new(); self.rot_gain = 0.0;
        self.street.reset(); self.device = Device::new();
        self.gain = db_to_lin(p.gain_db);
        self.set(p);
    }

    #[inline]
    pub fn run(&mut self, x: f32, open: bool) -> f32 {
        let p = self.p;
        let mut y = if p.shifts() { self.shift.run(x) } else { x };
        if p.device > 0.0 { y = self.device.run(y, p.device, p.device_kind, p.shifts()); }
        self.open_env += ((open as u8 as f32) - self.open_env) * if open { 0.004 } else { 0.0012 };
        let mut rot = 0.0;
        if p.rotor > 0.0 || self.rot_gain > 1e-4 {
            let target = if open { p.rotor } else { 0.0 };
            self.rot_gain += (target - self.rot_gain) * if open { 1.0 / 2400.0 } else { 1.0 / 14_400.0 };
            let (r, blade) = self.rotor.run(&mut self.rng);
            // der Luftstoß jedes Blatts drückt die Stimme kurz weg
            y *= 1.0 - 0.15 * self.rot_gain * blade;
            rot = r * self.rot_gain * ROTOR_LEVEL;
        }
        if p.low_cut > 0.0 { y = self.hp[0].run(y); y = self.hp[1].run(y); }
        if p.high_cut > 0.0 { y = self.lp[0].run(y); y = self.lp[1].run(y); }
        if p.body > 0.0 { y = self.shelf.run(y); }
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
        // Verdichtung: Schwelle 6 dB über dem eigenen Sprechpegel, bei 100 % 8 dB darunter. Fest eingestellt
        // käme eine gefilterte Stimme (Funk, Telefon) gar nicht erst bis zur Schwelle
        // die ersten 2 s Sprechen lernt der Pegel in 0,25 s, danach über gut 1 s
        let k = if self.seen < 96_000 { 1.0 / 12_000.0 } else { 1.0 / 60_000.0 };
        if open { self.seen = self.seen.saturating_add(1); self.lvl += (y * y - self.lvl) * k; }
        if p.compress > 0.0 {
            self.tick += 1;
            if self.tick >= 48 {
                self.tick = 0;
                self.comp.thr = 10.0 * self.lvl.max(1e-9).log10() + 6.0 - 14.0 * p.compress;
                self.makeup = (self.lvl / self.lvl_c.max(1e-12)).sqrt().clamp(1.0, 8.0);
            }
            let c = self.comp.run(y);
            if open { self.lvl_c += (c * c - self.lvl_c) * k; }
            y = c * self.makeup;
        }
        if p.drive > 0.0 {
            // leicht asymmetrisch, klingt nach Lautsprecher statt nach Synthesizer
            let [g, k, o, t] = self.drv;
            let d = (y * g + o).tanh() - t;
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
        // Rotor zuletzt: Bass, Zerhacken und Zischen bleiben so voll wie in echt; Funkfilter, Kompressor
        // und Verzerrung gelten nur der Stimme
        y += rot;
        self.was_open = open;
        self.gain += (self.gain_to - self.gain) * 0.001;
        let y = y * self.gain;
        // Hall im Freien zuletzt: die Straße wirft zurück, was aus dem Megafon kommt
        if p.space > 0.0 { y + self.street.run(y) * p.space } else { y }
    }
}

impl Default for VoiceChain { fn default() -> Self { Self::new() } }
