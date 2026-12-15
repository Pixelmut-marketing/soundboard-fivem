//! Störgeräusche entfernen. RNNoise (über nnnoiseless) dämpft alles, was keine Stimme ist,
//! und meldet je 10 ms, wie sicher dort gesprochen wird. Ohne Sprache bleibt das Mikrofon ganz zu,
//! so kommen Mausklicks, Stöße gegen den Tisch und Tastatur gar nicht erst durch.
//!
//! Keine zusätzliche Wartezeit: Die Laufzeit (20 ms) ist das, was RNNoise selbst braucht (10 ms Block
//! sammeln, 10 ms Überlappung). Weil die Sprachmeldung für den nächsten Block dabei schon vorliegt,
//! entscheidet das Tor trotzdem mit einem Blick 10 ms voraus.
use nnnoiseless::DenoiseState;

pub const FRAME: usize = DenoiseState::FRAME_SIZE;
/// Laufzeit in Samples: Block sammeln und Überlappung im Filter (20 ms).
pub const LATENCY: usize = 2 * FRAME;
const SCALE: f32 = 32768.0;
/// Haltezeit in Blöcken: Pausen zwischen Wörtern bleiben offen (350 ms)
const HOLD: u32 = 35;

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
}

impl Denoiser {
    pub fn new() -> Self {
        Self { st: DenoiseState::new(), inb: Box::new([0.0; FRAME]), out: Box::new([0.0; FRAME]), pos: 0,
               last: 0.0, hold: 0, open: false, gain: 0.0, warm: false, vad: 0.0 }
    }
    pub fn is_open(&self) -> bool { self.open }

    fn frame(&mut self) {
        let p = self.st.process_frame(&mut self.out[..], &self.inb[..]);
        // Der erste Block enthält Einschwingreste
        let p = if self.warm { p } else { self.warm = true; self.out.fill(0.0); 0.0 };
        self.vad = p;
        // Der eben fertige Block gehört zum vorigen Eingangsblock; `p` umfasst ihn und den folgenden,
        // `last` ihn und den davor. Zwei sichere Meldungen öffnen, ein einzelner Knall nicht.
        let (a, b) = (self.last, p);
        let sure = a.min(b) >= 0.5 && a.max(b) >= 0.85;
        if sure || b >= 0.95 || (self.open && b >= 0.5) { self.open = true; self.hold = HOLD; }
        else if self.hold > 0 { self.hold -= 1 }
        else { self.open = false }
        self.last = p;
    }

    /// Ein Sample rein, entrauschtes Sample raus, ohne Sprache stumm. 20 ms Laufzeit.
    #[inline]
    pub fn run(&mut self, x: f32) -> f32 {
        self.inb[self.pos] = (x * SCALE).clamp(-SCALE, SCALE - 1.0);
        let y = self.out[self.pos] / SCALE;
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
