use engine::{FS, TARGET_LUFS, biquad::Biquad, dynamics::Leveler, fx::{VoiceChain, VoiceParams}, loudness::Loudness};
fn main() {
    let mut f = [Biquad::default(); 2];
    f[0].set_peak(FS, 700.0, 4.0, 24.0); f[1].set_peak(FS, 1200.0, 5.0, 18.0);
    let mut lp = Biquad::lowpass(FS, 1800.0);
    let mut ph = 0.0;
    let x: Vec<f32> = (0..(6.0 * FS) as usize).map(|_| { ph += 130.0 / FS; let x = if ph >= 1.0 { ph -= 1.0; 1.0 } else { 0.0 };
        let y = f[0].run(x); let y = f[1].run(y); lp.run(y) * 0.25 }).collect();
    let d = VoiceParams::DARK;
    for (n, p) in [("dunkler", d), ("ohne Verdichtung", VoiceParams { compress: 0.0, ..d }), ("ohne Brustton", VoiceParams { body: 0.0, ..d }), ("nur Tonhöhe", VoiceParams { pitch: d.pitch, formant: d.formant, ..VoiceParams::CLEAN })] {
        let mut lev = Leveler::new(TARGET_LUFS);
        let mut c = VoiceChain::new(); c.restart(p);
        let y: Vec<f32> = x.iter().map(|v| { let v = lev.run(*v, true); c.run(v, true) }).collect();
        for (a, b) in [(2, 3), (4, 6)] { let mut l = Loudness::new(); for v in &y[a * 48_000..b * 48_000] { l.push(*v, *v) } print!("{n:18} {a}-{b}s {:6.1}  ", l.integrated()); }
        println!();
    }
}
