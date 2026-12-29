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

/// Effekte für weibliche Stimmen (`female`, lückenlos nach unten verstellt): Eine hohe Stimme wird zuerst zur
/// Männerstimme gemacht und bekommt dann denselben Effekt wie alle anderen. Dazu gehören Tonhöhe, Mundraum und Klang; nur tiefer gestellt klingt eine
/// Frau weiter nach Frau. `HOME` ist die mittlere Tonhöhe (Hz), bei der sie landet. Viel tiefer geht nicht gut:
/// Die kurzen Perioden einer hohen Stimme füllen eine sehr tiefe nicht mehr, das klingt zerhackt.
pub const HOME: f32 = 98.0;
/// Bis zu dieser mittleren Tonhöhe bleibt alles genau beim Regler (Männerstimmen), ab der zweiten gilt es ganz
const HIGH_FROM: f32 = 150.0;
const HIGH_FULL: f32 = 180.0;
/// Halbtöne, um die der Mundraum zusätzlich wächst (Resonanzen gemessen rund 22 % höher, das wären 3,4; etwas
/// weniger bleibt deutlicher)
const HEAD: f32 = 3.1;
/// Klang: mehr Brust, weniger Mitten, dafür deutlich um 3 kHz und ohne Schärfe darüber (Hz, dB)
const CHEST: (f32, f32) = (170.0, 4.0);
const MID: (f32, f32) = (1700.0, -3.0);
const CLEAR: (f32, f32) = (3200.0, 6.0);
const AIR: (f32, f32) = (5200.0, -7.0);
/// Schnarren schwächer: über einer hohen Stimme fällt es viel stärker auf
const RASP: f32 = 0.4;
/// Zwischen zwei Stößen liegt bei hohen Stimmen eine Lücke, in den Höhen klingt das nach Maschine. Dort kommt
/// darum auf halbem Weg ein zweites, leiseres Stück dazu, nur oberhalb der Grenze (Hz): Grundton und Tiefe bleiben.
const FILL: f32 = 0.5;
const FILL_HZ: f32 = 1200.0;
/// So schnell folgt die Absenkung der gelernten Stimmlage (je Prüfung): rund eine Sekunde, sonst eiert der Anfang
const GLIDE: f32 = 0.006;
/// Tiefer als das (Hz) wird eine hohe Stimme nie, auch nicht beim Knarren am Satzende
const FLOOR_HZ: f64 = 60.0;
/// Gedächtnis für die Stimmlage (Prüfungen zu je 5,3 ms, zusammen gut 12 s Stimme): lauter oder aufgeregter
/// zu sprechen verschiebt sie kaum, ein anderer Sprecher setzt sich nach einigen Sätzen durch
const HOME_KEEP: f32 = 1.0 - 1.0 / 2300.0;
/// Halbtöne ab 50 Hz
const HOME_BINS: usize = 40;

fn tone() -> [Biquad; 4] {
    let mut f = [Biquad::default(); 4];
    f[0].set_lowshelf(FS, CHEST.0, CHEST.1);
    f[1].set_peak(FS, MID.0, 0.7, MID.1);
    f[2].set_peak(FS, CLEAR.0, 1.0, CLEAR.1);
    f[3].set_highshelf(FS, AIR.0, AIR.1);
    f
}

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
    /// Für weibliche Stimmen: hohe zuerst in die Männerlage holen
    pub female: bool,
    /// Schnarren im Takt der Stimme (0..1): jede zweite Periode leiser. Weil es an den Stimmstößen hängt und
    /// nicht an einem festen Takt, schwebt es nie gegen die Stimme und klingt in jeder Stimmlage gleich.
    pub rasp: f32,
    odd: bool,
    seed: u32,
    /// Lückenlos: Tiefenenergie bei der letzten sicheren Erkennung, und wie oft die Tonhöhe seither gehalten wurde
    vlevel: f32, held: u32,
    /// Lückenlos: Anteil der Tiefen (unter 900 Hz) an der Energie der letzten 16 ms
    lowfrac: f32,
    /// Wie oft jede Tonhöhe zuletzt vorkam, und die daraus folgende zusätzliche Absenkung (Halbtöne, 0 oder negativ)
    range: [f32; HOME_BINS], extra: f32,
    /// Wie weit die Stimme als hohe behandelt wird (0 = gar nicht, 1 = ganz), dazu ihr Klangfilter
    high: f32, known: bool, eq: [Biquad; 4],
    /// Nur die Höhen des Eingangs, für die Stücke zwischen den Stößen
    air: Vec<f32>, hp: [Biquad; 2],
    /// Nur zum Messen: je Korn die Eingangszeit und ob es mit erkannter Tonhöhe entstand
    #[doc(hidden)] pub trace: Option<Vec<(f64, bool, f32)>>,
}

impl Shifter {
    pub fn new() -> Self {
        Self {
            inp: vec![0.0; N], low: vec![0.0; N], out: vec![0.0; N], n: N as u64,
            dec: vec![0.0; DN], dn: 0, lp: [Biquad::lowpass(FS, 900.0); 2],
            period: 240.0, voiced: false, jump: 0, locked: false, local: 240.0, mark: N as f64, ts: N as f64, ratio: 1.0, formant: 1.0, mask: false, seed: 0x2545_F491, vlevel: 0.0, held: 0, lowfrac: 1.0, rasp: 0.0, odd: false, range: [0.0; HOME_BINS], extra: 0.0, high: 0.0, known: false, female: false, eq: tone(), air: vec![0.0; N], hp: [Biquad::highpass(FS, FILL_HZ); 2], trace: None,
        }
    }
    pub fn reset(&mut self) {
        self.inp.fill(0.0); self.low.fill(0.0); self.air.fill(0.0); self.out.fill(0.0); self.dec.fill(0.0);
        self.lp.iter_mut().chain(self.eq.iter_mut()).chain(self.hp.iter_mut()).for_each(Biquad::reset);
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

    /// Stimmlage mitlernen: Median der sicher erkannten Tonhöhen. Schon das erste erkannte Stück einer Stimme
    /// zählt voll, sie ist also vom ersten Wort an richtig verstellt. Bleibt bei `reset` erhalten.
    fn learn(&mut self) {
        let st = |f: f32| 12.0 * (f / 50.0).log2();
        self.range.iter_mut().for_each(|v| *v *= HOME_KEEP);
        self.range[(st(FS / self.period).max(0.0) as usize).min(HOME_BINS - 1)] += 1.0;
        let half = self.range.iter().sum::<f32>() * 0.5;
        let mut s = 0.0;
        for (i, v) in self.range.iter().enumerate() {
            if s + v >= half {
                let mid = i as f32 + (half - s) / v.max(1e-9);
                let k = ((mid - st(HIGH_FROM)) / (st(HIGH_FULL) - st(HIGH_FROM))).clamp(0.0, 1.0);
                let high = k * k * (3.0 - 2.0 * k);
                let extra = (st(HOME) - mid) * high;
                // Die allererste Stelle gilt sofort. Danach: kleine Schwankungen sanft, große Abstände (erster
                // Laut falsch gelesen) in Zehntelsekunden, der Wechsel zwischen hoch und tief ebenso.
                let g = if !self.known { 1.0 } else if high > 0.5 && self.high > 0.7 {
                    (GLIDE * (1.0 + (extra - self.extra).powi(2))).min(0.08)
                } else { 0.08 };
                self.known = true;
                self.high += (high - self.high) * g;
                self.extra += (extra - self.extra) * g;
                if high == 0.0 && self.high < 0.01 { self.high = 0.0; self.extra = 0.0 }
                break;
            }
            s += v;
        }
    }
    /// Zusätzliche Absenkung nur für weibliche Stimmen beim lückenlosen Verstellen nach unten. Ab drei Halbtönen am
    /// Regler ganz, darunter anteilig: So springt nichts, wenn man ihn bis null zieht.
    fn amount(&self) -> f32 { if self.mask && self.female { (self.ratio.log2() * -4.0).clamp(0.0, 1.0) } else { 0.0 } }
    fn extra(&self) -> f32 { self.extra * self.amount() }
    /// Verhältnis der Tonhöhe einschließlich Stimmlage. Regler allein gehen bis eine Oktave (0,5).
    fn ratio(&self) -> f64 { (self.ratio * (self.extra() / 12.0).exp2()).clamp(0.22, 2.5) as f64 }
    /// Gelernte Stimmlage aus einer anderen Kette übernehmen, wenn die mehr gehört hat
    pub fn adopt(&mut self, o: &Self) { if o.range.iter().sum::<f32>() > self.range.iter().sum::<f32>() { self.range = o.range; self.extra = o.extra; self.high = o.high; self.known = o.known } }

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
        if self.mask && self.female { self.learn() }
    }

    #[inline]
    fn read(&self, pos: f64) -> f32 { Self::at(&self.inp, pos) }
    #[inline]
    fn at(buf: &[f32], pos: f64) -> f32 {
        let i = pos.floor();
        let t = (pos - i) as f32;
        let i = i as u64;
        let g = |k: u64| buf[(k & MASK) as usize];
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
        let q = self.ratio();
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
        let f = (self.formant * (-HEAD / 12.0 * self.high * self.amount()).exp2()).clamp(0.5, 2.0) as f64;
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
        let ratio = self.ratio();
        let extra = self.extra();
        let high = self.high * self.amount();
        let (half, spacing, f) = if self.voiced {
            // Sehr tiefe Stimmen: das Korn wird schmaler als die Periode, damit es noch in die feste
            // Verzögerung passt. Die Tonhöhe hängt nur am Abstand der Körner und bleibt richtig.
            ((p / f).min(LATENCY as f64 - self.need() - 0.02 * p - 12.0), if extra < 0.0 { (p / ratio).min((FS as f64 / FLOOR_HZ).max(p)) } else { p / ratio }, f)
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
            gain *= if self.odd { 1.0 - self.rasp * (1.0 - (1.0 - RASP) * high) } else { 1.0 };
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
        if self.voiced && high > 0.0 {
            let center = center + spacing * 0.5;
            let gain = (spacing / half) as f32 * FILL * high;
            for o in (center - half).ceil() as u64..=(center + half).floor() as u64 {
                if o < self.n { continue }
                let d = o as f64 - center;
                let w = 0.5 + 0.5 * (std::f64::consts::PI * d / half).cos();
                self.out[(o & MASK) as usize] += Self::at(&self.air, self.mark + d * f) * w as f32 * gain;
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
        // nur die weiblichen Effekte brauchen das, alle anderen rechnen wie bisher
        if self.female { let h = self.hp[0].run(x); self.air[i] = self.hp[1].run(h) }
        if self.n % DEC as u64 == 0 {
            self.dec[self.dn & (DN - 1)] = l;
            self.dn = (self.dn + 1) & (DN - 1);
            // Beim lückenlosen Verstellen wird ohne erkannte Tonhöhe doppelt so oft geprüft: ein Wort ist schneller erkannt
            if self.n % 256 == 0 || (self.mask && !self.voiced && self.n % 128 == 0) { self.detect(); }
        }
        let o = self.out[i];
        self.out[i] = 0.0;
        self.n += 1;
        let high = self.high * self.amount();
        let o = if high > 0.0 { o + (self.eq.iter_mut().fold(o, |v, f| f.run(v)) - o) * high } else { o };
        loop {
            if self.ts + self.need() + 4.0 > self.n as f64 { break; }
            self.grain();
        }
        o
    }
}
