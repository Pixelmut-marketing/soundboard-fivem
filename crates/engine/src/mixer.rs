//! Der Mischer. Läuft im Takt des virtuellen Kabels, ohne Speicheranforderung und ohne Sperren.
use crate::{FS, RATE, TARGET_LUFS, biquad::Biquad, broadcast::{Fold, MusicTx}, calib::Calibration, db_to_lin, denoise::{self, Denoiser}, echo::Echo,
    dynamics::{LOOKAHEAD, Leveler, Limiter}, fx::{VoiceChain, VoiceParams}, reverb::Reverb, stream::Voice};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::{Arc, atomic::{AtomicBool, AtomicU32, Ordering::Relaxed}};

pub const MAX_BLOCK: usize = 256;
const SLOTS: usize = 24;
const DELAY: usize = 1 << 15; // 0,68 s
const XFADE: f32 = 1.0 / 1440.0; // 30 ms

#[derive(Clone, Copy, Debug)]
pub struct Settings {
    pub mic_db: f32, pub music_db: f32, pub sounds_db: f32, pub monitor_db: f32,
    /// Musik nur im eigenen Kopfhörer lauter oder leiser; was die anderen hören, bleibt gleich
    pub music_me_db: f32,
    pub mic_mute: bool,
    /// Mithören als Spiegel: im Kopfhörer genau der Mix der anderen (die Musik läuft dort voraus, damit Gesang passt)
    pub self_listen: bool,
    /// Echo vom eigenen Kopfhörer aus dem Mikrofon herausrechnen
    pub echo: bool,
    /// Störgeräusche entfernen und ohne Sprache stumm
    pub gate: bool, pub auto_level: bool,
    pub reverb: f32, pub reverb_size: f32,
    /// 0 = aus, sonst Absenkung der Musik beim Sprechen in dB
    pub duck_db: f32,
    /// Korrektur des automatisch ermittelten Wegs Kopfhörer → Mikrofon in Samples (aus der Messung, sonst 0)
    pub sync: f32,
}
impl Default for Settings {
    fn default() -> Self {
        Self { mic_db: 0.0, music_db: -2.0, sounds_db: 0.0, monitor_db: 0.0, music_me_db: 0.0, mic_mute: false, self_listen: false, echo: true,
               gate: true, auto_level: true, reverb: 0.0, reverb_size: 0.5, duck_db: 0.0, sync: 0.0 }
    }
}

pub enum Cmd {
    Settings(Settings),
    /// Preset wechseln (mit Überblendung)
    Preset(VoiceParams),
    /// Regler bewegen
    Tweak(VoiceParams),
    PlaySound(Box<Voice>),
    /// Neues Musikstück, altes wird ausgeblendet
    PlayMusic(Box<Voice>),
    PauseMusic(bool),
    StopMusic,
    StopSound(u32),
    SoundGain(u32, f32),
    StopAll,
    Calibrate(Box<Calibration>),
    /// Nur für den eigenen Kopfhörer
    Preview(Box<Voice>),
    /// Aufnehmen, was die anderen hören
    Record(Box<Recording>),
}

/// Testaufnahme mit vorab reserviertem Speicher.
pub struct Recording { pub data: Vec<f32>, n: usize }
impl Recording {
    pub fn new(seconds: f32) -> Self { Self { data: vec![0.0; (seconds * FS) as usize], n: 0 } }
}

/// Kommt aus dem Audio-Thread zurück, damit dort nichts freigegeben wird.
pub enum Event { Free(Box<Voice>), Calibrated(Box<Calibration>), Recorded(Box<Recording>) }

#[derive(Default)]
pub struct Meters {
    mic: AtomicU32, voice: AtomicU32, music: AtomicU32, sounds: AtomicU32, out: AtomicU32, pub voice_open: AtomicBool,
    /// Weg Kopfhörer → Mikrofon, wie ihn die Geräte melden (Mikrosekunden)
    pub route_us: AtomicU32,
}
impl Meters {
    /// Spitzenwerte seit dem letzten Abruf: Mikrofon, Stimme, Musik, Sounds, Ausgang
    pub fn take(&self) -> [f32; 5] {
        [&self.mic, &self.voice, &self.music, &self.sounds, &self.out].map(|a| f32::from_bits(a.swap(0, Relaxed)))
    }
}
fn peak(a: &AtomicU32, v: f32) { if v > f32::from_bits(a.load(Relaxed)) { a.store(v.to_bits(), Relaxed) } }

pub struct Handle { pub cmd: Producer<Cmd>, pub events: Consumer<Event>, pub meters: Arc<Meters> }

/// Winzige Zahlen im Ausklang kosten auf Intel und AMD ein Vielfaches an Rechenzeit: auf null setzen.
#[inline]
fn no_denormals() {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        let mut c = 0u32;
        std::arch::asm!("stmxcsr [{}]", in(reg) &mut c);
        c |= 0x8040;
        std::arch::asm!("ldmxcsr [{}]", in(reg) &c);
    }
}

struct Smooth(f32);
impl Smooth { #[inline] fn to(&mut self, t: f32) -> f32 { self.0 += (t - self.0) * 0.002; self.0 } }

pub struct Mixer {
    cmd: Consumer<Cmd>, ev: Producer<Event>, meters: Arc<Meters>,
    s: Settings, g_mic: Smooth, g_music: Smooth, g_me: Smooth, g_sounds: Smooth, g_mon: Smooth, g_self: Smooth, g_rev: Smooth,
    hp: Biquad, dn: Box<Denoiser>, ec: Box<Echo>, open: bool, lev: Leveler,
    /// Spricht man gerade? Beim Mithören lernt die Echo-Entfernung dann nicht (sonst würde sie die eigene Stimme entfernen)
    talking: bool,
    /// Weg Kopfhörer → Mikrofon laut Geräten (Samples)
    route: f32,
    chain: [VoiceChain; 2], act: usize, xf: f32, pending: Option<VoiceParams>,
    rev: Reverb, rev_tail: u32,
    slots: [Option<Box<Voice>>; SLOTS], music: Option<u32>,
    /// Musik für den Sprachkanal: Stereo sinnvoll nach Mono, dann aufbereitet (Kanal und Spiegel ohne Versatz)
    fold: Fold, tx: Box<MusicTx>, tx_mon: Box<MusicTx>,
    line: Vec<f32>, lw: usize, sync_cur: f32, sync_fade: f32, sync_next: f32,
    lim_out: Limiter<1>, lim_mon: Limiter<2>,
    calib: Option<Box<Calibration>>, recording: Option<Box<Recording>>,
    bus_p: Box<[f32; MAX_BLOCK * 2]>, bus_m: Box<[f32; MAX_BLOCK * 2]>, bus_s: Box<[f32; MAX_BLOCK * 2]>,
}

pub fn mixer() -> (Mixer, Handle) {
    let (ctx, crx) = RingBuffer::new(256);
    let (etx, erx) = RingBuffer::new(256);
    let meters = Arc::new(Meters::default());
    let m = Mixer {
        cmd: crx, ev: etx, meters: meters.clone(), s: Settings::default(),
        g_mic: Smooth(1.0), g_music: Smooth(0.0), g_me: Smooth(1.0), g_sounds: Smooth(1.0), g_mon: Smooth(1.0), g_self: Smooth(0.0), g_rev: Smooth(0.0),
        hp: Biquad::highpass(FS, 90.0), dn: Box::new(Denoiser::new()), ec: Box::new(Echo::new()), route: 0.0, open: false, talking: false, lev: Leveler::new(TARGET_LUFS),
        chain: [VoiceChain::new(), VoiceChain::new()], act: 0, xf: 1.0, pending: None,
        rev: Reverb::new(), rev_tail: 0,
        slots: [const { None }; SLOTS], music: None,
        fold: Fold::new(), tx: Box::new(MusicTx::new()), tx_mon: Box::new(MusicTx::new()),
        line: vec![0.0; DELAY], lw: 0, sync_cur: 0.0, sync_fade: 1.0, sync_next: 0.0,
        lim_out: Limiter::new(-1.5), lim_mon: Limiter::new(-1.0),
        calib: None, recording: None, bus_p: Box::new([0.0; MAX_BLOCK * 2]), bus_m: Box::new([0.0; MAX_BLOCK * 2]), bus_s: Box::new([0.0; MAX_BLOCK * 2]),
    };
    (m, Handle { cmd: ctx, events: erx, meters })
}

impl Mixer {
    fn free(&mut self, v: Box<Voice>) {
        // Voller Ring: lieber Speicher behalten als im Audio-Thread freigeben.
        if let Err(rtrb::PushError::Full(e)) = self.ev.push(Event::Free(v)) { std::mem::forget(e); }
    }
    fn add(&mut self, v: Box<Voice>) -> bool {
        match self.slots.iter_mut().find(|s| s.is_none()) {
            Some(s) => { *s = Some(v); true }
            None => { self.free(v); false }
        }
    }
    fn voice(&mut self, id: u32) -> Option<&mut Box<Voice>> { self.slots.iter_mut().flatten().find(|v| v.id == id) }

    fn commands(&mut self) {
        while let Ok(c) = self.cmd.pop() {
            match c {
                Cmd::Settings(s) => {
                    self.lev.enabled = s.auto_level;
                    self.s = s;
                }
                Cmd::Preset(p) => {
                    if self.xf >= 1.0 { self.switch(p) } else { self.pending = Some(p) }
                }
                Cmd::Tweak(p) => {
                    // Ein- oder Ausschalten der Tonhöhe ändert die Verzögerung: überblenden
                    if p.latency() != self.chain[self.act].params().latency() {
                        if self.xf >= 1.0 { self.switch(p) } else { self.pending = Some(p) }
                    } else if self.pending.is_some() { self.pending = Some(p) }
                    else { self.chain[self.act].set(p) }
                }
                Cmd::PlaySound(v) => { self.add(v); }
                Cmd::PlayMusic(mut v) => {
                    v.music = true;
                    if let Some(id) = self.music.take() { if let Some(o) = self.voice(id) { o.pause(false); o.stop() } }
                    let id = v.id;
                    if self.add(v) { self.music = Some(id); }
                }
                Cmd::PauseMusic(on) => if let Some(id) = self.music { if let Some(v) = self.voice(id) { v.pause(on) } },
                Cmd::StopMusic => if let Some(id) = self.music.take() { if let Some(v) = self.voice(id) { v.pause(false); v.stop() } },
                Cmd::StopSound(id) => if let Some(v) = self.voice(id) { v.stop() },
                Cmd::SoundGain(id, db) => if let Some(v) = self.voice(id) { v.set_gain(db) },
                Cmd::StopAll => { self.music = None; for v in self.slots.iter_mut().flatten() { v.pause(false); v.stop() } }
                Cmd::Calibrate(c) => self.calib = Some(c),
                Cmd::Preview(mut v) => { v.preview = true; self.add(v); }
                Cmd::Record(r) => self.recording = Some(r),
            }
        }
    }
    fn switch(&mut self, p: VoiceParams) {
        let [a, b] = &mut self.chain;
        if self.act == 0 { b.adopt(a) } else { a.adopt(b) }
        self.act ^= 1;
        self.chain[self.act].restart(p);
        self.xf = 0.0;
    }

    /// Weg vom Kopfhörersignal bis zurück ans Mikrofon, wie ihn Geräte und Verbindungen melden (Samples).
    /// Vor jedem Block aufrufen; daraus folgen Echo-Entfernung und die Lage der Musik für die anderen.
    pub fn set_route(&mut self, samples: f32) {
        self.route = samples.max(0.0);
        self.meters.route_us.store((self.route / FS * 1e6) as u32, Relaxed);
    }
    /// Gelernter Stand der Echo-Entfernung zum Aufheben zwischen zwei Starts (None: noch nichts gelernt)
    pub fn echo_state(&self) -> Option<Vec<f32>> { self.ec.save() }
    /// Gespeicherten Stand übernehmen (None oder unpassend: neu lernen). Nur aufrufen, solange kein Gerät läuft.
    pub fn set_echo_state(&mut self, s: Option<&[f32]>) { if !s.is_some_and(|s| self.ec.load(s)) { self.ec.reset() } }
    /// Gesamter Weg Kopfhörer → Mikrofon inklusive gemessener Korrektur (Samples)
    fn path(&self) -> f32 { (self.route + self.s.sync).max(0.0) }

    /// `mic` mono, `out` mono (virtuelles Kabel), `mon` Stereo (Kopfhörer). Höchstens MAX_BLOCK Frames.
    pub fn render(&mut self, mic: &[f32], out: &mut [f32], mon: &mut [[f32; 2]]) {
        no_denormals();
        let n = mic.len();
        debug_assert!(n <= MAX_BLOCK && out.len() == n && mon.len() == n);
        self.commands();

        self.bus_m[..n * 2].fill(0.0);
        self.bus_s[..n * 2].fill(0.0);
        self.bus_p[..n * 2].fill(0.0);
        for i in 0..SLOTS {
            let Some(v) = &mut self.slots[i] else { continue };
            let id = v.id;
            let bus = if v.preview { &mut self.bus_p } else if v.music { &mut self.bus_m } else { &mut self.bus_s };
            if !v.mix(&mut bus[..n * 2]) {
                if self.music == Some(id) { self.music = None; }
                let v = self.slots[i].take().unwrap();
                self.free(v);
            }
        }

        // Die Stimme wartet nie. Damit Gesang bei den anderen genau auf der Stelle im Lied liegt, die man
        // gehört hat, liegt das Lied für die anderen um den Weg Ohr → Mikrofon plus Verarbeitung später;
        // im eigenen Kopfhörer läuft es entsprechend voraus.
        let path = self.path();
        // Begrenzer vor dem Kopfhörer zählt mit: auch er hält das Lied kurz zurück, bevor man es hört
        let want = (path + (LOOKAHEAD + self.chain[self.act].params().latency() + self.voice_latency()) as f32).clamp(0.0, (DELAY - MAX_BLOCK) as f32);
        if self.sync_fade >= 1.0 && (want - self.sync_cur).abs() >= 48.0 { self.sync_next = want; self.sync_fade = 0.0; }
        // Echo-Entfernung: bekannten Weg vorab ausgleichen
        self.ec.set_known_delay(path as usize);

        let (t_mic, t_mus, t_snd, t_mon) = (if self.s.mic_mute { 0.0 } else { db_to_lin(self.s.mic_db) }, db_to_lin(self.s.music_db), db_to_lin(self.s.sounds_db), db_to_lin(self.s.monitor_db));
        let t_self = self.s.self_listen as u8 as f32;
        let t_me = db_to_lin(self.s.music_me_db);
        let (mut pk_mic, mut pk_v, mut pk_m, mut pk_s, mut pk_o) = (0f32, 0f32, 0f32, 0f32, 0f32);

        for i in 0..n {
            let raw = if mic[i].is_finite() { mic[i] } else { 0.0 };
            pk_mic = pk_mic.max(raw.abs());
            let test = match &mut self.calib { Some(c) => Some(c.tick(raw)), None => None };

            // Stimme: erst das Echo des eigenen Kopfhörers heraus (ohne Wartezeit), dann der Rest
            // Nicht lernen, solange man beim Mithören spricht oder die Kopfhörermuschel zum Messen am Mikrofon liegt
            let a = if self.s.echo {
                self.ec.talk = if test.is_some() || (self.s.self_listen && self.talking) { 0.0 } else { 1.0 };
                self.ec.run(raw)
            } else { raw };
            let x = self.hp.run(a);
            let (x, open) = if self.s.gate { let y = self.dn.run(x); (y, self.dn.is_open()) } else { (x, true) };
            self.open = open;
            // Sprecherkennung fürs Mithören auch bei ausgeschaltetem Störfilter (dessen Ausgang bleibt dann ungenutzt)
            self.talking = if self.s.gate { open } else if self.s.self_listen && self.s.echo { self.dn.run(x); self.dn.is_open() } else { false };
            let x = self.lev.run(x, open);
            let mut y = self.chain[self.act].run(x, open);
            if self.xf < 1.0 {
                let o = self.chain[self.act ^ 1].run(x, open);
                // Neue Kette braucht erst ihre Laufzeit, bis Ton kommt
                let hold = self.chain[self.act].params().latency() as f32 * XFADE;
                self.xf = (self.xf + XFADE / (1.0 + hold)).min(1.0);
                let t = ((self.xf * (1.0 + hold) - hold).max(0.0)).min(1.0);
                y = y * t + o * (1.0 - t);
                if self.xf >= 1.0 { if let Some(p) = self.pending.take() { self.switch(p) } }
            }
            let y = y * self.g_mic.to(t_mic);
            let wet = self.g_rev.to(self.s.reverb);
            if wet > 0.001 { self.rev_tail = RATE * 3 }
            let y = if self.rev_tail > 0 {
                self.rev_tail -= 1;
                let r = y + self.rev.run(y, self.s.reverb_size) * wet * 2.0;
                if self.rev_tail == 0 { self.rev.clear() }
                r
            } else { y };
            pk_v = pk_v.max(y.abs());

            // Musik und Sounds
            // Stimme vor Musik: Spricht man, macht die Musik Platz
            let talk = self.s.duck_db != 0.0 && open && self.s.gate && !self.s.mic_mute;
            let gm = self.g_music.to(t_mus);
            let gs = self.g_sounds.to(t_snd);
            let m = [self.bus_m[i * 2] * gm, self.bus_m[i * 2 + 1] * gm];
            let s = [self.bus_s[i * 2] * gs, self.bus_s[i * 2 + 1] * gs];
            pk_m = pk_m.max(m[0].abs()).max(m[1].abs());
            pk_s = pk_s.max(s[0].abs()).max(s[1].abs());

            let mono = self.fold.run(m[0], m[1]);
            self.line[self.lw] = mono;
            let tap = |k: f32| self.line[(self.lw + DELAY - k as usize) & (DELAY - 1)];
            let mut dm = tap(self.sync_cur);
            if self.sync_fade < 1.0 {
                self.sync_fade = (self.sync_fade + XFADE).min(1.0);
                dm += (tap(self.sync_next) - dm) * self.sync_fade;
                if self.sync_fade >= 1.0 { self.sync_cur = self.sync_next }
            }
            self.lw = (self.lw + 1) & (DELAY - 1);

            let dm = self.tx.run(dm, talk);
            let mix = y + dm + (s[0] + s[1]) * 0.5;
            let mix = if test.is_some() { 0.0 } else { mix };
            let o = self.lim_out.run([mix])[0];
            pk_o = pk_o.max(o.abs());
            out[i] = o;
            if let Some(r) = &mut self.recording { if r.n < r.data.len() { r.data[r.n] = o; r.n += 1; } }

            let gmon = self.g_mon.to(t_mon);
            let gself = self.g_self.to(t_self);
            let gme = self.g_me.to(t_me);
            let t = test.unwrap_or(0.0);
            let k = if test.is_some() { 0.0 } else { gmon };
            // Kopfhörer: normal Musik in Stereo und Sounds. Als Spiegel genau der Mix der anderen (mono, mit der
            // eigenen Stimme samt Effekt und Hall); nur das Lied kommt ohne Versatz, damit man im Takt singt.
            let mm = self.tx_mon.run(mono, talk);
            let d = self.tx_mon.level;
            let mirror = y + mm * gme + (s[0] + s[1]) * 0.5;
            let d = d * gme;
            let l = (m[0] * d + s[0]) * (1.0 - gself) + mirror * gself + self.bus_p[i * 2];
            let r = (m[1] * d + s[1]) * (1.0 - gself) + mirror * gself + self.bus_p[i * 2 + 1];
            mon[i] = self.lim_mon.run([l * k + t, r * k + t]);
            if self.s.echo { self.ec.reference(mon[i]) }
        }
        if self.calib.as_ref().is_some_and(|c| c.done()) {
            if let Some(mut c) = self.calib.take() {
                // Das Messsignal läuft wie alles im Kopfhörer durch den Begrenzer; der Rest des Wegs ist bekannt
                c.route = self.route + LOOKAHEAD as f32;
                if let Err(rtrb::PushError::Full(e)) = self.ev.push(Event::Calibrated(c)) { std::mem::forget(e); }
            }
        }
        if self.recording.as_ref().is_some_and(|r| r.n >= r.data.len()) {
            if let Some(r) = self.recording.take() {
                if let Err(rtrb::PushError::Full(e)) = self.ev.push(Event::Recorded(r)) { std::mem::forget(e); }
            }
        }
        let m = &self.meters;
        peak(&m.mic, pk_mic); peak(&m.voice, pk_v); peak(&m.music, pk_m); peak(&m.sounds, pk_s); peak(&m.out, pk_o);
        m.voice_open.store(self.open, Relaxed);
    }
    /// Laufzeit des Mischers in Samples, ohne Stimmeffekt.
    pub const fn latency() -> usize { LOOKAHEAD }
    /// Zusätzliche Laufzeit der Stimme durch den Störgeräuschfilter.
    fn voice_latency(&self) -> usize { if self.s.gate { denoise::LATENCY } else { 0 } }
}
