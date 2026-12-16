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
const LAG_MAX: usize = 240; // 50 Hz: tiefe Stimmen fallen am Satzende bis 60 Hz
const DN: usize = 1024;
/// Kurzes Fenster für den Wortanfang (16 ms)
const WIN_ONSET: usize = 192;
/// Vorgriff beim lückenlosen Verstellen (16 ms): die Körner laufen so weit hinter dem Eingang her, dass die
/// Tonhöhe eines Wortes schon erkannt ist, bevor sein erstes Korn entsteht. Liegt in der festen Verzögerung.
const LOOK: f64 = 768.0;
/// Halten über Erkennungslücken: höchstens so viele Prüfungen (je 5,3 ms, zusammen rund 40 ms)
const HOLD_MAX: u32 = 8;
/// und nur, solange die Tiefen nicht unter diesen Anteil der zuletzt sicheren Stimme fallen
const HOLD_LEVEL: f32 = 0.25;

pub struct Shifter {
    inp: Vec<f32>, low: Vec<f32>, out: Vec<f32>, n: u64,
    dec: Vec<f32>, dn: usize, lp: [Biquad; 2],
    period: f32, voiced: bool, jump: u32,
    /// Die letzte Marke saß auf stimmhaftem Signal: die nächste wird daran ausgerichtet
    locked: bool,
    /// Gemessener Abstand der letzten zwei Marken: die wirkliche Periode, auf Bruchteile genau
    local: f64,
    mark: f64,  // letzte Analysemarke (Eingangszeit)
    ts: f64,    // nächste Synthesemarke (Eingangszeit)
    pub ratio: f32, pub formant: f32,
    /// Lückenlos verstellen: wo keine Tonhöhe erkannt wird (Wortanfang, Hauchlaut, Knarren, Flüstern),
    /// wird trotzdem verschoben statt das Original durchzureichen
    pub mask: bool,
    /// Schnarren im Takt der Stimme (0..1): jede zweite Periode leiser. Weil es an den Stimmstößen hängt und
    /// nicht an einem festen Takt, schwebt es nie gegen die Stimme und klingt in jeder Stimmlage gleich.
    pub rasp: f32,
    odd: bool,
    seed: u32,
    /// Lückenlos: Tiefenenergie bei der letzten sicheren Erkennung, und wie oft die Tonhöhe seither gehalten wurde
    vlevel: f32, held: u32,
    /// Lückenlos: Anteil der Tiefen (unter 900 Hz) an der Energie der letzten 16 ms
    lowfrac: f32,
    /// Nur zum Messen: je Korn die Eingangszeit und ob es mit erkannter Tonhöhe entstand
    #[doc(hidden)] pub trace: Option<Vec<(f64, bool, f32)>>,
}

impl Shifter {
    pub fn new() -> Self {
        Self {
            inp: vec![0.0; N], low: vec![0.0; N], out: vec![0.0; N], n: N as u64,
            dec: vec![0.0; DN], dn: 0, lp: [Biquad::lowpass(FS, 900.0); 2],
            period: 240.0, voiced: false, jump: 0, locked: false, local: 240.0, mark: N as f64, ts: N as f64, ratio: 1.0, formant: 1.0, mask: false, seed: 0x2545_F491, vlevel: 0.0, held: 0, lowfrac: 1.0, rasp: 0.0, odd: false, trace: None,
        }
    }
    pub fn reset(&mut self) {
        self.inp.fill(0.0); self.low.fill(0.0); self.out.fill(0.0); self.dec.fill(0.0);
        self.lp.iter_mut().for_each(Biquad::reset);
        self.voiced = false;
        self.locked = false;
        self.jump = 0;
        self.held = 0;
        self.vlevel = 0.0;
        self.lowfrac = 1.0;
        self.period = 240.0;
        self.ts = self.n as f64;
        self.mark = self.n as f64;
    }
    /// Erkannte Grundfrequenz, 0 wenn stimmlos.
    pub fn f0(&self) -> f32 { if self.voiced { FS / self.period } else { 0.0 } }

    /// Normierte Ähnlichkeit der letzten `win` Werte mit sich selbst, um jede Verschiebung versetzt; dazu der
    /// beste Wert. Negativ, wenn es zu leise ist.
    fn corr(buf: &[f32; WIN + LAG_MAX], win: usize) -> ([f32; LAG_MAX + 2], f32) {
        let mut r = [0f32; LAG_MAX + 2];
        let x = &buf[WIN + LAG_MAX - win..];
        let ex: f32 = x.iter().map(|v| v * v).sum();
        if ex < win as f32 * 1e-7 { return (r, -1.0) }
        let mut best = 0f32;
        for lag in LAG_MIN - 1..=LAG_MAX {
            let o = WIN + LAG_MAX - win - lag;
            let y = &buf[o..o + win];
            let (mut c, mut e) = (0f32, 0f32);
            for (a, b) in x.iter().zip(y) { c += a * b; e += b * b; }
            r[lag] = 2.0 * c / (ex + e + 1e-9);
            if lag >= LAG_MIN { best = best.max(r[lag]); }
        }
        (r, best)
    }

    /// Beim lückenlosen Verstellen: Erkennung kurz ausgesetzt, die Stimme klingt aber weiter (Tiefen kaum
    /// schwächer)? Dann die letzte Tonhöhe halten, statt mitten im Vokal auf die Rückfallebene zu springen. Der
    /// Sprung änderte den Klang schlagartig, das klang wie ein Sprachfehler. Bei Zischlauten und Pausen fehlen
    /// die Tiefen, dort endet das Halten sofort.
    fn hold(&mut self, ex: f32) -> bool {
        if !(self.mask && self.voiced && self.held < HOLD_MAX && ex >= self.vlevel * HOLD_LEVEL) { return false }
        self.held += 1;
        true
    }

    fn detect(&mut self) {
        let need = WIN + LAG_MAX;
        let at = |k: usize| self.dec[(self.dn + DN - need + k) & (DN - 1)];
        let mut buf = [0f32; WIN + LAG_MAX];
        for (k, b) in buf.iter_mut().enumerate() { *b = at(k); }
        // Tiefenenergie der letzten 16 ms (Grundton und erste Formanten liegen hier)
        let ex: f32 = buf[WIN + LAG_MAX - WIN_ONSET..].iter().map(|v| v * v).sum::<f32>() / WIN_ONSET as f32;
        if self.mask {
            let full: f32 = (0..WIN_ONSET * DEC).map(|k| self.inp[(self.n.wrapping_sub(k as u64) & MASK) as usize].powi(2)).sum::<f32>() / (WIN_ONSET * DEC) as f32;
            self.lowfrac = (ex / full.max(1e-12)).min(1.0);
        }
        let (mut r, mut best) = Self::corr(&buf, WIN);
        if best < 0.0 { self.voiced = false; return; }
        // Hysterese: einmal stimmhaft, bleibt es bei leicht schwächerer Periodizität
        let mut thr = if self.voiced { 0.5 } else { 0.65 };
        if best < thr && self.mask && !self.voiced {
            // Wortanfang: im langen Fenster liegt noch Stille. Das kurze Fenster sieht nur die letzten 16 ms
            // und erkennt die Stimme so viel früher; es muss dafür deutlicher periodisch sein.
            (r, best) = Self::corr(&buf, WIN_ONSET);
            thr = 0.75;
        }
        if best < thr { if !self.hold(ex) { self.voiced = false; } return; }
        // erster lokaler Gipfel nahe am Maximum, vermeidet Oktavfehler
        let mut pick = 0;
        for lag in LAG_MIN..LAG_MAX {
            if r[lag] >= 0.9 * best && r[lag] >= r[lag - 1] && r[lag] >= r[lag + 1] { pick = lag; break; }
        }
        if pick == 0 { if !self.hold(ex) { self.voiced = false; } return; }
        let (a, b, c) = (r[pick - 1], r[pick], r[pick + 1]);
        let d = a - 2.0 * b + c;
        let off = if d.abs() > 1e-9 { (0.5 * (a - c) / d).clamp(-0.5, 0.5) } else { 0.0 };
        let p = (pick as f32 + off) * DEC as f32;
        // War die Tonhöhe nur gehalten, ist sie nicht mehr sicher: die neue gilt dann sofort
        if self.voiced && self.held == 0 && (p / self.period - 1.0).abs() >= 0.2 {
            // Sprünge wie Oktavfehler erst übernehmen, wenn sie sich bestätigen
            self.jump += 1;
            if self.jump < 2 { return; }
        }
        self.jump = 0;
        self.vlevel = if self.voiced && self.held == 0 { self.vlevel + (ex - self.vlevel) * 0.3 } else { ex };
        self.period = if self.voiced && self.held == 0 && (p / self.period - 1.0).abs() < 0.2 { self.period + (p - self.period) * 0.6 } else { p };
        self.held = 0;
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

    #[inline]
    fn lo(&self, i: i64) -> f32 { self.low[(i as u64 & MASK) as usize] }

    /// Stimmeinsatz: Marke auf den stärksten Gipfel der Periode setzen.
    fn peak(&self, guess: f64, p: f64) -> f64 {
        let c = guess.round() as i64;
        let s = (p * 0.5) as i64;
        let (mut bi, mut bv) = (0, f32::MIN);
        for k in -s..=s { if c + k >= self.n as i64 { break } let v = self.lo(c + k); if v > bv { bv = v; bi = k; } }
        (c + bi) as f64
    }

    /// Nächste Marke so legen, dass die Periode der vorigen am ähnlichsten ist.
    /// Dadurch passen die Körner phasengleich aufeinander, die Obertöne bleiben sauber statt rau.
    fn align(&self, prev: f64, guess: f64, p: f64) -> f64 {
        let (pr, c) = (prev.round() as i64, guess.round() as i64);
        let h = (p * 0.5) as i64;
        let s = ((p * 0.12) as i64).clamp(2, 40);
        if c + s + h >= self.n as i64 { return guess }
        let ea: f32 = (-h..=h).map(|j| self.lo(pr + j).powi(2)).sum();
        let peak = (-h..=h).map(|j| self.lo(c + j).abs()).fold(1e-9f32, f32::max);
        let mut r = [0f32; 81];
        let (mut bi, mut bv) = (0i64, f32::MIN);
        for k in -s..=s {
            let (mut cc, mut eb) = (0f32, 0f32);
            for j in -h..=h { let (a, b) = (self.lo(pr + j), self.lo(c + k + j)); cc += a * b; eb += b * b; }
            // leichte Neigung zum Gipfel, damit die Marken nicht auf die Flanke wandern
            let v = cc / (ea * eb + 1e-12).sqrt() + 0.08 * self.lo(c + k) / peak;
            r[(k + s) as usize] = v;
            if v > bv { bv = v; bi = k; }
        }
        let i = (bi + s) as usize;
        let off = if i > 0 && i < (2 * s) as usize {
            let (a, b, d) = (r[i - 1], r[i], r[i + 1]);
            let q = a - 2.0 * b + d;
            if q < -1e-9 { (0.5 * (a - d) / q).clamp(-0.5, 0.5) } else { 0.0 }
        } else { 0.0 };
        (c + bi) as f64 + off as f64
    }

    /// Halbe Kornbreite (Eingang) der Rückfallebene: so breit wie die feste Verzögerung erlaubt, höchstens 10 ms
    fn mask_half(&self) -> f64 {
        let q = self.ratio.clamp(0.4, 2.5) as f64;
        ((LATENCY as f64 - 20.0) / (1.0 + 1.0 / q)).min(480.0)
    }
    /// So viel Eingang muss hinter der nächsten Marke schon vorliegen: eine Periode Fensterhälfte plus
    /// 0,12 Perioden Suchbereich, beim lückenlosen Verstellen mindestens der Vorgriff.
    fn need(&self) -> f64 {
        let p = if self.voiced { self.period as f64 } else { 240.0 };
        if !self.mask { return p * 1.13 }
        let base = if self.voiced { p * 1.13 } else { self.mask_half() };
        base.max(LOOK)
    }

    fn grain(&mut self) {
        let f = self.formant.clamp(0.5, 2.0) as f64;
        let est = if self.voiced { self.period as f64 } else { 240.0 };
        // Analysemarke in Periodenschritten bis höchstens ts führen
        while self.mark + est <= self.ts {
            let guess = self.mark + est;
            let m = if !self.voiced { self.locked = false; guess }
                else if self.locked { self.align(self.mark, guess, est) }
                else { self.locked = true; self.peak(guess, est) };
            if self.locked { self.local = (m - self.mark).clamp(est * 0.8, est * 1.25); }
            self.mark = m;
        }
        // Abstand der Körner aus den Marken statt aus der groben Schätzung: kein zusätzliches Zittern
        let p = if self.voiced && self.locked { self.local } else { est };
        let ratio = self.ratio.clamp(0.4, 2.5) as f64;
        let (half, spacing, f) = if self.voiced {
            // Sehr tiefe Stimmen: das Korn wird schmaler als die Periode, damit es noch in die feste
            // Verzögerung passt. Die Tonhöhe hängt nur am Abstand der Körner und bleibt richtig.
            ((p / f).min(LATENCY as f64 - self.need() - 0.02 * p - 12.0), p / ratio, f)
        } else if self.mask {
            // Rückfallebene ohne Tonhöhe: breite Körner, um den Faktor der Tonhöhe umgerechnet. Alles darin,
            // auch eine nicht erkannte Stimme, klingt um genau so viel tiefer oder höher. Der Abstand der
            // Körner springt zufällig, sonst entstünde ein Schnarren im Kornabstand.
            self.seed ^= self.seed << 13; self.seed ^= self.seed >> 17; self.seed ^= self.seed << 5;
            let r = (self.seed >> 8) as f64 / (1u32 << 24) as f64;
            // Klangfarbe wie in den Vokalen: Zisch- und Hauchlaute (kaum Tiefen) um den Faktor der Klangfarbe,
            // sonst klängen sie dunkler als der Rest, ein s fast wie sch. Nicht erkannte Stimme (kräftige Tiefen)
            // weiter um den Faktor der Tonhöhe, damit auch sie nie in der echten Tonhöhe klingt.
            let q = ((self.lowfrac - 0.08) / 0.2).clamp(0.0, 1.0) as f64;
            let fr = f + (ratio - f) * q;
            let half = (self.mask_half() / ratio.max(fr)).min(LATENCY as f64 - self.need() - 12.0);
            // Lesestelle frei an der Eingangszeit statt am Periodenraster, leicht verwürfelt: so bleibt auch
            // von einer knarrenden, nicht erkannten Stimme kein Pulsabstand übrig
            self.seed ^= self.seed << 13; self.seed ^= self.seed >> 17; self.seed ^= self.seed << 5;
            let r2 = (self.seed >> 8) as f64 / (1u32 << 24) as f64;
            self.mark = self.ts - half * fr * 0.5 * r2;
            (half, half * (0.75 + 0.5 * r), fr)
        } else {
            // Stimmlose Laute (s, f, sch, Atem) unverändert durchreichen: Körner mit verschobener Klangfarbe
            // würden ihnen ein Schnarren im Kornabstand aufprägen
            (p, p, 1.0)
        };
        if let Some(t) = self.trace.as_mut() { t.push((self.mark, self.voiced, self.period)) }
        let mut gain = (spacing / half) as f32;
        if self.voiced && self.rasp > 0.0 {
            self.odd = !self.odd;
            gain *= if self.odd { 1.0 - self.rasp } else { 1.0 };
        }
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
            // Beim lückenlosen Verstellen wird ohne erkannte Tonhöhe doppelt so oft geprüft: ein Wort ist schneller erkannt
            if self.n % 256 == 0 || (self.mask && !self.voiced && self.n % 128 == 0) { self.detect(); }
        }
        let o = self.out[i];
        self.out[i] = 0.0;
        self.n += 1;
        loop {
            if self.ts + self.need() + 4.0 > self.n as f64 { break; }
            self.grain();
        }
        o
    }
}
