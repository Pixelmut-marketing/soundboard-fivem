//! Störgeräusche entfernen. RNNoise (über nnnoiseless) dämpft alles, was keine Stimme ist,
//! und meldet je 10 ms, wie sicher dort gesprochen wird. Ohne Sprache bleibt das Mikrofon ganz zu.
//!
//! Darauf drei eigene Prüfungen, weil RNNoise manches für Stimme hält:
//! - Stoßsperre: Klopfen, Trommeln, Herunterfallendes, Tastatur und Klicks setzen schlagartig ein und klingen
//!   nur ab. Bis Stimme erkannt ist (Stimmton mit Obertönen, anhaltender oder anschwellender Pegel), bleibt das
//!   Mikrofon dabei zu; mitten im Reden wird der Stoß unter die Stimme gedrückt.
//! - Andere Stimmen: Wer weiter weg spricht, kommt viel leiser am Mikrofon an als die eigene Stimme, deren
//!   Pegel gelernt wird. Leiser Sprechen und Flüstern bleiben darüber.
//! - Wortanfänge: Ein Laut, der nach einem Einsatz 15 bis 20 ms stehen bleibt statt abzuklingen, ist kein Schlag.
//!   Er macht das Mikrofon sofort auf Probe auf, bevor RNNoise sich sicher ist (bei s, f, sch, t und harten
//!   Einsätzen braucht es dafür 50 bis 300 ms). Bestätigt sich keine Sprache, geht es wieder zu.
//! - Gleichmäßiges Rauschen öffnet nicht: Stimme hebt sich immer vom Raumrauschen ab.
//!
//! Weg vom Mikrofon (Kopf gedreht, in den Raum gesprochen) wird RNNoise unsicher: Es meldet kaum Sprache und
//! schneidet Teile der Stimme heraus, das klingt blubbernd und blechern. Deshalb öffnet auch der Stimmton im
//! Tiefen, der bleibt auf Abstand deutlich, und RNNoise senkt nie tiefer als 16 dB ab, solange gesprochen wird.
//!
//! Keine zusätzliche Wartezeit: Die Laufzeit (20 ms) ist das, was RNNoise selbst braucht (10 ms Block
//! sammeln, 10 ms Überlappung). Diese 20 ms Vorsprung des Eingangs nutzen alle Prüfungen: Ein Stoß ist
//! erkannt und stumm, bevor er am Ausgang wäre.
use nnnoiseless::DenoiseState;
use crate::{FS, biquad::Biquad};

pub const FRAME: usize = DenoiseState::FRAME_SIZE;
/// Laufzeit in Samples: Block sammeln und Überlappung im Filter (20 ms).
pub const LATENCY: usize = 2 * FRAME;
const SCALE: f32 = 32768.0;
/// Haltezeit in Blöcken: Pausen zwischen Wörtern bleiben offen (350 ms)
const HOLD: u32 = 35;
/// Flüstern: so viele Blöcke am Stück muss nach dem Filtern deutlich mehr übrig bleiben als das Raumrauschen
/// (50 ms). Ein Klick oder Stoß ist kürzer und öffnet nicht.
const SOFT_RUN: u32 = 5;
/// Flüstern muss nach dem Filtern so weit über dem Raumrauschen liegen (6 dB)
const SOFT_OVER: f32 = 4.0;
/// und hell genug klingen: Flüstern liegt über 1 kHz, ein dumpfer Stoß gegen den Tisch darunter
const SOFT_BRIGHT: f32 = 0.02;
/// Ab so vielen Blöcken sicherer Sprache (1 s) ist der Pegel der eigenen Stimme bekannt
const LEARN: u32 = 100;
/// Andere Stimmen: öffnen nur, wenn höchstens so viel leiser als die eigene Stimme (-17 dB) ...
const NEAR: f32 = 0.02;
/// ... offen halten bis -25 dB, Flüstern ab -23 dB
const NEAR_HOLD: f32 = 0.003;
const NEAR_SOFT: f32 = 0.005;
/// Stimme liegt mindestens so weit über dem Raumrauschen (3 dB)
const OVER: f32 = 2.0;
/// und mindestens so laut sein (-65 dBFS, als Energie je Sample in RNNoise-Einheiten)
const SOFT_MIN: f32 = 340.0;

// Stoßsperre. Ein Schlag auf den Tisch, ein Klick oder etwas, das herunterfällt, setzt schlagartig ein
// (in einer Millisekunde) und klingt danach nur noch ab. Stimme baut sich auf oder hält an. Weil der
// Ausgang 20 ms hinter dem Eingang liegt, ist das entschieden, bevor der Stoß zu hören wäre.
/// Analyse in 1-ms-Stücken
const SUB: usize = 48;
const LOOK: usize = LATENCY / SUB;
const RING: usize = 64;
const VBUF: usize = 256;
/// Stimmton: so tief muss die normierte Differenz bei der Grundtonperiode sinken (YIN)
const VOICED: f32 = 0.3;
/// und so viele Nulldurchgänge hat Stimme über 700 Hz je Grundtonperiode (Obertöne); ein Ton hat zwei
const RICH: f32 = 6.0;
/// Sprung gegenüber dem Lautesten der 12 ms davor, ab dem ein Stoß beginnt (13 dB)
const JUMP: f32 = 20.0;
/// Sprung über das Lauteste der 12 ms davor, mit dem ein weiterer Stoß in einen abklingenden fällt (5 dB)
const REJUMP: f32 = 3.0;
/// Stimme setzt ein: so weit über dem leisesten Stand seit dem Stoß (4 dB)
const RISE: f32 = 2.5;
/// Stimme hält an: 40 ms nach dem Einsatz noch so viel wie nach 20 ms (-1,5 dB); ein Tisch klingt schneller ab
const SUSTAIN: f32 = 0.7;
/// Bis zur Bestätigung darf es nicht unter diesen Teil des Stands beim Erkennen fallen (-1,5 dB)
const KEEP: f32 = 0.7;
/// und dabei so weit über dem Stand vor dem Stoß liegen (9 dB), sonst ist es nur das Raumrauschen
const ABOVE: f32 = 8.0;
/// So lange nach dem letzten Schlag ist die Sperre vorbei (300 ms)
const MAX_SUB: u32 = 300;
/// Erkannte Stimme gilt erst, wenn sie so viele Millisekunden anhält und kein weiterer Schlag folgt
const CONFIRM: u32 = 10;
/// So viele Millisekunden zurück wird dann wieder freigegeben (alles, was noch nicht gespielt ist)
const PRE: usize = 18;
/// Während gesprochen wird, zählt nur ein Stoß, der lauter ist als die lautesten Stellen der Stimme gerade eben;
/// er wird auf deren Pegel gedrückt. Leisere Stöße gehen in der Stimme unter, und Wortanfänge (t, k, p) bleiben heil.
/// Die lautesten Stellen klingen so schnell ab (10 dB je Sekunde, Energie je Millisekunde)
const PEAK_FALL: f32 = 0.9977;
/// In einer kurzen Pause (150 bis 350 ms, das Mikrofon ist noch offen) wird ein Stoß auf ein Zehntel davon
/// gedrückt statt ganz weggenommen: Fängt dort das nächste Wort an, klingt es kurz gedämpft, wird aber nie verschluckt
const PAUSE_CAP: f32 = 0.1;
/// Wortanfang: so viele Millisekunden muss ein Zischen stehen bleiben (in 3-ms-Stücken verglichen) ...
const STEADY: usize = 15;
/// ... so viel vom lautesten Stück muss das leiseste und das letzte noch haben (-6 dB); Klicks und Tasten sind da längst weg
const FLAT: f32 = 0.25;
/// Stimmhaft: die Mitten (700 Hz bis 3,5 kHz) in den zweiten 10 ms gegen die ersten (-3 dB). Ein Tisch klingt dort in wenigen ms ab.
const LEVEL: f32 = 0.5;
/// Dumpfe Laute (m, n, u) haben wenig Mitten, müssen dafür fast unverändert stehen bleiben (-1 dB)
const HUM: f32 = 0.8;
/// So viel Höhen oder Mitten muss der Laut haben (Anteil an der Energie): Was dumpf nachschwingt, ist der Tisch
const BRIGHT: f32 = 0.05;
const MIDS: f32 = 0.03;
/// So viele Blöcke bleibt auf Probe offen (200 ms), dann muss Sprache erkannt sein
const TRIAL: u32 = 20;
/// Höchstens so tief senkt RNNoise ab, solange gesprochen wird (-16 dB): Tiefer entstehen bei leiser, halliger
/// Stimme Löcher, die als Blubbern und Zwitschern zu hören sind. Raumrauschen bleibt so weit unter der Stimme.
const FLOOR_MIX: f32 = 0.3;
/// Versatz von RNNoise in Samples: Ausgang gegenüber Eingang
const DRY: usize = LATENCY - 1;
/// Stimmton im Tiefen: Prüffenster 20 ms, Grundton 66 bis 500 Hz (auf 8 kHz)
const PW: usize = 160;
const PT: usize = 120;
const PMIN: usize = 16;
const PBUF: usize = 512;
/// so tief muss die normierte Differenz sinken (deutlich periodisch)
const PITCHED: f32 = 0.4;
/// und so viele Nulldurchgänge je Periode: Stimme hat Obertöne, ein nachklingender Tisch schwingt als reiner Ton
const PRICH: f32 = 3.0;

pub struct Denoiser {
    st: Box<DenoiseState<'static>>,
    inb: Box<[f32; FRAME]>,
    /// Fertiger Block, der gerade gespielt wird
    out: Box<[f32; FRAME]>,
    pos: usize,
    /// Sprachmeldung des vorigen Blocks
    last: f32,
    hold: u32, open: bool, gain: f32, warm: bool,
    pub vad: f32,
    /// Raumrauschen am Eingang (Energie je Sample) und wie viele Blöcke am Stück nach Flüstern klingen
    floor: f32, soft: u32,
    imp: Box<Impact>,
    /// Pegel der eigenen Stimme (Energie je Sample) und aus wie vielen Blöcken er gelernt ist
    own: f32, learned: u32,
    /// Stimmton im Tiefen und wie viele Blöcke am Stück
    pitch: Box<Pitch>, pitched: u32,
    /// Eingang, um RNNoise nie tiefer als FLOOR_MIX absenken zu lassen
    dry: Box<[f32; 1024]>, dn: usize,
    /// Auf Probe offen: verbleibende Blöcke. Danach erst wieder, wenn es dazwischen ruhig war.
    trial: u32, spent: bool,
}

/// Abstand des Endes von `x` (alles ab T) zu sich selbst, um 1..=T Werte verschoben (YIN). Der Prozessor rechnet 8
/// Verschiebungen nebeneinander, jede für sich in derselben Reihenfolge wie einzeln: auf das letzte Bit gleich.
fn diffs<const T: usize>(x: &[f32]) -> [f32; T] {
    const L: usize = 8;
    let mut d = [0f32; T];
    for g in (0..T).step_by(L) {
        let mut s = [0f32; L];
        // Verschiebungen g + 1 ..= g + L, rückwärts im Speicher
        for (a, w) in x[T..].iter().zip(x[T - g - L..].windows(L)) {
            let w: &[f32; L] = w.try_into().unwrap();
            for i in 0..L { let v = a - w[i]; s[i] += v * v; }
        }
        for i in 0..L { d[g + i] = s[L - 1 - i] }
    }
    d
}

/// Stimmton im Tiefen (80 Hz bis 1 kHz). Auch weit weg vom Mikrofon und mit viel Raum bleibt eine Stimme dort
/// deutlich periodisch, Lüfter- und Raumrauschen nicht.
struct Pitch { hp: Biquad, lp1: Biquad, lp2: Biquad, dec: u32, buf: [f32; PBUF], n: usize }
impl Pitch {
    fn new() -> Self { Self { hp: Biquad::highpass(FS, 80.0), lp1: Biquad::lowpass(FS, 1000.0), lp2: Biquad::lowpass(FS, 1000.0), dec: 0, buf: [0.0; PBUF], n: 0 } }
    #[inline]
    fn feed(&mut self, v: f32) {
        let y = self.lp2.run(self.lp1.run(self.hp.run(v)));
        self.dec += 1;
        if self.dec == 6 { self.dec = 0; self.buf[self.n % PBUF] = y; self.n += 1; }
    }
    /// Sind die letzten 20 ms stimmhaft (wie YIN, dazu Obertöne)?
    fn voiced(&self) -> bool {
        if self.n < PW + PT { return false }
        let mut b = [0f32; PW + PT];
        for (i, v) in b.iter_mut().enumerate() { *v = self.buf[(self.n - PW - PT + i) % PBUF] }
        let x = |i: usize| b[i];
        let d = diffs::<PT>(&b);
        let mut sum = 0.0;
        let mut nd = [1f32; PT + 1];
        for t in 1..=PT {
            sum += d[t - 1];
            nd[t] = d[t - 1] * t as f32 / sum.max(1e-9);
        }
        let Some(mut at) = (PMIN..=PT).find(|&t| nd[t] < PITCHED) else { return false };
        while at < PT && nd[at + 1] < nd[at] { at += 1 }
        let th = 0.3 * ((0..PW).map(|i| x(PT + i) * x(PT + i)).sum::<f32>() / PW as f32).sqrt();
        let (mut zc, mut up) = (0, x(PT) >= 0.0);
        for i in 1..PW {
            let v = x(PT + i);
            if up && v < -th { up = false; zc += 1 } else if !up && v > th { up = true; zc += 1 }
        }
        zc as f32 * at as f32 / PW as f32 >= PRICH
    }
}

/// Stoßsperre: Energie je Millisekunde am Eingang und daraus je Millisekunde, wie viel durchdarf
struct Impact {
    acc: f32, k: usize, n: usize,
    /// Stimmton-Prüfung: Eingang auf 700 Hz bis 3,5 kHz begrenzt und auf 8 kHz heruntergetaktet
    vhp: Biquad, vlp1: Biquad, vlp2: Biquad, dec: u32, vbuf: [f32; VBUF], vn: usize, voiced: u32,
    e: [f32; RING], pass: [f32; RING],
    /// Dasselbe nur in den Mitten und nur in den Höhen
    mid: [f32; RING], hi: [f32; RING], am: f32, ah: f32, lv: f32,
    /// Wann zuletzt etwas schlagartig dazukam, insgesamt oder nur in den Mitten oder Höhen
    hit: usize,
    /// Sperre aktiv, Millisekunden seit dem letzten Stoß, leisester Stand danach (ab 20 ms) und Stand bei 20 ms
    on: bool, since: u32, vmin: f32, vref: f32,
    /// Pegel vor dem ersten Stoß: Stimme muss deutlich darüber liegen
    base: f32,
    /// Pegel, als Stimme erkannt wurde: bis zur Bestätigung darf es nicht abklingen
    wref: f32,
    /// Zeitpunkte der letzten zwei Sprünge: kommen sie im Takt einer Grundtonperiode, schwillt Stimme an
    t1: usize, t2: usize,
    /// Stimme erkannt: freigegeben wird, wenn sie so viele Millisekunden anhält und kein neuer Schlag kommt
    wait: u32,
    /// Statt ganz zu sperren nur auf diesen Pegel begrenzen (es wird gerade gesprochen), sonst 0
    cap: f32,
    /// Pegel der eigenen Stimme (Energie je Sample) und Blöcke seit der letzten Stimme
    voice: f32, quiet: u32,
    /// lauteste Stellen der eigenen Stimme gerade eben (Energie je Millisekunde)
    peak: f32,
    g: f32,
}

impl Impact {
    fn new() -> Self {
        Self { acc: 0.0, k: 0, n: 0, vhp: Biquad::highpass(FS, 700.0), vlp1: Biquad::lowpass(FS, 3500.0), vlp2: Biquad::lowpass(FS, 3500.0), dec: 0, vbuf: [0.0; VBUF], vn: 0, voiced: 0, e: [0.0; RING], pass: [1.0; RING], mid: [0.0; RING], hi: [0.0; RING], am: 0.0, ah: 0.0, lv: 0.0, hit: 0, on: false, since: 0, vmin: 0.0, vref: 0.0, base: 0.0, wref: 0.0, wait: 0, t1: 0, t2: 0,
               cap: 0.0, voice: 0.0, quiet: u32::MAX / 2, peak: 0.0, g: 1.0 }
    }
    fn at(&self, back: usize) -> f32 { self.e[(self.n + RING - 1 - back) % RING] }
    fn mean(&self, from: usize, to: usize) -> f32 { (from..=to).map(|b| self.at(b)).sum::<f32>() / (to - from + 1) as f32 }
    fn max(&self, from: usize, to: usize) -> f32 { (from..=to).map(|b| self.at(b)).fold(0.0, f32::max) }

    /// Setzt hier gerade ein Laut ein, der stehen bleibt? `min`: so laut muss er sein (Energie je Sample).
    fn starts(&self, min: f32) -> bool {
        let age = self.n - self.hit;
        if self.n < 32 || age < STEADY { return false }
        let sum = |b: &[f32; RING], from: usize, len: usize| (from..from + len).map(|k| b[(self.n - 1 - k) % RING]).sum::<f32>() / len as f32;
        // Zischen: in den Höhen gleichmäßig
        let e = self.mean(0, STEADY - 1);
        if e > min {
            let g: [f32; STEADY / 3] = std::array::from_fn(|i| sum(&self.hi, i * 3, 3));
            let top = g.iter().cloned().fold(0.0, f32::max);
            if top > BRIGHT * e && g.iter().all(|v| *v > FLAT * top) { return true }
        }
        // Stimme: in den Mitten nach 20 ms noch fast so laut wie am Anfang
        let e = self.mean(0, 9);
        if age >= 20 && e > min {
            let (a, b) = (sum(&self.mid, 10, 10), sum(&self.mid, 0, 10));
            return b > LEVEL * a && b > MIDS * e || b > HUM * a && b > 0.2 * MIDS * e;
        }
        false
    }
    /// Sperre aufheben; was noch nicht gespielt ist, wird wieder hörbar
    fn release(&mut self) {
        self.on = false; self.wait = 0;
        for b in 0..=PRE { self.pass[(self.n - 1 - b) % RING] = 1.0 }
    }

    /// Eine Millisekunde ist komplett
    fn sub(&mut self, floor: f32) {
        let e = self.acc / SUB as f32;
        self.acc = 0.0;
        self.e[self.n % RING] = e;
        self.mid[self.n % RING] = self.am / SUB as f32;
        self.hi[self.n % RING] = self.ah / SUB as f32;
        (self.am, self.ah) = (0.0, 0.0);
        self.n += 1;
        // Schlag in ein Nachklingen hinein: lauter als alles in den 12 ms davor (eine Grundtonperiode ist kürzer)
        if self.n > 13 && [&self.e, &self.mid, &self.hi].iter().any(|b| {
            let v = |k: usize| b[(self.n - 1 - k) % RING];
            v(0) > REJUMP * (1..=12).map(v).fold(0.0, f32::max)
        }) { self.hit = self.n }
        if self.n < 16 { self.pass[(self.n - 1) % RING] = 1.0; return }
        // Bezug ist das Lauteste der 12 ms davor: Stimme hat in jeder Grundtonperiode eine Spitze, die darf nicht zählen
        let bg = self.max(3, 14).max(floor.max(SOFT_MIN / 16.0));
        // Pegel über 20 ms: mindestens eine ganze Grundtonperiode, sonst schwankt er bei tiefen Stimmen von Puls zu Puls
        let e10 = self.mean(0, 19);
        // gerade gesprochen und Mikrofon noch offen (Haltezeit)
        let speaking = self.quiet < 15;
        let recent = self.quiet < HOLD;
        self.peak *= PEAK_FALL;
        if speaking && !self.on { self.peak = self.peak.max(e) }
        // Ein weiterer Schlag in ein Nachklingen hinein ist deutlich lauter als alles in den 12 ms davor. Stimme nicht:
        // jede Grundtonperiode (2,5 bis 12 ms) ist etwa so laut wie die vorige.
        let rehit = e > REJUMP * self.max(1, 12) && e > JUMP * floor.max(SOFT_MIN / 16.0);
        if !self.on && e > JUMP * bg && (!speaking || e > self.peak) {
            self.on = true; self.since = 0; self.base = self.mean(3, 14).max(floor); self.voiced = 0;
            self.t1 = 0; self.t2 = self.n;
            // gerade gesprochen: auf die lautesten Stellen der Stimme begrenzen, sonst ganz weg
            self.cap = if recent { self.peak.max(self.voice).max(bg) * if speaking { 1.0 } else { PAUSE_CAP } } else { 0.0 };
            // schon kurz vor dem Einsatz zu
            if self.cap == 0.0 { for b in 1..3 { let i = (self.n - 1 - b) % RING; self.pass[i] = 0.0; } }
        } else if self.on && rehit && self.n - self.t2 <= 2 {
            // derselbe Schlag, er baut sich nur über zwei Millisekunden auf
        } else if self.on && rehit && self.pulse() {
            // anschwellende Stimme: Sprung um Sprung im Takt der Grundtonperiode
            if self.wait == 0 { self.wait = 1; self.wref = self.mean(0, 19) }
            self.t1 = self.t2; self.t2 = self.n;
        } else if self.on && rehit && self.voiced == 0 {
            self.since = 0; self.wait = 0;
            self.t1 = self.t2; self.t2 = self.n;
        } else if self.on {
            self.since += 1;
            if self.since == 20 { self.vmin = e10; self.vref = e10 }
            if self.since > 20 { self.vmin = self.vmin.min(e10) }
            // Stimmton: deutlich periodisch mit Obertönen (alle 2 ms geprüft, dreimal hintereinander)
            if self.since >= 6 && self.since % 2 == 0 {
                self.voiced = if self.voicing() { self.voiced + 1 } else { 0 };
                if self.voiced >= 3 && self.wait == 0 && e10 > ABOVE * self.base { self.wait = CONFIRM; self.wref = e10 }
            }
            let above = e10 > ABOVE * self.base;
            // Ansteigen allein zählt nur mitten im Reden; in der Stille ist es oft der nächste, leisere Schlag
            let rise = self.cap > 0.0 && self.since >= 24 && above && e10 > RISE * self.vmin;
            // ein Nachklingen wird stetig leiser, Stimme bleibt stehen: 20 ms nach dem Einsatz und 20 ms danach
            let hold = self.since == 40 && above && e10 >= SUSTAIN * self.vref;
            if self.wait == 0 && (rise || hold) { self.wait = 1; self.wref = e10 }
            else if self.wait > 0 {
                // bestätigt erst, wenn es nicht gleich wieder abklingt wie ein Schlag
                self.wait += 1;
                if e10 < KEEP * self.wref { self.wait = 0 }
            }
            if self.wait > CONFIRM || self.since > MAX_SUB {
                let voice = self.wait > CONFIRM;
                self.on = false; self.wait = 0;
                // Stimme: die Millisekunden davor (noch nicht gespielt) wieder hörbar machen
                if voice { for b in 1..=PRE { let i = (self.n - 1 - b) % RING; self.pass[i] = 1.0; } }
            }
        }
        let i = (self.n - 1) % RING;
        // gedrückt zählt immer als Stoß (unter 0,99), damit RNNoise sein Nachklingen nicht für Stimme hält
        self.pass[i] = if !self.on { 1.0 } else if self.cap > 0.0 { (self.cap / e.max(1e-9)).sqrt().min(0.98) } else { 0.0 };
    }
    /// Ein Eingangssample für die Stimmton-Prüfung
    #[inline]
    fn feed(&mut self, v: f32) {
        let y = self.vlp2.run(self.vlp1.run(self.vhp.run(v)));
        self.am += y * y;
        self.ah += (v - self.lv) * (v - self.lv);
        self.lv = v;
        self.dec += 1;
        if self.dec == 6 { self.dec = 0; self.vbuf[self.vn % VBUF] = y; self.vn += 1; }
    }
    /// Ist das Letzte (10 ms) stimmhaft? Periodisch mit einer Grundtonperiode von 2,5 bis 15 ms (wie YIN) und
    /// dabei kein reiner Ton: Ein nachklingender Tisch schwingt in einzelnen, unharmonischen Tönen, eine Stimme hat
    /// über 700 Hz viele Obertöne desselben Grundtons.
    fn voicing(&self) -> bool {
        const W: usize = 80;
        const T: usize = 120;
        if self.vn < W + T { return false }
        let mut b = [0f32; W + T];
        for (i, v) in b.iter_mut().enumerate() { *v = self.vbuf[(self.vn - W - T + i) % VBUF] }
        let x = |i: usize| b[i];
        let d = diffs::<T>(&b);
        // wie YIN: die erste Periode, bei der die normierte Differenz unter die Schwelle fällt, dort das Minimum.
        // Liegt sie unter 2,5 ms, ist es ein hoher Ton (etwa ein klingendes Glas oder Blech), keine Stimme.
        let mut sum = 0.0;
        let mut n = [0f32; T + 1];
        for t in 1..=T { sum += d[t - 1]; n[t] = d[t - 1] * t as f32 / sum.max(1e-9); }
        let Some(mut at) = (2..=T).find(|&t| n[t] < VOICED) else { return false };
        while at < T && n[at + 1] < n[at] { at += 1 }
        // Oktavfehler: war schon die halbe Periode fast so gut, ist das die eigentliche
        if n[at / 2].min(n[at / 2 + 1]) < 0.5 { at /= 2 }
        if at < 20 { return false }
        // reiner Ton: nur zwei Nulldurchgänge je Periode. Gezählt mit Abstand zur Null, damit Raumrauschen nicht mitzählt.
        let th = 0.3 * ((0..W).map(|i| x(T + i) * x(T + i)).sum::<f32>() / W as f32).sqrt();
        let (mut zc, mut up) = (0, x(T) >= 0.0);
        for i in 1..W {
            let v = x(T + i);
            if up && v < -th { up = false; zc += 1 } else if !up && v > th { up = true; zc += 1 }
        }
        zc as f32 * at as f32 / W as f32 >= RICH
    }
    /// Kommt der Sprung eben im selben Abstand wie der vorige, und passt der zu einer Stimme (3 bis 13 ms)?
    fn pulse(&self) -> bool {
        let (a, b) = (self.t2 - self.t1, self.n - self.t2);
        self.t1 > 0 && (3..=13).contains(&a) && (3..=13).contains(&b) && a.abs_diff(b) <= 2
    }
    /// Wie viel von der Millisekunde, die gerade am Ausgang ist, durchdarf (geglättet)
    fn gain(&mut self) -> f32 {
        let t = if self.n >= LOOK { self.pass[(self.n - LOOK) % RING] } else { 1.0 };
        // mitten im Reden langsamer wieder auf (5 ms), sonst flattert die Stimme von Millisekunde zu Millisekunde
        self.g += (t - self.g) * if t < self.g { 0.06 } else if self.cap > 0.0 { 0.004 } else { 0.02 };
        self.g
    }
    /// Fällt eine der Millisekunden (so weit zurück) in einen gesperrten oder gedämpften Stoß
    fn blocked(&self, from: usize, to: usize) -> bool { (from..=to).any(|b| self.n > b && self.pass[(self.n - 1 - b) % RING] < 0.99) }
}

impl Denoiser {
    pub fn new() -> Self {
        Self { st: DenoiseState::new(), inb: Box::new([0.0; FRAME]), out: Box::new([0.0; FRAME]), pos: 0,
               last: 0.0, hold: 0, open: false, gain: 0.0, warm: false, vad: 0.0, floor: -1.0, soft: 0, imp: Box::new(Impact::new()), own: 0.0, learned: 0,
               pitch: Box::new(Pitch::new()), pitched: 0, dry: Box::new([0.0; 1024]), dn: 0, trial: 0, spent: false }
    }
    pub fn is_open(&self) -> bool { self.open }
    /// Für Prüfstände: Stoßsperre aktiv, wie viel sie gerade durchlässt, gelernter Pegel der eigenen Stimme
    #[doc(hidden)]
    pub fn diag(&self) -> (bool, f32, f32) { (self.imp.on, self.imp.g, self.own) }

    fn frame(&mut self) {
        let p = self.st.process_frame(&mut self.out[..], &self.inb[..]);
        // Der erste Block enthält Einschwingreste
        let p = if self.warm { p } else { self.warm = true; self.out.fill(0.0); 0.0 };
        self.vad = p;
        // Der eben fertige Block gehört zum vorigen Eingangsblock; `p` umfasst ihn und den folgenden,
        // `last` ihn und den davor. Zwei sichere Meldungen öffnen, ein einzelner Knall nicht.
        let (a, b) = (self.last, p);
        let sure = a.min(b) >= 0.5 && a.max(b) >= 0.85;
        // Flüstern hat keinen Stimmton, die Sprachmeldung bleibt dabei niedrig. RNNoise lässt es aber stehen,
        // während es Raumrauschen entfernt: bleibt nach dem Filtern 50 ms am Stück deutlich mehr übrig als das
        // Raumrauschen, wird geflüstert.
        let e_in = self.inb.iter().map(|v| v * v).sum::<f32>() / FRAME as f32;
        let e_out = self.out.iter().map(|v| v * v).sum::<f32>() / FRAME as f32;
        let e_hi = self.out.windows(2).map(|w| (w[1] - w[0]) * (w[1] - w[0])).sum::<f32>() / FRAME as f32;
        if self.floor < 0.0 { self.floor = e_in }
        // Raumrauschen: folgt leiseren Stellen schnell, lauteren nur langsam (3 dB je Sekunde)
        if e_in < self.floor { self.floor += (e_in - self.floor) * 0.3 } else { self.floor *= 1.007 }
        let soft = e_out > self.floor.max(SOFT_MIN / SOFT_OVER) * SOFT_OVER && e_hi > SOFT_BRIGHT * e_out;
        self.soft = if soft { self.soft + 1 } else { 0 };
        let whisper = self.soft >= SOFT_RUN;
        // Die Sprachmeldung umfasst den Block am Ausgang (10 bis 20 ms zurück) und den eben gelesenen. Fällt einer
        // davon in einen gesperrten Stoß, zählt sie nicht: RNNoise hält das Nachklingen eines Tisches gern für Stimme.
        let hit = self.imp.blocked(0, 19);
        // Stimme hebt sich immer vom Raumrauschen ab; ohne das hält RNNoise gleichmäßiges Rauschen manchmal für Stimme
        let loud = e_in > OVER * self.floor;
        // Wer weiter weg spricht (jemand im Raum, ein Fernseher), kommt deutlich leiser am Mikrofon an als die eigene
        // Stimme. Sobald die bekannt ist, öffnet nur, was laut genug ist; Flüstern darf leiser sein.
        let known = self.learned >= LEARN;
        let near = !known || e_in > self.own * if self.open { NEAR_HOLD } else { NEAR };
        let near_soft = !known || e_in > self.own * NEAR_SOFT;
        // Stimmton im Tiefen, 20 ms am Stück: Stimme auch dort, wo RNNoise auf Abstand unsicher wird
        self.pitched = if self.pitch.voiced() { self.pitched + 1 } else { 0 };
        let tonal = self.pitched >= 2;
        let voice = !hit && ((loud && near && (sure || b >= 0.95 || (self.open && b >= 0.5) || tonal)) || (whisper && near_soft));
        // eigene Stimme lernen: sichere, laute Sprache
        if !hit && loud && sure && (!known || e_in > self.own * NEAR) {
            self.own = if self.learned == 0 { e_in } else { self.own + (e_in - self.own) * 0.02 };
            self.learned = self.learned.saturating_add(1);
        } else if known { self.own *= 0.9999 }
        if voice { self.open = true; self.hold = HOLD; self.imp.quiet = 0; self.imp.voice += (e_in - self.imp.voice) * 0.1 }
        else {
            self.imp.quiet = self.imp.quiet.saturating_add(1);
            if self.hold > 0 { self.hold -= 1 } else if self.trial > 0 { self.trial -= 1; self.spent = true } else { self.open = false }
        }
        if voice { self.trial = 0; self.spent = false }
        else if e_in < 4.0 * self.floor { self.spent = false }
        self.last = p;
    }

    /// Wortanfang (je Millisekunde, solange zu ist): auf Probe öffnen, bevor er am Ausgang ankommt
    fn onset(&mut self, floor: f32) {
        let near = if self.learned >= LEARN { self.own * NEAR } else { 0.0 };
        if self.imp.starts(near.max(ABOVE * floor.max(SOFT_MIN))) { self.imp.release(); self.open = true; self.trial = TRIAL; }
    }

    /// Ein Sample rein, entrauschtes Sample raus, ohne Sprache stumm. 20 ms Laufzeit.
    #[inline]
    pub fn run(&mut self, x: f32) -> f32 {
        let v = (x * SCALE).clamp(-SCALE, SCALE - 1.0);
        self.inb[self.pos] = v;
        self.dry[self.dn] = v;
        let d = self.dry[(self.dn + 1024 - DRY) % 1024];
        self.dn = (self.dn + 1) % 1024;
        let o = self.out[self.pos];
        let y = (o + (d - o) * FLOOR_MIX) / SCALE * self.imp.gain();
        self.imp.acc += v * v;
        self.imp.feed(v);
        self.pitch.feed(v);
        self.imp.k += 1;
        if self.imp.k == SUB { self.imp.k = 0; let f = self.floor.max(0.0); self.imp.sub(f); if !self.open && !self.spent { self.onset(f) } }
        self.pos += 1;
        if self.pos == FRAME { self.pos = 0; self.frame(); }
        // weich auf (3 ms), weich zu (80 ms)
        let t = if self.open { 1.0 } else { 0.0 };
        self.gain += (t - self.gain) * if self.open { 1.0 / 144.0 } else { 1.0 / 3840.0 };
        if self.gain < 1e-4 && !self.open { self.gain = 0.0 }
        y * self.gain
    }
}

impl Default for Denoiser { fn default() -> Self { Self::new() } }
