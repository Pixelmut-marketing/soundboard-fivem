//! Musik über FiveM: baut aus Loops ein Stück, spricht darüber und schickt das Ganze durch die
//! nachgebaute FiveM-Strecke (pma-voice: Mono, Opus 48 kbit/s; ohne `setvoiceintent music` zusätzlich
//! RNNoise und Tiefenfilter). Schreibt die Fassungen vor dem Codec; den Codec macht afconvert.
//! Aufruf: musik_fivem <loops-ordner> <sprache.wav> <ausgabe-ordner>
use engine::{FS, biquad::Biquad, broadcast::{Fold, MusicTx}, db_to_lin, denoise::Denoiser, dynamics::Limiter, loudness::Loudness};
use std::path::Path;

fn read_wav(p: &Path) -> (Vec<f32>, usize) {
    let b = std::fs::read(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    let mut i = 12;
    let mut ch = 1;
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let n = u32::from_le_bytes(b[i + 4..i + 8].try_into().unwrap()) as usize;
        if id == b"fmt " { ch = u16::from_le_bytes(b[i + 10..i + 12].try_into().unwrap()) as usize }
        if id == b"data" {
            let d = &b[i + 8..(i + 8 + n).min(b.len())];
            return (d.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect(), ch);
        }
        i += 8 + n + (n & 1);
    }
    panic!("kein data-Block")
}
fn write_wav(p: &Path, x: &[f32]) {
    let mut b = Vec::with_capacity(44 + x.len() * 2);
    let n = (x.len() * 2) as u32;
    b.extend_from_slice(b"RIFF"); b.extend_from_slice(&(36 + n).to_le_bytes()); b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes()); b.extend_from_slice(&1u16.to_le_bytes()); b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&48000u32.to_le_bytes()); b.extend_from_slice(&96000u32.to_le_bytes()); b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes()); b.extend_from_slice(b"data"); b.extend_from_slice(&n.to_le_bytes());
    for v in x { b.extend_from_slice(&((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()); }
    std::fs::write(p, b).unwrap();
}
fn stereo(dir: &Path, name: &str) -> Vec<[f32; 2]> {
    let (x, ch) = read_wav(&dir.join(format!("{name}.wav")));
    if ch == 2 { x.chunks_exact(2).map(|c| [c[0], c[1]]).collect() } else { x.iter().map(|v| [*v, *v]).collect() }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (dir, speech, out) = (Path::new(&a[1]), Path::new(&a[2]), Path::new(&a[3]));
    std::fs::create_dir_all(out).unwrap();
    // Stück: 8 Takte à 2,07 s; Beat und Hi-Hat durchgehend, Bass und Gitarre ab Takt 2, Bläser und Stabs im Wechsel
    let bar = 99_311; // 2,069 s
    let len = bar * 10;
    let mut m = vec![[0f32; 2]; len];
    let mut lay = |name: &str, from: usize, to: usize, g: f32| {
        let l = stereo(dir, name);
        for i in from * bar..(to * bar).min(len) { let v = l[(i - from * bar) % l.len()]; m[i][0] += v[0] * g; m[i][1] += v[1] * g; }
    };
    lay("Boogie_Right_Beat_01", 0, 10, 1.0);
    lay("Boogie_Right_Hi-Hat_Topper", 2, 10, 0.7);
    lay("Boogie_Right_Slap_Bass_01", 1, 10, 1.0);
    lay("Boogie_Right_Funk_Guitar_01", 1, 10, 0.8);
    lay("Boogie_Right_Brass_01", 4, 6, 0.8);
    lay("Boogie_Right_Synth_Stabs", 6, 10, 0.7);
    // wie in der App: Musik auf -18 LUFS, Regler -2 dB
    let mut ld = Loudness::new();
    for v in &m { ld.push(v[0], v[1]); }
    let g = db_to_lin(-18.0 - ld.integrated() - 2.0);
    for v in m.iter_mut() { v[0] *= g; v[1] *= g; }
    // Stimme: zwei Sätze mitten hinein, auf -18 LUFS
    let (sp, _) = read_wav(speech);
    let mut ld = Loudness::new();
    for v in &sp[..8 * 48_000] { ld.push(*v, *v); }
    let gs = db_to_lin(-18.0 - ld.integrated());
    let mut voice = vec![0f32; len];
    for (at, from, dur) in [(5 * 48_000, 0, 5 * 48_000), (13 * 48_000, 9 * 48_000, 4 * 48_000)] {
        for i in 0..dur { voice[at + i] = sp[from + i] * gs; }
    }
    // Wann ist das Mikrofon offen? Wie in der App: der Störfilter entscheidet
    let mut dn = Denoiser::new();
    let mut open = vec![false; len];
    let mut v2 = vec![0f32; len];
    for i in 0..len { v2[i] = dn.run(voice[i]); open[i] = dn.is_open(); }

    let mut lim_a = Limiter::<1>::new(-1.5);
    let mut lim_b = Limiter::<1>::new(-1.5);
    let (mut fold, mut tx) = (Fold::new(), MusicTx::new());
    let mut old = vec![0f32; len];
    let mut new = vec![0f32; len];
    let mut only_old = vec![0f32; len];
    let mut only_new = vec![0f32; len];
    let mut tx2 = MusicTx::new();
    let mut fold2 = Fold::new();
    for i in 0..len {
        let mo = (m[i][0] + m[i][1]) * 0.5;
        old[i] = lim_a.run([v2[i] + mo])[0];
        let mn = tx.run(fold.run(m[i][0], m[i][1]), open[i]);
        new[i] = lim_b.run([v2[i] + mn])[0];
        only_old[i] = mo;
        only_new[i] = tx2.run(fold2.run(m[i][0], m[i][1]), open[i]);
    }
    eprintln!("Ausgleich am Ende: {:.1} dB", tx2.makeup_db());
    // FiveM ohne Befehl: Tiefenfilter und RNNoise auf allem
    let fivem_speech = |x: &[f32]| -> Vec<f32> {
        let mut hp = [Biquad::highpass(FS, 80.0), Biquad::highpass(FS, 80.0)];
        let mut st = nnnoiseless::DenoiseState::new();
        let mut y = Vec::with_capacity(x.len());
        let mut buf = [0f32; 480];
        let mut o = [0f32; 480];
        for c in x.chunks(480) {
            for (k, v) in c.iter().enumerate() { let y = hp[0].run(*v); buf[k] = hp[1].run(y) * 32768.0; }
            st.process_frame(&mut o, &buf);
            y.extend(o[..c.len()].iter().map(|v| v / 32768.0));
        }
        y
    };
    write_wav(&out.join("bisher_ohne_befehl.wav"), &fivem_speech(&old));
    write_wav(&out.join("bisher_mit_befehl.wav"), &old);
    write_wav(&out.join("neu_mit_befehl.wav"), &new);
    write_wav(&out.join("neu_ohne_befehl.wav"), &fivem_speech(&new));
    write_wav(&out.join("musik_bisher.wav"), &only_old);
    write_wav(&out.join("musik_neu.wav"), &only_new);
    write_wav(&out.join("stimme.wav"), &v2);
    let talk: Vec<u8> = open.iter().map(|o| *o as u8).collect();
    std::fs::write(out.join("offen.bin"), talk).unwrap();
}
