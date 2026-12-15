//! Störgeräusche entfernen. RNNoise (über nnnoiseless) dämpft alles, was keine Stimme ist,
//! und meldet je 10 ms, wie sicher dort gesprochen wird. Ohne Sprache bleibt das Mikrofon ganz zu,
//! so kommen Mausklicks, Stöße gegen den Tisch und Tastatur gar nicht erst durch.
//! Die Entscheidung schaut 30 ms voraus: ein kurzer Knall öffnet nicht, ein Wortanfang geht nicht verloren.
use nnnoiseless::DenoiseState;

pub const FRAME: usize = DenoiseState::FRAME_SIZE;
/// Blöcke Vorausschau für die Entscheidung
const AHEAD: usize = 3;
const Q: usize = AHEAD + 1;
/// Laufzeit in Samples: Block sammeln, Überlappung im Filter, Vorausschau (50 ms).
pub const LATENCY: usize = FRAME * (2 + AHEAD);
const SCALE: f32 = 32768.0;
/// Haltezeit in Blöcken: Pausen zwischen Wörtern bleiben offen (350 ms)
const HOLD: u32 = 35;

pub struct Denoiser {
    st: Box<DenoiseState<'static>>,
    inb: Box<[f32; FRAME]>, tmp: Box<[f32; FRAME]>, pos: usize,
    /// Fertige Blöcke, der älteste wird gerade gespielt
    outq: Box<[[f32; FRAME]; Q]>, vads: [f32; Q], head: usize,
    hold: u32, open: bool, gain: f32, warm: bool,
    pub vad: f32,
}

impl Denoiser {
    pub fn new() -> Self {
        Self { st: DenoiseState::new(), inb: Box::new([0.0; FRAME]), tmp: Box::new([0.0; FRAME]), pos: 0,
               outq: Box::new([[0.0; FRAME]; Q]), vads: [0.0; Q], head: 0, hold: 0, open: false, gain: 0.0, warm: false, vad: 0.0 }
    }
    pub fn is_open(&self) -> bool { self.open }

    fn frame(&mut self) {
        let p = self.st.process_frame(&mut self.tmp[..], &self.inb[..]);
        // Der erste Block enthält Einschwingreste
        let p = if self.warm { p } else { self.warm = true; self.tmp.fill(0.0); 0.0 };
        self.vad = p;
        self.outq[self.head].copy_from_slice(&self.tmp[..]);
        self.vads[self.head] = p;
        self.head = (self.head + 1) % Q;
        // Jetzt ist outq[head] der nächste Block, die folgenden sind seine Zukunft
        let v = |k: usize| self.vads[(self.head + k) % Q];
        let mean = (0..Q).map(v).sum::<f32>() / Q as f32;
        let pair = (0..AHEAD).any(|k| v(k) >= 0.85 && v(k + 1) >= 0.85);
        if mean >= 0.7 || pair || (self.open && v(0) >= 0.5) { self.open = true; self.hold = HOLD; }
        else if self.hold > 0 { self.hold -= 1 }
        else { self.open = false }
    }

    /// Ein Sample rein, entrauschtes Sample raus, ohne Sprache stumm. 50 ms Laufzeit.
    #[inline]
    pub fn run(&mut self, x: f32) -> f32 {
        self.inb[self.pos] = (x * SCALE).clamp(-SCALE, SCALE - 1.0);
        let y = self.outq[self.head][self.pos] / SCALE;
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
