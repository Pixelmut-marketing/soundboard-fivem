//! Verbindung zwischen Geräten mit eigenem Takt. Ohne diesen Ausgleich laufen
//! Mikrofon, Kopfhörer und virtuelles Kabel auseinander und es knackt.
use crate::{RATE, resample::Resampler};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::{Arc, atomic::{AtomicU32, AtomicU64, Ordering::Relaxed}};

#[derive(Default)]
pub struct LinkStats {
    pub underruns: AtomicU64, pub overruns: AtomicU64,
    /// Aktuelle Laufzeit durch den Vorrat in Mikrosekunden
    pub delay_us: AtomicU32,
}
impl LinkStats {
    /// Laufzeit in Samples bei 48 kHz
    pub fn delay(&self) -> f32 { self.delay_us.load(Relaxed) as f32 * RATE as f32 / 1e6 }
}

pub struct LinkTx<const CH: usize> { tx: Producer<[f32; CH]>, stats: Arc<LinkStats> }
impl<const CH: usize> LinkTx<CH> {
    #[inline]
    pub fn push(&mut self, f: [f32; CH]) {
        if self.tx.push(f).is_err() { self.stats.overruns.fetch_add(1, Relaxed); }
    }
}

pub struct LinkRx<const CH: usize> {
    rx: Consumer<[f32; CH]>, rs: Resampler<CH>, base: f64, rate_in: f64, target: f64, max_target: f64, fill: f64, integ: f64, corr: f64,
    /// Größte Lieferung am Stück und Füllstand nach dem letzten Lesen
    burst: f64, left: f64,
    primed: bool, gain: f32, pub stats: Arc<LinkStats>,
}

/// `rate_in` Rate der schreibenden, `rate_out` der lesenden Seite, `target_ms` Vorrat.
pub fn link<const CH: usize>(rate_in: u32, rate_out: u32, target_ms: f64) -> (LinkTx<CH>, LinkRx<CH>) {
    let (tx, rx) = RingBuffer::new((rate_in as usize).max(16_384));
    let stats = Arc::new(LinkStats::default());
    let base = rate_in as f64 / rate_out as f64;
    (LinkTx { tx, stats: stats.clone() },
     LinkRx { rx, rs: Resampler::new(24, base), base, rate_in: rate_in as f64, target: target_ms * rate_in as f64 / 1000.0, max_target: 0.25 * rate_in as f64, fill: 0.0, integ: 0.0, corr: 0.0,
              burst: 0.0, left: 0.0, primed: false, gain: 0.0, stats })
}

impl<const CH: usize> LinkRx<CH> {
    /// Verzögerung in Millisekunden (Zielvorrat plus Filter).
    pub fn latency_ms(&self) -> f64 { (self.target + self.rs.delay()) / self.rate_in * 1000.0 }
    /// Vorrat, der auch bei Geräten reicht, die in großen Happen liefern oder abholen.
    fn want(&self, n: usize) -> f64 { self.target.max(self.burst * 0.6 + n as f64 * self.base + 96.0).min(self.max_target.max(self.target)) }
    pub fn read(&mut self, out: &mut [[f32; CH]]) {
        let avail = self.rx.slots() as f64;
        // Was seit dem letzten Lesen ankam: so groß liefert das andere Gerät
        let came = avail - self.left;
        if came > self.burst { self.burst = came } else { self.burst -= self.burst * 2e-5 * out.len() as f64 / 48.0 }
        let target = self.want(out.len());
        self.stats.delay_us.store(((target + self.rs.delay()) / self.rate_in * 1e6) as u32, Relaxed);
        if !self.primed {
            self.left = avail;
            if avail < target { out.fill([0.0; CH]); return; }
            // Überschuss verwerfen, damit die Verzögerung stimmt
            while self.rx.slots() as f64 > target { let _ = self.rx.pop(); }
            self.primed = true;
            self.fill = target;
            self.gain = 0.0;
        }
        let avail = self.rx.slots() as f64;
        if avail > target * 2.0 + self.burst + out.len() as f64 * self.base * 2.0 {
            // Nach einem Aussetzer des Systems: zurück auf Zielvorrat
            while self.rx.slots() as f64 > target { let _ = self.rx.pop(); }
            self.stats.overruns.fetch_add(1, Relaxed);
            self.gain = 0.0;
            self.fill = target;
        }
        // PI-Regler auf den geglätteten Füllstand
        let avail = self.rx.slots() as f64;
        self.fill += (avail - self.fill) * 0.02;
        let e = (self.fill - target) / target;
        let dt = out.len() as f64 / RATE as f64;
        self.integ = (self.integ + e * dt * 0.0004).clamp(-0.002, 0.002);
        let want = (e * 0.002 + self.integ).clamp(-0.004, 0.004);
        self.corr += (want - self.corr) * 0.1;
        let ratio = self.base * (1.0 + self.corr);
        let rx = &mut self.rx;
        let mut n = 0;
        for o in out.iter_mut() {
            match self.rs.next(ratio, || rx.pop().ok()) {
                Some(f) => {
                    self.gain = (self.gain + 1.0 / 240.0).min(1.0);
                    *o = f.map(|v| v * self.gain);
                    n += 1;
                }
                None => break,
            }
        }
        self.left = self.rx.slots() as f64;
        if n < out.len() {
            out[n..].fill([0.0; CH]);
            self.stats.underruns.fetch_add(1, Relaxed);
            self.primed = false;
            // Reicht der Vorrat trotzdem nicht: größer werden statt ständig abzureißen
            self.target = (self.target * 1.5).min(self.max_target);
        }
    }
}
