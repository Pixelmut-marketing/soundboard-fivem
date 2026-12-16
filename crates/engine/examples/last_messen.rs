//! Rechenlast des Mischers in typischen Lagen: still, Sprechen, Sprechen mit Musik, je mit echten Einstellungen.
use engine::{FS, biquad::Biquad, decode, fx::VoiceParams, mixer::*, stream::Streamer};
use std::time::Instant;

fn vowel(f0: f32, secs: f32) -> Vec<f32> {
    let mut f = [Biquad::default(); 2];
    f[0].set_peak(FS, 700.0, 4.0, 24.0); f[1].set_peak(FS, 1200.0, 5.0, 18.0);
    let mut lp = Biquad::lowpass(FS, 1800.0);
    let mut ph = 0.0;
    (0..(secs * FS) as usize).enumerate().map(|(i, _)| { ph += f0 / FS; let x = if ph >= 1.0 { ph -= 1.0; 1.0 } else { 0.0 };
        let syl = if (i as f32 / FS) % 2.0 > 1.4 { 0.0 } else { 1.0 };
        let y = f[0].run(x); let y = f[1].run(y); lp.run(y) * 0.25 * syl }).collect()
}

fn main() {
    let secs = 20.0;
    let talk = vowel(130.0, secs);
    let still = vec![0.0f32; talk.len()];
    let dir = std::env::temp_dir().join("lastmess");
    std::fs::create_dir_all(&dir).unwrap();
    let wav = dir.join("m.wav");
    let d: Vec<f32> = (0..(48_000.0 * (secs + 2.0)) as usize).map(|i| { let t = i as f32 / 48_000.0; 0.2 * ((t * 220.0 * 6.283).sin() + (t * 331.0 * 6.283).sin() * 0.5) }).collect();
    decode::write_wav(&wav, &d).unwrap();
    let sbc = dir.join("m.sbc");
    decode::import(&wav, &sbc).unwrap();
    let st = Streamer::start();
    let only = std::env::args().nth(1);
    for (name, mic, music, set) in [
        ("still, alles an", &still, false, Settings { duck_db: -1.0, ..Default::default() }),
        ("sprechen", &talk, false, Settings { duck_db: -1.0, ..Default::default() }),
        ("sprechen + Musik", &talk, true, Settings { duck_db: -1.0, ..Default::default() }),
        ("still + Musik", &still, true, Settings { duck_db: -1.0, ..Default::default() }),
        ("sprechen, Echo aus", &talk, false, Settings { duck_db: -1.0, echo: false, ..Default::default() }),
        ("sprechen, Filter aus", &talk, false, Settings { duck_db: -1.0, gate: false, ..Default::default() }),
    ] {
        if only.as_deref().is_some_and(|o| !name.contains(o)) { continue }
        for preset in [("klar", VoiceParams::CLEAN), ("krimi", VoiceParams::CRIME)] {
            let (mut m, mut h) = mixer();
            let _ = h.cmd.push(Cmd::Settings(set));
            let _ = h.cmd.push(Cmd::Preset(preset.1));
            if music { let _ = h.cmd.push(Cmd::PlayMusic(st.open(1, &sbc, Some(decode::read_head(&sbc, 48_000 * 22).unwrap().into()), 0, 1.0, 0.0).unwrap())); std::thread::sleep(std::time::Duration::from_millis(100)); }
            let mut spent = 0.0;
            for c in mic.chunks_exact(240) {
                let (mut o, mut mo) = ([0f32; 240], [[0f32; 2]; 240]);
                let t = Instant::now();
                m.render(c, &mut o, &mut mo);
                spent += t.elapsed().as_secs_f64();
            }
            println!("{name:22} {:6}: {:.2} % eines Kerns", preset.0, spent / secs as f64 * 100.0);
        }
    }
}

