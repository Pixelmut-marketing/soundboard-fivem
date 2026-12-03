//! Sparsamer Hall (Schroeder/Moorer), mono.
struct Line { buf: Vec<f32>, i: usize, lp: f32 }
impl Line {
    fn new(n: usize) -> Self { Self { buf: vec![0.0; n], i: 0, lp: 0.0 } }
    fn step(&mut self) { self.i += 1; if self.i == self.buf.len() { self.i = 0 } }
    fn comb(&mut self, x: f32, fb: f32) -> f32 {
        let y = self.buf[self.i];
        self.lp = y * 0.75 + self.lp * 0.25;
        self.buf[self.i] = x + self.lp * fb;
        self.step();
        y
    }
    fn allpass(&mut self, x: f32) -> f32 {
        let d = self.buf[self.i];
        self.buf[self.i] = x + d * 0.5;
        self.step();
        d - x
    }
    fn clear(&mut self) { self.buf.fill(0.0); self.lp = 0.0 }
}
pub struct Reverb { combs: [Line; 8], aps: [Line; 4], pre: Line }
impl Reverb {
    pub fn new() -> Self {
        // Freeverb-Längen, von 44,1 auf 48 kHz umgerechnet
        let c = [1215, 1293, 1390, 1476, 1548, 1623, 1695, 1760];
        let a = [605, 480, 371, 245];
        Self { combs: c.map(Line::new), aps: a.map(Line::new), pre: Line::new(720) }
    }
    pub fn clear(&mut self) {
        self.combs.iter_mut().chain(self.aps.iter_mut()).for_each(Line::clear);
        self.pre.clear();
    }
    /// Liefert nur den Hallanteil. `size` 0..1
    #[inline]
    pub fn run(&mut self, x: f32, size: f32) -> f32 {
        let p = self.pre.buf[self.pre.i];
        self.pre.buf[self.pre.i] = x;
        self.pre.step();
        let fb = 0.70 + 0.24 * size;
        let mut y = 0.0;
        for c in &mut self.combs { y += c.comb(p * 0.06, fb); }
        for a in &mut self.aps { y = a.allpass(y); }
        y
    }
}
