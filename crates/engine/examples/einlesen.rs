//! Prüft das Einlesen: Dauer und Grundton je Kanal. Aufruf: einlesen datei...
use engine::decode;
fn freq(x: &[f32]) -> f32 {
    // Nulldurchgänge zählen
    let z = x.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
    z as f32 / (x.len() as f32 / 48_000.0)
}
fn main() {
    for a in std::env::args().skip(1) {
        let dst = std::env::temp_dir().join("einlesen.sbc");
        match decode::import(std::path::Path::new(&a), &dst) {
            Ok(i) => {
                let b = std::fs::read(&dst).unwrap();
                let s: Vec<f32> = b[decode::HEADER as usize..].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
                let mid = s.len() / 4..s.len() / 2;
                let (l, r): (Vec<f32>, Vec<f32>) = s[mid].chunks_exact(2).map(|f| (f[0], f[1])).unzip();
                println!("{a}: {:.3} s, links {:.1} Hz, rechts {:.1} Hz, Spitze {:.2}", i.seconds(), freq(&l), freq(&r), i.peak);
            }
            Err(e) => println!("{a}: Fehler {e}"),
        }
    }
}
