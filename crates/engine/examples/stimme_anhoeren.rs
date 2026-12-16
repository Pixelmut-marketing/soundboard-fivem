//! Schickt eine Aufnahme durch eine Stimme, so wie sie die App spielt (gleiche Kette, Verzögerung entfernt).
//! Aufruf: cargo run --release --example stimme_anhoeren -- krimi|megafon|heli|funk|klar ein.wav aus.wav [verzerrer 0..1]
use engine::{FS, fx::{VoiceChain, VoiceParams}};
use std::path::Path;

fn read_wav(p: &Path) -> Vec<f32> {
    let b = std::fs::read(p).expect("Datei");
    let mut i = 12;
    let mut data = Vec::new();
    while i + 8 <= b.len() {
        let n = u32::from_le_bytes(b[i + 4..i + 8].try_into().unwrap()) as usize;
        if &b[i..i + 4] == b"data" { data = b[i + 8..(i + 8 + n).min(b.len())].chunks_exact(2).map(|f| i16::from_le_bytes([f[0], f[1]]) as f32 / 32768.0).collect(); }
        i += 8 + n + (n & 1);
    }
    data
}
fn write_wav(p: &Path, x: &[f32]) {
    let mut b = Vec::new();
    let n = (x.len() * 2) as u32;
    b.extend(b"RIFF"); b.extend((36 + n).to_le_bytes()); b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes()); b.extend(1u16.to_le_bytes()); b.extend(1u16.to_le_bytes());
    b.extend((FS as u32).to_le_bytes()); b.extend((FS as u32 * 2).to_le_bytes()); b.extend(2u16.to_le_bytes()); b.extend(16u16.to_le_bytes());
    b.extend(b"data"); b.extend(n.to_le_bytes());
    for v in x { b.extend(((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()); }
    std::fs::write(p, b).unwrap();
}
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let mut p = match a[0].as_str() {
        "krimi" => VoiceParams::CRIME, "krimi-digital" => VoiceParams::CRIME_DIGITAL, "krimi-metall" => VoiceParams::CRIME_METAL, "megafon" => VoiceParams::MEGAPHONE, "heli" => VoiceParams::HELI, "funk" => VoiceParams::RADIO, _ => VoiceParams::CLEAN,
    };
    if let Some(d) = a.get(3).and_then(|v| v.parse().ok()) { p.device = d; }
    let x = read_wav(Path::new(&a[1]));
    let mut c = VoiceChain::new();
    c.restart(p);
    let lat = p.latency();
    // Nachklang (Hall, Rotor) eine Sekunde ausklingen lassen
    let mut y: Vec<f32> = x.iter().chain(std::iter::repeat(&0.0).take(lat + 48_000)).enumerate()
        .map(|(i, v)| c.run(*v, i < x.len() + lat)).collect();
    y.drain(..lat);
    write_wav(Path::new(&a[2]), &y);
}
