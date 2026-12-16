//! Musik für den Sprachkanal aufbereiten. FiveM (pma-voice) überträgt das Mikrofon in Mono mit einem
//! Sprach-Codec (Opus, normal 48 kbit/s), schneidet je nach Einstellung die Tiefen ab und spielt es bei den
//! anderen oft über Headsets oder leise im Spiel ab. Rohe Musik klingt dort dünn und flach. Darum:
//!
//! - Bass als Obertöne, nur ein Hauch: Aus dem Tiefbass (unter 120 Hz) werden seine Obertöne erzeugt. Das Ohr hört daraus
//!   den Grundton wieder heraus, auch wenn der selbst abgeschnitten wird oder der Lautsprecher ihn nicht kann.
//! - Drei Bänder einzeln sanft verdichtet (Bass, Mitten, Höhen): Die Musik bleibt gleichmäßig voll und präsent,
//!   statt dass leise Stellen im Codec und im Spiellärm untergehen.
//! - Etwas mehr Präsenz um 3 kHz, damit Gesang und Rap deutlich bleiben.
//!
//! Früher waren Obertöne und Verdichtung viel kräftiger, für FiveM mit Rauschfilter und Tiefenfilter. Ohne
//! diese Filter (Rauschunterdrückung aus, `setvoiceintent music`) machte das den Bass dumpf (Obertöne um
//! 250 Hz, nur 7 dB unter dem Bass) und drückte den Gesang. Gemessen mit `examples/musik_bass.rs`.
//! - Stimme vor Musik: Wird gesprochen, macht die Musik vor allem in den Mitten Platz (dort liegt die
//!   Verständlichkeit der Stimme). Bass und Höhen bleiben stehen, so läuft die Musik spürbar weiter.
//!
//! Keine Laufzeit: alles sind gewöhnliche Filter und Pegelregler.
use crate::{FS, biquad::Biquad, dynamics::Compressor, loudness::KWeight};

/// Trennfrequenzen der drei Bänder
const LOW: f32 = 200.0;
const HIGH: f32 = 3000.0;
/// Bandgrenze des Tiefbasses, aus dem Obertöne entstehen, und wie kräftig sie dazukommen
const SUB: f32 = 120.0;
const HARM: f32 = 0.15;
/// Präsenz um 3 kHz (dB)
const PRESENCE: f32 = 1.5;
/// Absenkung, solange gesprochen wird: Bass, Mitten, Höhen (-3, -10, -6 dB)
const DUCK: [f32; 3] = [0.7, 0.32, 0.5];
/// So lange bleibt die Musik nach dem letzten Wort noch unten, damit sie zwischen Wörtern nicht pumpt
const HOLD: f32 = 0.35;

#[inline]
fn two(b: &mut [Biquad; 2], x: f32) -> f32 { let y = b[0].run(x); b[1].run(y) }

pub struct MusicTx {
    lo: [Biquad; 2], hi: [Biquad; 2],
    sub: [Biquad; 2], harm_hp: [Biquad; 2], harm_lp: Biquad,
    comp: [Compressor; 3],
    pres: Biquad,
    duck: [f32; 3], hold: u32,
    /// Samples ohne Musik am Stück; nach einer Sekunde Pause rechnet die Bearbeitung nicht mehr mit
    idle: u32,
    /// Lautheit vorher und nachher (K-bewertet, über etwa 10 s), damit die Bearbeitung nicht lauter
    /// oder leiser macht: Der Regler „Lautstärke der Musik“ behält seine Bedeutung
    k_in: KWeight, k_out: KWeight, p_in: f32, p_out: f32, gain: f32,
    /// Wie weit gerade abgesenkt ist (1 = gar nicht), über die Bänder gemittelt
    pub level: f32,
}

impl MusicTx {
    pub fn new() -> Self {
        let band = |thr: f32, ratio: f32, att: f32, rel: f32| {
            let mut c = Compressor::new(att, rel);
            c.thr = thr; c.ratio = ratio;
            c
        };
        let mut pres = Biquad::default();
        pres.set_peak(FS, 3000.0, 0.8, PRESENCE);
        Self {
            lo: [Biquad::lowpass(FS, LOW), Biquad::lowpass(FS, LOW)],
            hi: [Biquad::highpass(FS, HIGH), Biquad::highpass(FS, HIGH)],
            sub: [Biquad::lowpass(FS, SUB), Biquad::lowpass(FS, SUB)],
            harm_hp: [Biquad::highpass(FS, 90.0), Biquad::highpass(FS, 90.0)],
            harm_lp: Biquad::lowpass(FS, 450.0),
            // sanft (sonst wird der Bass dumpf und der Gesang flach); Bass langsamer, Höhen schnell
            comp: [band(-28.0, 1.5, 12.0, 220.0), band(-32.0, 1.2, 6.0, 150.0), band(-38.0, 1.2, 2.0, 90.0)],
            pres,
            duck: [1.0; 3], hold: 0, idle: 0,
            k_in: KWeight::new(), k_out: KWeight::new(), p_in: 1e-9, p_out: 1e-9, gain: 1.45, // typischer Ausgleich: +3 dB
            level: 1.0,
        }
    }

    /// Ausgleich, den die Lautheitsangleichung gerade braucht, in dB
    pub fn makeup_db(&self) -> f32 { 20.0 * self.gain.log10() }

    /// Ein Mono-Sample Musik; `talk`: gerade wird gesprochen (Stimme vor Musik)
    #[inline]
    pub fn run(&mut self, m: f32, talk: bool) -> f32 {
        // Stimme vor Musik: schnell weg (30 ms), nach dem letzten Wort kurz halten, dann langsam zurück (600 ms)
        if talk { self.hold = (HOLD * FS) as u32 } else { self.hold = self.hold.saturating_sub(1) }
        let down = talk || self.hold > 0;
        let mut sum = 0.0;
        for (d, t) in self.duck.iter_mut().zip(DUCK) {
            let t = if down { t } else { 1.0 };
            *d += (t - *d) * if t < *d { 1.0 / (0.03 * FS) } else { 1.0 / (0.6 * FS) };
            sum += *d;
        }
        self.level = sum / 3.0;
        // keine Musik: nichts zu tun (Filter und Regler sind dann längst ausgeklungen)
        if m.abs() < 1e-6 { self.idle = self.idle.saturating_add(1) } else { self.idle = 0 }
        if self.idle > FS as u32 { return 0.0 }
        // Bass als Obertöne: Gleichrichten verdoppelt die Frequenz und wächst genau mit dem Pegel mit,
        // es verzerrt also bei keinem Pegel stärker
        let s = two(&mut self.sub, m);
        let h = self.harm_lp.run(two(&mut self.harm_hp, s.abs()));
        // Präsenz vorweg, so zählt sie beim Lautheitsausgleich mit
        let x = self.pres.run(m + h * HARM);
        // drei Bänder; die Mitten sind der Rest, so ergibt die Summe ohne Bearbeitung genau das Signal
        let lo = two(&mut self.lo, x);
        let hi = two(&mut self.hi, x);
        let mid = x - lo - hi;
        let b = [self.comp[0].run(lo), self.comp[1].run(mid), self.comp[2].run(hi)];
        let y = b[0] + b[1] + b[2];
        // gleiche Lautheit wie vorher; gemessen vor dem Absenken, damit das Reden nichts verstellt
        let (ki, ko) = (self.k_in.run(m), self.k_out.run(y));
        const T: f32 = 1.0 / (10.0 * FS);
        self.p_in += (ki * ki - self.p_in) * T;
        self.p_out += (ko * ko - self.p_out) * T;
        if self.p_in > 1e-7 {
            let want = (self.p_in / self.p_out).sqrt().clamp(0.5, 4.0);
            self.gain += (want - self.gain) * T;
        }
        (b[0] * self.duck[0] + b[1] * self.duck[1] + b[2] * self.duck[2]) * self.gain
    }
}

impl Default for MusicTx { fn default() -> Self { Self::new() } }

/// Stereo nach Mono, ohne dass Raum und Breite verloren gehen. Einfaches (L+R)/2 löscht alles, was nur
/// im Unterschied der Kanäle steckt: Hall, breite Flächen, Chorus. Dieser Anteil kommt hier über eine
/// Kette von Allpässen zeitlich verwischt wieder dazu. So fehlt er nicht und kammfiltert auch nicht mit der Mitte.
pub struct Fold { ap: [(Vec<f32>, usize); 3], hp: Biquad }
/// Wie viel vom Seitenanteil dazukommt
const SIDE: f32 = 0.5;
impl Fold {
    pub fn new() -> Self {
        // teilerfremde Längen (4,3 / 6,7 / 9,9 ms), damit nichts mitschwingt
        let ap = [207, 323, 475].map(|n| (vec![0f32; n], 0));
        Self { ap, hp: Biquad::highpass(FS, 150.0) }
    }
    #[inline]
    pub fn run(&mut self, l: f32, r: f32) -> f32 {
        let mut s = self.hp.run((l - r) * 0.5);
        for (b, i) in self.ap.iter_mut() {
            let d = b[*i];
            let w = s + 0.5 * d;
            b[*i] = w;
            *i = (*i + 1) % b.len();
            s = d - 0.5 * w;
        }
        (l + r) * 0.5 + s * SIDE
    }
}
impl Default for Fold { fn default() -> Self { Self::new() } }
