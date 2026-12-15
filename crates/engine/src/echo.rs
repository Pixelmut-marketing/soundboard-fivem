//! Echo-Entfernung: rechnet aus dem Mikrofon heraus, was aus dem eigenen Kopfhörer zurückläuft
//! (Musik, Sounds, beim Mithören auch die eigene Stimme). Unabhängig vom Headset, weil das
//! Soundboard genau weiß, was es in den Kopfhörer schickt.
//!
//! Ohne jede Wartezeit für die Stimme: Ein Echo braucht vom Kopfhörer bis zurück ins Mikrofon immer
//! länger als einen Block (5 ms). Die Schätzung steht deshalb schon fest, bevor das Mikrofon den
//! Block liefert, und wird Wert für Wert sofort abgezogen.
//!
//! Verfahren: adaptiver Filter im Frequenzbereich (Overlap-Save, in Teilstücke zerlegt), normiert wie
//! NLMS, für linkes und rechtes Ohr getrennt. Zwei Filter nach dem Vorbild von Speex: Der
//! Hintergrundfilter lernt ständig, der Vordergrundfilter erzeugt den Ausgang und übernimmt nur
//! nachweislich bessere Stände. Spricht man selbst, lernt der Hintergrund kaum, der Ausgang bleibt sauber.
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex, num_complex::Complex32 as C};
use std::sync::Arc;

/// Blocklänge
pub const N: usize = 256;
const M: usize = 2 * N;
const K: usize = N + 1;
/// Teilstücke: 24 × 256 Werte = 128 ms Echoweg, gerechnet ab dem bekannten Umweg durch Puffer und Geräte
pub const P: usize = 24;
const CH: usize = 2;
/// Lernrate des Hintergrundfilters
const MU: f32 = 0.6;
/// Untergrenze der Normierung, entspricht leisem Rauschen bei -60 dBFS
const FLOOR: f32 = 0.025;
/// Blöcke je Abschnitt der Kopplungsmessung (340 ms) und Zahl der Abschnitte (2,7 s)
const CWIN: u32 = 64;
const CN: usize = 8;
/// Glättung der Spektren für die Rest-Echo-Schätzung (ein Block im Verhältnis zur Sekunde)
const SPEC: f32 = N as f32 / 48_000.0;
const BETA0: f32 = 2.0 * SPEC;
const BETA_MAX: f32 = BETA0 / 4.0;
/// Besser als rund 33 dB wird es ohnehin nicht
const MIN_LEAK: f32 = 0.005;
/// Höchster vorab ausgeglichener Umweg (0,68 s)
const BULK: usize = 1 << 15;
/// So viel weniger als der bekannte Umweg wird ausgeglichen, damit das Echo sicher hinter dem ersten Block liegt
/// Kennung des gespeicherten Stands; ändert sich, wenn sich Aufbau oder Größen ändern
const STATE: u32 = 1;
const MARGIN: usize = 2 * N;

pub struct Echo {
    fwd: Arc<dyn RealToComplex<f32>>,
    inv: Arc<dyn ComplexToReal<f32>>,
    scratch: Vec<C>,
    /// Spektren der letzten P Referenzblöcke je Kanal, Ring mit `head` als neuestem: [(slot·CH + c)·K + k]
    xs: Vec<C>,
    head: usize,
    xpow: Vec<f32>,
    /// Filter [(p·CH + c)·K + k]
    wf: Vec<C>,
    wb: Vec<C>,
    prev: Vec<f32>,
    refb: Vec<f32>,
    mic: Vec<f32>,
    /// Echoschätzung für den laufenden Block (Vorder- und Hintergrund)
    yf: Vec<f32>,
    yb: Vec<f32>,
    pos: usize,
    t: Vec<f32>,
    sa: Vec<C>,
    sz: Vec<C>,
    /// Geglättete Energien: Fehler vorn, Fehler hinten, Mikrofon, Referenz
    sf: f32,
    sb: f32,
    sm: f32,
    sr: f32,
    /// Statistik für den Wechsel Hintergrund → Vordergrund (wie Speex)
    davg1: f32,
    davg2: f32,
    dvar1: f32,
    dvar2: f32,
    /// Vordergrund vor dem Wechsel, für eine weiche Überblendung
    yold: Vec<f32>,
    worse: u32,
    /// Kleinste Kopplung Kopfhörer → Mikrofon (Energie) je Abschnitt: reines Echo ohne eigene Stimme
    cmin: [f32; CN],
    ci: usize,
    cn: u32,
    /// Blöcke mit Kopfhörerton am Stück
    active: usize,
    /// Rest-Echo-Schätzung nach Valin: geglättete Spektren und Regression Fehler ~ Echoschätzung
    eh: Vec<f32>,
    yh: Vec<f32>,
    rf: Vec<f32>,
    pey: f32,
    pyy: f32,
    leak: f32,
    adapted: bool,
    sum_adapt: f32,
    /// Blöcke seit dem letzten hörbaren Kopfhörersignal
    idle: usize,
    cpart: usize,
    line: Vec<[f32; CH]>,
    lw: usize,
    bulk: usize,
    /// Lernbremse, solange man selbst spricht (vom Störfilter gemeldet): 1 = frei lernen
    pub talk: f32,
    /// Wie stark zuletzt entfernt wurde (Mikrofon- zu Restenergie, nur zur Anzeige und für Tests)
    pub removed: f32,
}

impl Echo {
    pub fn new() -> Self {
        let mut pl = RealFftPlanner::<f32>::new();
        let (fwd, inv) = (pl.plan_fft_forward(M), pl.plan_fft_inverse(M));
        let scratch = vec![C::default(); fwd.get_scratch_len().max(inv.get_scratch_len())];
        Self {
            fwd, inv, scratch,
            xs: vec![C::default(); P * CH * K], head: 0, xpow: vec![0.0; K],
            wf: vec![C::default(); P * CH * K], wb: vec![C::default(); P * CH * K],
            prev: vec![0.0; CH * N], refb: vec![0.0; CH * N], mic: vec![0.0; N], yf: vec![0.0; N], yb: vec![0.0; N], pos: 0,
            t: vec![0.0; M], sa: vec![C::default(); K], sz: vec![C::default(); K],
            sf: 0.0, sb: 0.0, sm: 0.0, sr: 0.0, davg1: 0.0, davg2: 0.0, dvar1: 0.0, dvar2: 0.0, yold: vec![0.0; N], worse: 0, cmin: [1e-3; CN], ci: 0, cn: 0, active: 0, eh: vec![0.0; K], yh: vec![0.0; K], rf: vec![0.0; K], pey: 0.0, pyy: 0.0, leak: 1.0, adapted: false, sum_adapt: 0.0, idle: usize::MAX / 2, cpart: 0,
            line: vec![[0.0; CH]; BULK], lw: 0, bulk: 0, talk: 1.0, removed: 0.0,
        }
    }

    /// Alles vergessen, z. B. nach einem Gerätewechsel.
    pub fn reset(&mut self) {
        self.wf.fill(C::default());
        self.wb.fill(C::default());
        self.forget_history();
        (self.sf, self.sb, self.sm, self.sr, self.worse, self.idle) = (0.0, 0.0, 0.0, 0.0, 0, usize::MAX / 2);
        (self.davg1, self.davg2, self.dvar1, self.dvar2) = (0.0, 0.0, 0.0, 0.0);
        (self.cmin, self.ci, self.cn, self.active) = ([1e-3; CN], 0, 0, 0);
        self.eh.fill(0.0);
        self.yh.fill(0.0);
        (self.pey, self.pyy, self.leak, self.adapted, self.sum_adapt) = (0.0, 0.0, 1.0, false, 0.0);
    }
    /// Gelernter Stand zum Aufheben bis zum nächsten Start: Echoweg und Kopplung, keine Signale.
    /// None, solange noch nichts sicher gelernt ist.
    pub fn save(&self) -> Option<Vec<f32>> {
        if !self.adapted || self.wf.iter().all(|c| c.norm_sqr() == 0.0) { return None }
        let mut v = Vec::with_capacity(2 + 2 * self.wf.len());
        v.extend([STATE as f32, self.leak]);
        for c in &self.wf { v.extend([c.re, c.im]) }
        Some(v)
    }
    /// Gespeicherten Stand übernehmen, damit schon das erste Lied nach dem Start ohne Echo ankommt.
    /// Passt er nicht mehr (anderes Headset, anders aufgesetzt), lernt der zweite Filter neu und
    /// die Schutzregel verwirft den alten nach einer Viertelsekunde.
    pub fn load(&mut self, v: &[f32]) -> bool {
        if v.len() != 2 + 2 * self.wf.len() || v[0] != STATE as f32 || v.iter().any(|x| !x.is_finite()) { return false }
        self.reset();
        self.leak = v[1].clamp(MIN_LEAK, 1.0);
        for (c, p) in self.wf.iter_mut().zip(v[2..].chunks_exact(2)) { *c = C::new(p[0], p[1]) }
        self.wb.copy_from_slice(&self.wf);
        (self.adapted, self.sum_adapt) = (true, P as f32 + 1.0);
        true
    }

    fn forget_history(&mut self) {
        self.xs.fill(C::default());
        self.xpow.fill(0.0);
        self.prev.fill(0.0);
        self.yf.fill(0.0);
        self.yb.fill(0.0);
    }

    /// Bekannter Umweg vom Kopfhörersignal bis zurück zum Mikrofon (Puffer und Geräte) in Samples.
    /// Wird vorab ausgeglichen, damit der Filter nur noch den unbekannten Rest lernen muss.
    /// Wachsen die Puffer, wächst das Echo um genau so viel: das Gelernte bleibt dann gültig.
    pub fn set_known_delay(&mut self, samples: usize) {
        let new = samples.saturating_sub(MARGIN).min(BULK - 2 * N);
        // erst ab 2 ms Unterschied, damit Messschwankungen nichts verstellen
        if new.abs_diff(self.bulk) > 96 { self.bulk = new }
    }
    pub fn known_delay(&self) -> usize { self.bulk }

    /// Ein Mikrofonwert hinein, sofort der bereinigte Wert heraus.
    /// Danach mit `reference` übergeben, was im selben Augenblick an den Kopfhörer geht.
    #[inline]
    pub fn run(&mut self, mic: f32) -> f32 {
        self.mic[self.pos] = mic;
        mic - self.yf[self.pos]
    }
    #[inline]
    pub fn reference(&mut self, r: [f32; CH]) {
        self.line[self.lw] = r;
        let d = self.line[(self.lw + BULK - self.bulk) & (BULK - 1)];
        self.lw = (self.lw + 1) & (BULK - 1);
        for c in 0..CH { self.refb[c * N + self.pos] = d[c] }
        self.pos += 1;
        if self.pos == N { self.pos = 0; self.block(); }
    }

    /// Zeitsignal der letzten N Werte aus `sa` (zerstört `sa`)
    fn tail(&mut self, into_f: bool) {
        self.sa[0].im = 0.0;
        self.sa[K - 1].im = 0.0;
        let _ = self.inv.process_with_scratch(&mut self.sa, &mut self.t, &mut self.scratch);
        let scale = 1.0 / M as f32;
        let dst = if into_f { &mut self.yf } else { &mut self.yb };
        for (d, v) in dst.iter_mut().zip(&self.t[N..]) { *d = v * scale }
    }
    /// Echoschätzung eines Filters für den nächsten Block nach `sa`
    fn estimate(&mut self, fore: bool) {
        self.sa.fill(C::default());
        let w = if fore { &self.wf } else { &self.wb };
        for p in 0..P {
            let slot = (self.head + P - p) % P;
            for c in 0..CH {
                let x = &self.xs[(slot * CH + c) * K..][..K];
                let w = &w[(p * CH + c) * K..][..K];
                for ((a, w), x) in self.sa.iter_mut().zip(w).zip(x) { *a += w * x }
            }
        }
    }

    fn block(&mut self) {
        let e2 = |x: &[f32]| x.iter().map(|v| v * v).sum::<f32>();
        let pr = e2(&self.refb) / CH as f32;
        self.idle = if pr > 1e-9 * N as f32 { 0 } else { self.idle.saturating_add(1) };
        self.active = if self.idle == 0 { self.active.saturating_add(1) } else { 0 };
        if self.idle > P + 2 {
            // Kein Kopfhörerton im Filterfenster: nichts abzuziehen. Die Filter bleiben gelernt.
            if self.idle == P + 3 { self.forget_history() }
            self.removed = 0.0;
            return;
        }

        // Fehler beider Filter für den eben abgeschlossenen Block
        let (mut pf, mut pb, mut py, mut dbf, mut sey) = (0f32, 0f32, 0f32, 0f32, 0f32);
        let pm = e2(&self.mic);
        for i in 0..N {
            let (f, b) = (self.mic[i] - self.yf[i], self.mic[i] - self.yb[i]);
            pf += f * f;
            pb += b * b;
            py += self.yb[i] * self.yb[i];
            sey += b * self.yb[i];
            dbf += (f - b) * (f - b);
            self.t[i] = 0.0;
            self.t[N + i] = b;
        }
        self.sm = 0.8 * self.sm + 0.2 * pm;
        self.sr = 0.9 * self.sr + 0.1 * pr;

        // Spektren von Fehler (E) und Echoschätzung (Y) des Hintergrunds
        let _ = self.fwd.process_with_scratch(&mut self.t, &mut self.sa, &mut self.scratch);
        self.t[..N].fill(0.0);
        self.t[N..].copy_from_slice(&self.yb);
        let _ = self.fwd.process_with_scratch(&mut self.t, &mut self.sz, &mut self.scratch);

        // Wie viel vom Fehler ist noch Echo? Schwankt die Fehlerleistung mit der Echoschätzung, steckt
        // Echo darin; schwankt sie unabhängig davon, spricht man selbst. (Valin 2007, wie in Speex)
        let (mut pey, mut pyy) = (0f32, 0f32);
        for k in 0..K {
            let (rf, yf) = (self.sa[k].norm_sqr(), self.sz[k].norm_sqr());
            self.rf[k] = rf;
            let (de, dy) = (rf - self.eh[k], yf - self.yh[k]);
            pey += de * dy;
            pyy += dy * dy;
            self.eh[k] += SPEC * (rf - self.eh[k]);
            self.yh[k] += SPEC * (yf - self.yh[k]);
            self.sz[k].re = yf;
        }
        let pyy = pyy.sqrt();
        let pey = pey / (pyy + 1e-20);
        let alpha = (BETA0 * py).min(BETA_MAX * pb) / (pb + 1e-20);
        self.pey = (1.0 - alpha) * self.pey + alpha * pey;
        self.pyy = ((1.0 - alpha) * self.pyy + alpha * pyy).max(1e-12);
        self.pey = self.pey.clamp(MIN_LEAK * self.pyy, self.pyy);
        self.leak = self.pey / self.pyy;
        // Anteil Rest-Echo am Fehler, nach unten begrenzt durch die direkte Ähnlichkeit von Fehler und Schätzung
        let rer = ((1e-4 * pr + 3.0 * self.leak * py) / (pb + 1e-20)).max(sey * sey / (pb * py + 1e-20)).min(0.5);

        // Kopplung messen: das Minimum über die letzten Sekunden ist reines Echo, ohne die eigene Stimme.
        // Erst messen, wenn der Ton den ganzen Filterweg durchlaufen hat, sonst fehlt das Echo noch.
        if self.sr > 1e-6 * N as f32 && self.active > P {
            let c = pm / self.sr;
            if self.cn == 0 { self.cmin[self.ci] = c } else { self.cmin[self.ci] = self.cmin[self.ci].min(c) }
            self.cn += 1;
            if self.cn >= CWIN { self.cn = 0; self.ci = (self.ci + 1) % CN; }
        }
        let coupling = self.cmin.iter().fold(f32::MAX, |a, &b| a.min(b));

        // Lernschritt je Frequenz: so groß wie der Anteil Rest-Echo am Fehler. Spricht man selbst, ist er klein.
        let talk = self.talk.clamp(0.0, 1.0);
        if !self.adapted {
            // Anfangs ohne Rest-Echo-Schätzung: voller Schritt, außer der Fehler ist viel lauter als zu erwartendes Echo
            let rate = ((3.0 * coupling * self.sr) / (pb + 1e-10)).clamp(0.02, 1.0);
            let g = MU * rate * talk;
            for (s, p) in self.sa.iter_mut().zip(&self.xpow) { *s *= g / (p + FLOOR) }
            self.sum_adapt += rate * talk * 0.5;
            if self.sum_adapt > P as f32 { self.adapted = true }
        } else {
            for k in 0..K {
                let e = self.rf[k] + 1e-9;
                let r = (self.leak * self.sz[k].re).min(0.5 * e);
                let r = 0.7 * r + 0.3 * rer * e;
                self.sa[k] *= 2.0 * MU * talk * r / e / (self.xpow[k] + FLOOR);
            }
        }
        for p in 0..P {
            let slot = (self.head + P - p) % P;
            for c in 0..CH {
                let x = &self.xs[(slot * CH + c) * K..][..K];
                let w = &mut self.wb[(p * CH + c) * K..][..K];
                for ((w, x), g) in w.iter_mut().zip(x).zip(&self.sa) { *w += x.conj() * g }
            }
        }
        // Je Block ein Teilstück auf seine echte Länge beschränken (sonst wandert Energie zyklisch herum)
        let cp = self.cpart;
        self.cpart = (cp + 1) % P;
        for c in 0..CH {
            let o = (cp * CH + c) * K;
            self.sz.copy_from_slice(&self.wb[o..o + K]);
            self.sz[0].im = 0.0;
            self.sz[K - 1].im = 0.0;
            let _ = self.inv.process_with_scratch(&mut self.sz, &mut self.t, &mut self.scratch);
            let scale = 1.0 / M as f32;
            for v in &mut self.t[..N] { *v *= scale }
            self.t[N..].fill(0.0);
            let _ = self.fwd.process_with_scratch(&mut self.t, &mut self.sz, &mut self.scratch);
            self.wb[o..o + K].copy_from_slice(&self.sz);
        }

        // Welcher Filter ist besser? Nur statistisch gesichert bessere Stände übernehmen (Verfahren aus Speex):
        // die Verbesserung muss groß sein im Verhältnis dazu, wie verschieden beide Filter gerade rechnen.
        self.sf = 0.8 * self.sf + 0.2 * pf;
        self.sb = 0.8 * self.sb + 0.2 * pb;
        let d = pf - pb;
        self.davg1 = 0.6 * self.davg1 + 0.4 * d;
        self.davg2 = 0.85 * self.davg2 + 0.15 * d;
        self.dvar1 = 0.36 * self.dvar1 + 0.16 * pf * dbf;
        self.dvar2 = 0.7225 * self.dvar2 + 0.0225 * pf * dbf;
        let update = d * d.abs() > pf * dbf || self.davg1 * self.davg1.abs() > 0.5 * self.dvar1 || self.davg2 * self.davg2.abs() > 0.25 * self.dvar2;
        let mut switched = false;
        if update && pb < pm {
            (self.davg1, self.davg2, self.dvar1, self.dvar2) = (0.0, 0.0, 0.0, 0.0);
            switched = true;
            self.sf = self.sb;
        } else if -d * d.abs() > 4.0 * pf * dbf || -self.davg1 * self.davg1.abs() > 4.0 * self.dvar1 || -self.davg2 * self.davg2.abs() > 4.0 * self.dvar2 {
            // Hintergrund hat sich verrannt (meist beim Dazwischensprechen): auf den guten Stand zurück
            self.wb.copy_from_slice(&self.wf);
            self.sb = self.sf;
            (self.davg1, self.davg2, self.dvar1, self.dvar2) = (0.0, 0.0, 0.0, 0.0);
        }
        // Der Vordergrund darf nie dauerhaft lauter machen: dann lieber nichts abziehen
        if self.sf > 2.0 * self.sm + 1e-9 { self.worse += 1 } else { self.worse = 0 }
        if self.worse >= 2 * P as u32 { self.wf.fill(C::default()); self.sf = self.sm; self.worse = 0; }
        self.removed = if pm > 1e-12 { (pm / pf.max(1e-12)).min(1e6) } else { 0.0 };

        // Neues Referenzspektrum aus vorigem und aktuellem Block, ältestes fällt heraus
        self.head = (self.head + 1) % P;
        let h = self.head;
        for c in 0..CH {
            self.t[..N].copy_from_slice(&self.prev[c * N..][..N]);
            self.t[N..].copy_from_slice(&self.refb[c * N..][..N]);
            let _ = self.fwd.process_with_scratch(&mut self.t, &mut self.sa, &mut self.scratch);
            let x = &mut self.xs[(h * CH + c) * K..][..K];
            for ((p, old), new) in self.xpow.iter_mut().zip(x.iter()).zip(&self.sa) { *p = (*p - old.norm_sqr() + new.norm_sqr()).max(0.0) }
            x.copy_from_slice(&self.sa);
        }
        self.prev.copy_from_slice(&self.refb);
        if h == 0 {
            // gelegentlich genau neu summieren, damit sich keine Rundungsfehler sammeln
            self.xpow.fill(0.0);
            for s in self.xs.chunks_exact(K) { for (p, x) in self.xpow.iter_mut().zip(s) { *p += x.norm_sqr() } }
        }

        // Schätzung für den nächsten Block: das neueste Spektrum gehört zum ersten Teilstück
        if switched {
            // alten Vordergrund noch einmal rechnen und über den Block weich überblenden
            self.estimate(true);
            self.tail(true);
            self.yold.copy_from_slice(&self.yf);
            self.wf.copy_from_slice(&self.wb);
        }
        self.estimate(true);
        self.tail(true);
        if switched {
            for (i, (y, o)) in self.yf.iter_mut().zip(&self.yold).enumerate() {
                let w = 0.5 - 0.5 * (std::f32::consts::PI * (i as f32 + 0.5) / N as f32).cos();
                *y = *y * w + *o * (1.0 - w);
            }
        }
        self.estimate(false);
        self.tail(false);
    }
}

impl Default for Echo { fn default() -> Self { Self::new() } }
