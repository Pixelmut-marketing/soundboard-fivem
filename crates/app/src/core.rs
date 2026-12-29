//! Steuerung: verbindet Oberfläche, Tasten, Geräte und Mischer. Läuft in einem eigenen Thread,
//! der bis auf eine kurze Prüfung pro Sekunde schläft.
use crate::{audio, config::*, hotkeys, links, remote};
use engine::{RATE, calib::{CalibError, Calibration}, decode, fx::VoiceParams, mixer::{Cmd, Event, Handle, Meters, Mixer, Recording, mixer}, stream::{HEAD_FRAMES, Status, Streamer}};
use std::{collections::HashMap, fs, path::PathBuf, sync::{Arc, Mutex, atomic::Ordering::*, mpsc}, time::{Duration, Instant}};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target { Sound(u32), Preset(usize), Stop, Mute, Music }
#[derive(Clone, Copy, Debug)]
pub enum Level { Mic, Music, MusicMe, Sounds, Monitor, Reverb, ReverbSize }
#[derive(Clone, Copy, Debug)]
pub enum Toggle { SelfListen, Echo, Gate, AutoLevel, Duck, Light, CloseToTray }
#[derive(Clone, Copy, Debug)]
pub enum Param { Pitch, Formant, LowCut, HighCut, Drive, Presence, Noise, Squelch, Rotor, Compress, Gain, Body, Horn, Space, Device }

/// So viele Titel bewahrt Decoy auf. Ist es voll, entscheidet der Nutzer, was weicht.
pub const MAX_SONGS: usize = 20;
/// So lange wartet „Taste festlegen“ höchstens, damit nie eine Taste aus dem Spiel dafür gehalten wird
const CAPTURE: Duration = Duration::from_secs(15);

pub enum Msg {
    Key(Key), Capture(Option<Target>), ClearKey(Target),
    Play(u32), Preview(u32), StopAll, Mute,
    /// Einen laufenden Sound vorzeitig beenden; `ToggleSound`: läuft er, stoppen, sonst abspielen
    StopSound(u32), ToggleSound(u32),
    Import(Vec<PathBuf>), Imported(String, Result<(u32, f32), String>), Rename(u32, String), Page(u32, String), SoundDb(u32, f32), Remove(u32),
    /// `LinkDone`: Link, dafür zu löschende Titel, Ergebnis
    Link(String), LinkDone(String, Vec<u32>, Result<(u32, String, f32), String>),
    /// Antwort auf die Frage, welche Titel für den neuen weichen (oder doch keiner)
    MakeRoom(Vec<u32>), LinkCancel, InstallTools, ToolsDone(Result<(), String>), Status(String),
    PlaySong(u32), RemoveSong(u32), MusicToggle, MusicStop, Seek(f32),
    /// Stream Deck: Song von vorne, Effekt beenden
    MusicRestart, PresetOff,
    Level(Level, f32), Toggle(Toggle), Preset(usize), Param(Param, f32), ResetPreset(usize), NewPreset, RenamePreset(usize, String), DeletePreset(usize),
    /// Stimme auf einen anderen Platz ziehen (von, nach)
    MovePreset(usize, usize),
    Device(char, String), Refresh, Calibrate, CalibDone(Result<f32, CalibError>, f32), ClearSync,
    /// Aufnehmen, was die anderen hören (Sekunden), danach nur im eigenen Kopfhörer abspielen
    Record(f32), SaveRecording(PathBuf), SetupDone,
    Quit,
}

pub struct Playing { pub sound: u32, pub frames: u64, pub status: Arc<Status>, voice: u32 }
/// Laufender Sound nur für die Bildschirmfotos
#[cfg(feature = "shot")]
impl Playing { pub fn demo(sound: u32, frames: u64, pos: u64) -> Self { let st = Status::default(); st.pos.store(pos, Relaxed); Playing { sound, frames, status: Arc::new(st), voice: u32::MAX } } }
pub struct Music { pub song: u32, pub frames: u64, pub status: Arc<Status>, pub paused: bool, voice: u32 }
/// Was die Oberfläche laufend abliest, ohne den Kern zu wecken.
pub struct Live { pub meters: Arc<Meters>, pub playing: Mutex<Vec<Playing>>, pub music: Mutex<Option<Music>> }

#[derive(Clone)]
pub struct View {
    pub cfg: Config, pub devices: audio::Devices, pub running: audio::Running, pub muted: bool, pub capture: Option<Target>,
    pub message: String, pub busy: bool, pub tools: bool, pub calibrating: bool, pub recording: bool, pub has_recording: bool, pub music: Option<(u32, bool)>,
    /// Stand beim Laden von Links, erscheint direkt unter dem Linkfeld
    pub link: String, pub linking: bool, pub installing: bool,
    /// Link, der auf Platz wartet: die Liste ist voll, der Nutzer wählt, welche Titel weichen
    pub full: Option<String>,
    /// Weg Kopfhörer → Mikrofon, wie ihn die Geräte melden (ms)
    pub route_ms: f32,
}

pub struct Core {
    paths: Paths, with_audio: bool, cfg: Config, h: Handle, mixer: Arc<Mutex<Mixer>>, io: Option<audio::Io>, streamer: Streamer,
    heads: HashMap<u32, Arc<[i16]>>, live: Arc<Live>, voice: u32, muted: bool, capture: Option<Target>, capture_since: Instant, full: Option<String>,
    devices: audio::Devices, message: String, link: String, linking: u32, jobs: u32, installing: bool, calibrating: bool, recording: bool, last_rec: Option<Vec<f32>>,
    tx: mpsc::Sender<Msg>, on_view: Box<dyn Fn(View) + Send>, dirty: bool,
    /// Nur der Stand fürs Stream Deck hat sich geändert (welche Sounds laufen): die Oberfläche bleibt, wie sie ist
    board_dirty: bool, unsaved: Option<Instant>, retry: Instant,
    /// Letzte Suche nach fehlenden Geräten, und wie oft bei gleicher Geräteliste schon neu gestartet wurde
    looked: Instant, tries: u32, idle: u32,
    /// Nach dem Autostart zwei Minuten lang: auch auf ein spätes Standardgerät achten
    settle: Option<Instant>, calib_since: Instant, resend: bool,
    /// Gerätepaar, zu dem die Echo-Entfernung gerade gelernt hat
    echo_key: Option<String>,
    /// Zuletzt angezeigter Weg Kopfhörer → Mikrofon (µs)
    shown_route: u32,
    /// Stand für das Stream Deck
    board: Arc<remote::Board>,
}

/// Startet den Kern. `on_view` wird bei jeder Änderung mit dem neuen Stand aufgerufen.
pub fn start(paths: Paths, with_audio: bool, on_view: impl Fn(View) + Send + 'static) -> (mpsc::Sender<Msg>, Arc<Live>) {
    let (tx, rx) = mpsc::channel();
    let (m, h) = mixer();
    let live = Arc::new(Live { meters: h.meters.clone(), playing: Mutex::default(), music: Mutex::default() });
    let cfg = Config::load(&paths);
    let t2 = tx.clone();
    hotkeys::listen(move |k| { let _ = t2.send(Msg::Key(k)); });
    let board = remote::Board::new();
    if !cfg!(test) { remote::start(tx.clone(), board.clone()); }
    let (t2, l2) = (tx.clone(), live.clone());
    std::thread::Builder::new().name("core".into()).spawn(move || {
        let mut c = Core { paths, with_audio, cfg, h, mixer: Arc::new(Mutex::new(m)), io: None, streamer: Streamer::start(), heads: HashMap::new(), live: l2, voice: 1, muted: false, capture: None, capture_since: Instant::now(), full: None,
            devices: Default::default(), message: String::new(), link: String::new(), linking: 0, jobs: 0, installing: false, calibrating: false, recording: false, last_rec: None, tx: t2, on_view: Box::new(on_view),
            dirty: true, board_dirty: false, unsaved: None, retry: Instant::now(), looked: Instant::now(), tries: 0, idle: 0, settle: crate::autostart().then(Instant::now), calib_since: Instant::now(), resend: false, echo_key: None, shown_route: 0, board };
        c.boot();
        c.run(rx);
        DONE.store(true, Release);
    }).expect("Thread");
    (tx, live)
}

/// Der Kern hat nach `Quit` alles gesichert und die Geräte geschlossen
pub static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Beim Beenden: wartet höchstens zwei Sekunden, bis der Kern gesichert hat. Meldet, ob er fertig wurde.
pub fn wait_done() -> bool {
    for _ in 0..200 { if DONE.load(Acquire) { return true } std::thread::sleep(Duration::from_millis(10)) }
    DONE.load(Acquire)
}

fn low_priority() {
    #[cfg(windows)]
    unsafe { use windows_sys::Win32::System::Threading::*; SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST); }
}

impl Core {
    fn boot(&mut self) {
        let ids: Vec<u32> = self.cfg.sounds.iter().map(|s| s.id).collect();
        for id in ids { self.load_head(id); }
        // Einträge ohne Datei entfernen
        let p = self.paths.clone();
        self.cfg.sounds.retain(|s| p.sound(s.id).is_file());
        self.cfg.songs.retain(|s| p.song(s.id).is_file());
        self.cfg.preset = self.cfg.preset.min(self.cfg.presets.len() - 1);
        if self.with_audio { self.devices = audio::devices(); }
        self.restart();
        self.apply();
        let pr = self.params();
        self.send(Cmd::Preset(pr));
    }
    fn load_head(&mut self, id: u32) {
        if let Ok(h) = decode::read_head(&self.paths.sound(id), HEAD_FRAMES) { self.heads.insert(id, h.into()); }
    }
    fn restart(&mut self) {
        self.io = None; // erst freigeben, dann neu öffnen
        self.keep_echo();
        if !self.with_audio { return }
        self.io = Some(audio::start(self.mixer.clone(), &self.cfg.mic, &self.cfg.headphones, &self.cfg.cable));
        self.retry = Instant::now();
        self.dirty = true;
    }
    /// Geräteliste neu lesen. Neu gestartet wird nur, wenn das Kabel kam oder ging oder ein fehlendes Gerät wieder da ist.
    /// Lässt sich eines trotz Anwesenheit nicht öffnen, bleibt es bei drei Versuchen, bis sich die Liste ändert.
    fn look(&mut self) {
        self.looked = Instant::now();
        self.idle += 1;
        let d = audio::devices();
        let cable = d.cable != self.devices.cable;
        if d != self.devices { self.devices = d; self.tries = 0; self.idle = 0; self.dirty = true }
        let better = self.io.as_ref().is_none_or(|i| audio::better(&self.cfg.mic, &self.cfg.headphones, &i.running, &self.devices)
            || (self.settle.is_some() && audio::default_moved(&self.cfg.mic, &self.cfg.headphones, &i.running)));
        if cable || (better && self.tries < 3) { self.tries += 1; self.restart(); self.apply() }
    }
    /// Gelerntes Echo für das bisherige Gerätepaar aufheben und das für das jetzige laden.
    /// Nur, solange kein Gerät läuft: so wartet der Tonweg nie auf den Mischer.
    fn keep_echo(&mut self) {
        let key = format!("{}\n{}", self.cfg.mic.as_deref().unwrap_or("Standard"), self.cfg.headphones.as_deref().unwrap_or("Standard"));
        let f = self.paths.root.join("echo.bin");
        let Ok(mut m) = self.mixer.lock() else { return };
        if let (Some(old), Some(st)) = (&self.echo_key, m.echo_state()) {
            let mut b = (old.len() as u32).to_le_bytes().to_vec();
            b.extend(old.as_bytes());
            for v in st { b.extend(v.to_le_bytes()) }
            let _ = fs::write(&f, b);
        }
        let saved = fs::read(&f).ok().and_then(|b| {
            let n = u32::from_le_bytes(b.get(..4)?.try_into().ok()?) as usize;
            (b.get(4..4 + n)? == key.as_bytes()).then(|| b[4 + n..].chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect::<Vec<f32>>())
        });
        m.set_echo_state(saved.as_deref());
        self.echo_key = Some(key);
    }
    /// Einstellungen und Gelerntes sichern, Geräte schließen
    fn quit(&mut self) {
        let _ = self.cfg.save(&self.paths);
        self.io = None;
        self.keep_echo();
    }
    fn send(&mut self, c: Cmd) {
        // Liest gerade kein Gerät, läuft der Puffer voll: Zustand später neu setzen
        if self.h.cmd.push(c).is_err() { self.resend = true }
    }
    /// Läuft ein Gerät, das den Mischer antreibt?
    fn running(&self) -> bool { self.io.as_ref().is_some_and(|i| i.running.cable.is_some() || i.running.headphones.is_some()) }
    fn params(&self) -> VoiceParams { self.cfg.presets[self.cfg.preset].params() }
    fn apply(&mut self) { let s = self.cfg.settings(self.muted); self.send(Cmd::Settings(s)); }
    fn changed(&mut self) { self.dirty = true; self.unsaved.get_or_insert_with(Instant::now); }
    fn say(&mut self, m: impl Into<String>) { self.message = m.into(); self.dirty = true; }
    fn say_link(&mut self, m: impl Into<String>) { self.link = m.into(); self.dirty = true; }

    fn run(&mut self, rx: mpsc::Receiver<Msg>) {
        loop {
            let busy = !self.live.playing.lock().unwrap().is_empty() || self.live.music.lock().unwrap().is_some() || self.calibrating || self.recording;
            let wait = if self.dirty { Duration::ZERO } else if busy { Duration::from_millis(150) } else { Duration::from_millis(1000) };
            match rx.recv_timeout(wait) {
                Ok(Msg::Quit) => { self.quit(); return }
                Ok(m) => { self.handle(m); while let Ok(m) = rx.try_recv() { if matches!(m, Msg::Quit) { self.quit(); return } self.handle(m) } }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
            self.events();
            if self.io.as_ref().is_some_and(|i| i.broken.load(Acquire)) && self.retry.elapsed() > Duration::from_secs(2) {
                self.devices = audio::devices();
                self.restart();
                self.apply();
            }
            // Abgezogenes Headset wieder eingesteckt oder nach dem Ruhezustand spät da: von selbst zurückholen.
            // Läuft alles wie gewählt, wird nie nachgesehen. Bleibt es fünf Minuten weg, reicht alle 30 Sekunden.
            if self.with_audio && !self.calibrating && !self.recording && self.looked.elapsed() > Duration::from_secs(if self.idle < 60 { 5 } else { 30 })
                && self.io.as_ref().is_some_and(|i| !i.broken.load(Acquire) && (self.settle.is_some() || audio::lacking(&self.cfg.mic, &self.cfg.headphones, &i.running))) { self.look() }
            if self.settle.is_some_and(|t| t.elapsed() > Duration::from_secs(120)) { self.settle = None }
            if self.capture.is_some() && self.capture_since.elapsed() > CAPTURE { self.capture = None; self.dirty = true }
            if self.resend && self.running() && self.h.cmd.slots() > 200 {
                self.resend = false;
                self.apply();
                let p = self.params();
                self.send(Cmd::Preset(p));
            }
            if self.calibrating && self.calib_since.elapsed() > Duration::from_secs(8) { self.calibrating = false; self.say("Messung abgebrochen: kein Ton vom Audiogerät."); }
            if self.unsaved.is_some_and(|t| t.elapsed() > Duration::from_millis(800)) {
                self.unsaved = None;
                if let Err(e) = self.cfg.save(&self.paths) { self.say(format!("Einstellungen konnten nicht gespeichert werden: {e}")); }
            }
            let r = self.live.meters.route_us.load(Relaxed);
            if r.abs_diff(self.shown_route) > 2000 { self.shown_route = r; self.dirty = true }
            if self.dirty { self.dirty = false; self.board_dirty = false; self.publish(); }
            else if self.board_dirty { self.board_dirty = false; self.publish_board(); }
        }
    }

    fn publish(&self) {
        self.publish_board();
        (self.on_view)(View {
            cfg: self.cfg.clone(), devices: self.devices.clone(), running: self.io.as_ref().map(|i| i.running.clone()).unwrap_or_default(), muted: self.muted, capture: self.capture,
            message: self.message.clone(), busy: self.jobs > 0 || self.installing, tools: links::ready(&self.paths), calibrating: self.calibrating, recording: self.recording,
            has_recording: self.last_rec.is_some(), music: self.live.music.lock().unwrap().as_ref().map(|m| (m.song, m.paused)),
            link: self.link.clone(), linking: self.linking > 0, installing: self.installing, full: self.full.clone(),
            route_ms: self.live.meters.route_us.load(Relaxed) as f32 / 1000.0,
        });
    }

    /// Stand für das Stream Deck
    fn publish_board(&self) {
        let music = self.live.music.lock().unwrap().as_ref().map(|m| (m.song, m.paused));
        let mut playing: Vec<u32> = self.live.playing.lock().unwrap().iter().map(|p| p.sound).collect();
        playing.sort_unstable();
        playing.dedup();
        self.board.set(serde_json::json!({
            "sounds": self.cfg.sounds.iter().map(|s| serde_json::json!({ "id": s.id, "name": s.name })).collect::<Vec<_>>(),
            "voices": voices(&self.cfg.presets),
            "voice": self.cfg.preset,
            "songs": self.cfg.songs.iter().map(|s| serde_json::json!({ "id": s.id, "title": s.title })).collect::<Vec<_>>(),
            "music": music.map(|(id, paused)| serde_json::json!({ "song": id, "paused": paused })),
            "muted": self.muted,
            "playing": playing,
        }).to_string());
    }

    fn events(&mut self) {
        while let Ok(e) = self.h.events.pop() {
            match e {
                Event::Free(v) => {
                    let mut p = self.live.playing.lock().unwrap();
                    let n = p.len();
                    p.retain(|p| p.voice != v.id);
                    if p.len() != n { self.board_dirty = true }
                    drop(p);
                    let mut m = self.live.music.lock().unwrap();
                    if m.as_ref().is_some_and(|m| m.voice == v.id) { *m = None; self.dirty = true; }
                }
                Event::Calibrated(c) => {
                    let tx = self.tx.clone();
                    let route = c.route;
                    std::thread::spawn(move || { low_priority(); let _ = tx.send(Msg::CalibDone(c.analyse().map(|d| d - route), route)); });
                }
                Event::Recorded(r) => {
                    self.recording = false;
                    let p = self.paths.tmp().join("test.wav");
                    let c = self.paths.tmp().join("test.sbc");
                    self.last_rec = Some(r.data);
                    let ok = decode::write_wav(&p, self.last_rec.as_ref().unwrap()).is_ok() && decode::import(&p, &c).is_ok();
                    if ok { if let Some(v) = self.open(&c, None, 0, 1.0, 0.0) { self.send(Cmd::Preview(v)); } }
                    self.say("Jetzt hörst du genau, was die anderen gehört haben. Läuft nur in deinem Kopfhörer.");
                }
            }
        }
    }

    fn open(&mut self, p: &std::path::Path, head: Option<Arc<[i16]>>, from: u64, gain: f32, db: f32) -> Option<Box<engine::stream::Voice>> {
        self.voice += 1;
        match self.streamer.open(self.voice, p, head, from, gain, db) {
            Ok(v) => Some(v),
            Err(e) => { self.say(format!("Datei lässt sich nicht öffnen: {e}")); None }
        }
    }

    fn play_sound(&mut self, id: u32, preview: bool) {
        if !self.running() { self.say("Kein Audiogerät aktiv. Bitte unter Einrichten prüfen."); return }
        let Some(s) = self.cfg.sounds.iter().find(|s| s.id == id) else { return };
        let (db, path) = (s.db, self.paths.sound(id));
        let Ok(info) = decode::read_info(&path) else { self.say("Die Sounddatei fehlt oder ist beschädigt."); return };
        let head = self.heads.get(&id).cloned();
        if let Some(v) = self.open(&path, head, 0, info.gain(), db) {
            if !preview { self.live.playing.lock().unwrap().push(Playing { sound: id, frames: info.frames, status: v.status.clone(), voice: v.id }); self.board_dirty = true; }
            self.send(if preview { Cmd::Preview(v) } else { Cmd::PlaySound(v) });
        }
    }

    fn is_playing(&self, id: u32) -> bool { self.live.playing.lock().unwrap().iter().any(|p| p.sound == id) }
    /// Alle laufenden Durchgänge dieses Sounds beenden (weich ausgeblendet wie bei „Alles stoppen“)
    fn stop_sound(&mut self, id: u32) {
        let v: Vec<u32> = self.live.playing.lock().unwrap().iter().filter(|p| p.sound == id).map(|p| p.voice).collect();
        for v in v { self.send(Cmd::StopSound(v)) }
    }

    fn play_song(&mut self, id: u32, from: u64) {
        if !self.running() { self.say("Kein Audiogerät aktiv. Bitte unter Einrichten prüfen."); return }
        let path = self.paths.song(id);
        let Ok(info) = decode::read_info(&path) else { self.say("Der Titel fehlt oder ist beschädigt."); return };
        if let Some(v) = self.open(&path, None, from.min(info.frames.saturating_sub(1)), info.gain(), 0.0) {
            *self.live.music.lock().unwrap() = Some(Music { song: id, frames: info.frames, status: v.status.clone(), paused: false, voice: v.id });
            self.send(Cmd::PlayMusic(v));
            self.dirty = true;
        }
    }
    fn music_toggle(&mut self) {
        let p = { let mut m = self.live.music.lock().unwrap(); m.as_mut().map(|m| { m.paused = !m.paused; m.paused }) };
        match p {
            Some(p) => self.send(Cmd::PauseMusic(p)),
            None => if let Some(s) = self.cfg.songs.first() { let id = s.id; self.play_song(id, 0) },
        }
        self.dirty = true;
    }

    fn key_slot(&mut self, t: Target) -> Option<&mut Option<Key>> {
        match t {
            Target::Sound(id) => self.cfg.sounds.iter_mut().find(|s| s.id == id).map(|s| &mut s.key),
            Target::Preset(i) => self.cfg.presets.get_mut(i).map(|p| &mut p.key),
            Target::Stop => Some(&mut self.cfg.key_stop), Target::Mute => Some(&mut self.cfg.key_mute), Target::Music => Some(&mut self.cfg.key_music),
        }
    }
    fn key(&mut self, k: Key) {
        if let Some(t) = self.capture.take() {
            self.dirty = true;
            if k.vk == 0x1B { return } // Esc bricht ab
            // Eine Taste gehört immer nur zu einer Funktion
            let c = &mut self.cfg;
            for s in c.sounds.iter_mut().map(|s| &mut s.key).chain(c.presets.iter_mut().map(|p| &mut p.key)).chain([&mut c.key_stop, &mut c.key_mute, &mut c.key_music]) { if *s == Some(k) { *s = None } }
            if let Some(s) = self.key_slot(t) { *s = Some(k) }
            self.changed();
            return;
        }
        // Beim Rennen und Ducken sind Umschalt oder Strg gedrückt. Ist die Kombination selbst nicht belegt, gilt bei
        // F-Tasten, Ziffernblock und Medientasten die Taste allein. Tasten, mit denen man schreibt, bleiben genau.
        if !self.fire(k) && (k.ctrl || k.shift) && !k.alt && k.plain() { self.fire(Key { vk: k.vk, ..Default::default() }); }
    }
    /// Funktion dieser Taste auslösen. Liefert false, wenn sie nicht belegt ist.
    fn fire(&mut self, k: Key) -> bool {
        let k = Some(k);
        if self.cfg.key_stop == k { self.handle(Msg::StopAll) }
        else if self.cfg.key_mute == k { self.handle(Msg::Mute) }
        else if self.cfg.key_music == k { self.music_toggle() }
        else if let Some(i) = self.cfg.presets.iter().position(|p| p.key == k) { self.handle(Msg::Preset(i)) }
        else if let Some(id) = self.cfg.sounds.iter().find(|s| s.key == k).map(|s| s.id) { self.play_sound(id, false) }
        else { return false }
        true
    }

    /// Titel laden. `out` wird erst gelöscht, wenn der neue wirklich da ist.
    fn load_link(&mut self, u: String, out: Vec<u32>) {
        let id = self.cfg.new_id();
        let (p, tx) = (self.paths.clone(), self.tx.clone());
        self.jobs += 1;
        self.linking += 1;
        self.say_link("Lade den Titel komplett, das dauert ein paar Sekunden …");
        std::thread::spawn(move || {
            low_priority();
            let r = links::load(&p, &u, id).and_then(|l| {
                let r = decode::import(&l.file, &p.song(id)).map_err(|e| e.to_string()).and_then(|i| {
                    if links::length_ok(l.seconds, i.seconds()) { Ok((id, l.title, i.seconds())) }
                    else { let _ = std::fs::remove_file(p.song(id)); Err("Der Titel kam beschädigt an und wird nicht abgespielt. Bitte die Link-Komponente aktualisieren und erneut laden.".into()) }
                });
                let _ = std::fs::remove_file(&l.file);
                r
            });
            let _ = tx.send(Msg::LinkDone(u.trim().to_string(), out, r));
        });
    }

    fn handle(&mut self, m: Msg) {
        match m {
            Msg::Key(k) => self.key(k),
            Msg::Capture(t) => { self.capture = t; self.capture_since = Instant::now(); self.dirty = true }
            Msg::ClearKey(t) => { if let Some(s) = self.key_slot(t) { *s = None } self.changed() }
            Msg::Play(id) => self.play_sound(id, false),
            Msg::StopSound(id) => self.stop_sound(id),
            Msg::ToggleSound(id) => if self.is_playing(id) { self.stop_sound(id) } else { self.play_sound(id, false) },
            Msg::Preview(id) => self.play_sound(id, true),
            Msg::StopAll => { self.send(Cmd::StopAll); *self.live.music.lock().unwrap() = None; self.dirty = true }
            Msg::Mute => { self.muted = !self.muted; self.apply(); self.dirty = true }
            Msg::Import(files) => {
                // Nacheinander in einem Thread, damit ein großer Import FiveM nicht ausbremst
                let jobs: Vec<(PathBuf, u32, String)> = files.into_iter().map(|f| { let n = stem(&f); (f, self.cfg.new_id(), n) }).collect();
                self.jobs += jobs.len() as u32;
                self.say(if jobs.len() == 1 { format!("Importiere {} …", jobs[0].2) } else { format!("Importiere {} Sounds …", jobs.len()) });
                let (p, tx) = (self.paths.clone(), self.tx.clone());
                std::thread::spawn(move || {
                    low_priority();
                    for (f, id, name) in jobs {
                        let r = decode::import(&f, &p.sound(id)).map(|i| (id, i.seconds())).map_err(|e| e.to_string());
                        let _ = tx.send(Msg::Imported(name, r));
                    }
                });
            }
            Msg::Imported(name, r) => {
                self.jobs -= 1;
                match r {
                    Ok((id, seconds)) => { self.load_head(id); self.cfg.sounds.push(Sound { id, name: name.clone(), page: String::new(), db: 0.0, key: None, seconds }); self.say(format!("{name} ist bereit.")); self.changed() }
                    Err(e) => self.say(format!("{name}: {e}")),
                }
            }
            Msg::Rename(id, n) => { if let Some(s) = self.cfg.sounds.iter_mut().find(|s| s.id == id) { s.name = n.trim().to_string() } self.changed() }
            Msg::Page(id, n) => { if let Some(s) = self.cfg.sounds.iter_mut().find(|s| s.id == id) { s.page = n.trim().to_string() } self.changed() }
            Msg::SoundDb(id, db) => {
                if let Some(s) = self.cfg.sounds.iter_mut().find(|s| s.id == id) { s.db = db.clamp(-24.0, 12.0) }
                let v: Vec<u32> = self.live.playing.lock().unwrap().iter().filter(|p| p.sound == id).map(|p| p.voice).collect();
                for v in v { self.send(Cmd::SoundGain(v, db)) }
                self.changed()
            }
            Msg::Remove(id) => {
                let v: Vec<u32> = self.live.playing.lock().unwrap().iter().filter(|p| p.sound == id).map(|p| p.voice).collect();
                for v in v { self.send(Cmd::StopSound(v)) }
                self.cfg.sounds.retain(|s| s.id != id);
                self.heads.remove(&id);
                let _ = std::fs::remove_file(self.paths.sound(id));
                self.changed()
            }
            Msg::Link(u) => {
                if links::valid_url(&u).is_none() { self.say_link("Bitte einen vollständigen Link einfügen, der mit https:// beginnt."); return }
                if !links::ready(&self.paths) { self.say_link("Für Links fehlt noch die Link-Komponente. Lade sie einmalig über den Knopf darunter."); return }
                // Schon geladen: sofort spielen
                if let Some(id) = self.cfg.songs.iter().find(|s| s.source == u.trim()).map(|s| s.id) { self.play_song(id, 0); return }
                // Voll: erst fragen, was weichen soll. Nichts verschwindet von selbst.
                if self.cfg.songs.len() >= MAX_SONGS { self.full = Some(u.trim().to_string()); self.dirty = true; return }
                self.load_link(u, vec![])
            }
            Msg::MakeRoom(out) => {
                let Some(u) = self.full.take() else { return };
                self.dirty = true;
                let out: Vec<u32> = self.cfg.songs.iter().map(|s| s.id).filter(|i| out.contains(i)).collect();
                // zu wenig ausgewählt: weiter fragen
                if self.cfg.songs.len() - out.len() >= MAX_SONGS { self.full = Some(u); return }
                self.load_link(u, out)
            }
            Msg::LinkCancel => if self.full.take().is_some() { self.say_link("Nicht geladen. Deine Titel sind alle noch da.") },
            Msg::LinkDone(source, out, r) => {
                self.jobs -= 1;
                self.linking -= 1;
                match r {
                    Ok((id, title, seconds)) => {
                        self.cfg.songs.insert(0, Song { id, title: title.clone(), source, seconds });
                        // Platz machen nur mit dem, was der Nutzer dafür ausgewählt hat (läuft einer davon, stoppt er)
                        let n = out.len();
                        for i in out { self.handle(Msg::RemoveSong(i)) }
                        self.say_link(match n { 0 => format!("Geladen: {title}"), 1 => format!("Geladen: {title}. Ein Titel gelöscht."), n => format!("Geladen: {title}. {n} Titel gelöscht.") });
                        self.changed()
                    }
                    Err(e) => self.say_link(if out.is_empty() { e } else { format!("{e} Deine Titel sind alle noch da.") }),
                }
            }
            Msg::InstallTools => if !self.installing {
                self.installing = true;
                let (p, tx) = (self.paths.clone(), self.tx.clone());
                std::thread::spawn(move || { low_priority(); let t = tx.clone(); let r = links::install(&p, move |s| { let _ = t.send(Msg::Status(s.into())); }); let _ = tx.send(Msg::ToolsDone(r)); });
                self.say_link("Link-Komponente wird geladen …")
            },
            Msg::ToolsDone(r) => { self.installing = false; match r { Ok(()) => self.say_link("Link-Komponente ist bereit. Füge jetzt einen Link ein."), Err(e) => self.say_link(e) } }
            Msg::Status(s) => self.say_link(s),
            Msg::PlaySong(id) => self.play_song(id, 0),
            Msg::RemoveSong(id) => {
                if self.live.music.lock().unwrap().as_ref().is_some_and(|m| m.song == id) { self.handle(Msg::MusicStop) }
                self.cfg.songs.retain(|s| s.id != id);
                let _ = std::fs::remove_file(self.paths.song(id));
                self.changed()
            }
            Msg::MusicToggle => self.music_toggle(),
            Msg::MusicRestart => {
                let cur = self.live.music.lock().unwrap().as_ref().map(|m| m.song);
                match cur { Some(id) => self.play_song(id, 0), None => self.music_toggle() }
                self.dirty = true;
            }
            Msg::PresetOff => {
                let i = self.cfg.presets.iter().position(|p| p.builtin == Some(0)).unwrap_or(0);
                self.handle(Msg::Preset(i));
            }
            Msg::MusicStop => { self.send(Cmd::StopMusic); *self.live.music.lock().unwrap() = None; self.dirty = true }
            Msg::Seek(t) => {
                let c = self.live.music.lock().unwrap().as_ref().map(|m| (m.song, (m.frames as f32 * t.clamp(0.0, 1.0)) as u64));
                if let Some((s, f)) = c { self.play_song(s, f) }
            }
            Msg::Level(l, v) => {
                let c = &mut self.cfg;
                match l { Level::Mic => c.mic_db = v, Level::Music => c.music_db = v, Level::MusicMe => c.music_me_db = v, Level::Sounds => c.sounds_db = v, Level::Monitor => c.monitor_db = v, Level::Reverb => c.reverb = v, Level::ReverbSize => c.reverb_size = v }
                self.apply(); self.changed()
            }
            Msg::Toggle(t) => {
                let c = &mut self.cfg;
                let b = match t { Toggle::SelfListen => &mut c.self_listen, Toggle::Echo => &mut c.echo, Toggle::Gate => &mut c.gate, Toggle::AutoLevel => &mut c.auto_level, Toggle::Duck => &mut c.duck, Toggle::Light => &mut c.light, Toggle::CloseToTray => &mut c.close_to_tray };
                *b = !*b;
                self.apply(); self.changed()
            }
            Msg::Preset(i) => if i < self.cfg.presets.len() { self.cfg.preset = i; let p = self.params(); self.send(Cmd::Preset(p)); self.changed() },
            Msg::Param(p, v) => {
                let i = self.cfg.preset;
                let s = &mut self.cfg.presets[i];
                *match p { Param::Pitch => &mut s.pitch, Param::Formant => &mut s.formant, Param::LowCut => &mut s.low_cut, Param::HighCut => &mut s.high_cut, Param::Drive => &mut s.drive, Param::Presence => &mut s.presence,
                    Param::Noise => &mut s.noise, Param::Squelch => &mut s.squelch, Param::Rotor => &mut s.rotor, Param::Compress => &mut s.compress, Param::Gain => &mut s.gain_db, Param::Body => &mut s.body, Param::Horn => &mut s.horn, Param::Space => &mut s.space, Param::Device => &mut s.device } = v;
                let p = self.params();
                self.send(Cmd::Tweak(p)); self.changed()
            }
            Msg::ResetPreset(i) => {
                if let Some(b) = self.cfg.presets.get(i).and_then(|p| p.builtin) {
                    // Klang ab Werk; Taste und eigener Name bleiben
                    if let Some(d) = Preset::builtin(b) { let p = &mut self.cfg.presets[i]; *p = Preset { key: p.key, name: std::mem::take(&mut p.name), ..d } }
                    if i == self.cfg.preset { let p = self.params(); self.send(Cmd::Preset(p)) }
                    self.changed()
                }
            }
            Msg::NewPreset => {
                let mut p = self.cfg.presets[self.cfg.preset].clone();
                p.builtin = None; p.key = None; p.uid = self.cfg.new_id(); p.name = format!("{} 2", p.name);
                self.cfg.presets.push(p);
                self.cfg.preset = self.cfg.presets.len() - 1;
                self.changed()
            }
            Msg::RenamePreset(i, n) => { if let Some(p) = self.cfg.presets.get_mut(i) { if !n.trim().is_empty() { p.name = n.trim().into() } } self.changed() }
            Msg::MovePreset(from, to) => { self.cfg.move_preset(from, to); self.changed() }
            Msg::DeletePreset(i) => if self.cfg.presets.get(i).is_some_and(|p| p.builtin.is_none()) {
                self.cfg.presets.remove(i);
                if self.cfg.preset >= i { self.cfg.preset = self.cfg.preset.saturating_sub(1); let p = self.params(); self.send(Cmd::Preset(p)) }
                self.changed()
            },
            Msg::Device(k, id) => {
                let v = (!id.is_empty()).then_some(id);
                match k { 'm' => self.cfg.mic = v, 'h' => self.cfg.headphones = v, _ => self.cfg.cable = v }
                // Anderes Gerät, andere Laufzeit: Messung gilt nicht mehr
                if k != 'c' { self.cfg.sync = None }
                self.restart(); self.apply(); self.changed()
            }
            Msg::Refresh => {
                if !self.with_audio { return }
                self.tries = 0;
                self.look()
            }
            Msg::Calibrate => if !self.calibrating && self.io.as_ref().is_some_and(|i| i.running.mic.is_some() && i.running.headphones.is_some()) {
                self.handle(Msg::StopAll);
                self.calibrating = true;
                self.calib_since = Instant::now();
                self.send(Cmd::Calibrate(Box::new(Calibration::new())));
                self.say("Halte eine Kopfhörermuschel ans Mikrofon. Die Messung dauert vier Sekunden.")
            } else { self.say("Für die Messung müssen Mikrofon und Kopfhörer laufen.") },
            Msg::CalibDone(r, route) => {
                self.calibrating = false;
                match r {
                    Ok(extra) => {
                        self.cfg.sync = Some(extra);
                        self.apply();
                        let ms = |x: f32| x / RATE as f32 * 1000.0;
                        self.say(format!("Nachgemessen: {:.0} ms vom Kopfhörer zurück ins Mikrofon, {:+.0} ms gegenüber der automatischen Angabe. Gesang und Musik liegen jetzt übereinander.", ms(route + extra), ms(extra)))
                    }
                    Err(CalibError::TooQuiet) => self.say("Das Testsignal kam nicht am Mikrofon an. Kopfhörer näher ans Mikrofon halten oder lauter stellen."),
                    Err(CalibError::Unstable) => self.say("Die Messung schwankt zu stark. Bitte ruhig halten und wiederholen."),
                }
                self.changed()
            }
            Msg::ClearSync => { self.cfg.sync = None; self.apply(); self.changed() }
            Msg::Record(secs) => if !self.recording {
                self.recording = true;
                self.send(Cmd::Record(Box::new(Recording::new(secs))));
                self.say(format!("Sprich jetzt, {secs:.0} Sekunden lang. Danach hörst du genau, was bei den anderen ankommt."))
            },
            Msg::SaveRecording(p) => if let Some(r) = &self.last_rec { let m = match decode::write_wav(&p, r) { Ok(()) => format!("Gespeichert: {}", p.display()), Err(e) => format!("Speichern fehlgeschlagen: {e}") }; self.say(m) },
            Msg::SetupDone => { self.cfg.setup_done = true; self.changed() }
            Msg::Quit => {}
        }
    }
}

/// Stimmen fürs Stream Deck. `id` bleibt beim Umbenennen gleich. Ältere Tasten kennen nur den Namen: Für sie stehen
/// frühere Namen am Ende noch einmal in der Liste (`alias`), solange keine andere Stimme so heißt.
fn voices(presets: &[Preset]) -> Vec<serde_json::Value> {
    let mut v: Vec<_> = presets.iter().enumerate().map(|(i, p)| serde_json::json!({ "i": i, "id": p.key_id(), "name": p.name, "off": p.builtin == Some(0) })).collect();
    for (i, p) in presets.iter().enumerate() {
        for n in p.old_names() {
            if !v.iter().any(|x| x["name"] == n.as_str()) { v.push(serde_json::json!({ "i": i, "id": p.key_id(), "name": n, "off": p.builtin == Some(0), "alias": true })) }
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Kompletter Ablauf ohne echtes Gerät: Import, Tastenbelegung, Wechsel, Speichern.
    #[test]
    fn ablauf() {
        let root = std::env::temp_dir().join(format!("sbcore{}", std::process::id()));
        let paths = { std::fs::create_dir_all(&root).unwrap(); for d in ["sounds", "songs", "tools", "tmp"] { std::fs::create_dir_all(root.join(d)).unwrap() } Paths { root: root.clone() } };
        let wav = root.join("Hupe.wav");
        let data: Vec<f32> = (0..48_000).map(|i| 0.3 * (i as f32 * 0.06).sin()).collect();
        decode::write_wav(&wav, &data).unwrap();
        let (vt, vr) = mpsc::channel();
        let (tx, live) = start(paths.clone(), false, move |v| { let _ = vt.send(v); });
        let wait = |f: &dyn Fn(&View) -> bool| { let t = Instant::now(); loop { if let Ok(v) = vr.recv_timeout(Duration::from_secs(5)) { if f(&v) { return v } } assert!(t.elapsed() < Duration::from_secs(8), "Zeit überschritten") } };
        tx.send(Msg::Import(vec![wav, root.join("fehlt.mp3")])).unwrap();
        let v = wait(&|v| v.cfg.sounds.len() == 1 && !v.busy);
        let id = v.cfg.sounds[0].id;
        assert_eq!(v.cfg.sounds[0].name, "Hupe");
        let f1 = Key { vk: 0x70, ..Default::default() };
        tx.send(Msg::Capture(Some(Target::Sound(id)))).unwrap();
        tx.send(Msg::Key(f1)).unwrap();
        wait(&|v| v.cfg.sounds[0].key == Some(f1) && v.capture.is_none());
        // Taste wandert zur neuen Funktion
        tx.send(Msg::Capture(Some(Target::Stop))).unwrap();
        tx.send(Msg::Key(f1)).unwrap();
        wait(&|v| v.cfg.key_stop == Some(f1) && v.cfg.sounds[0].key.is_none());
        tx.send(Msg::Preset(1)).unwrap();
        wait(&|v| v.cfg.preset == 1);
        // Auch mitgelieferte Stimmen lassen sich umbenennen; Zurücksetzen gilt nur dem Klang
        tx.send(Msg::RenamePreset(1, "  Erpresser ".into())).unwrap();
        tx.send(Msg::Param(Param::Pitch, -9.0)).unwrap();
        wait(&|v| v.cfg.presets[1].name == "Erpresser" && v.cfg.presets[1].pitch == -9.0);
        tx.send(Msg::RenamePreset(1, "  ".into())).unwrap();
        tx.send(Msg::ResetPreset(1)).unwrap();
        let v = wait(&|v| v.cfg.presets[1].pitch == -5.0);
        assert_eq!((v.cfg.presets[1].name.as_str(), v.cfg.presets[1].builtin), ("Erpresser", Some(1)));
        // Stream Deck: Kennung bleibt, alte Namen führen weiter zur selben Stimme
        let deck = voices(&v.cfg.presets);
        let find = |n: &str| deck.iter().find(|x| x["name"] == n).map(|x| (x["i"].as_u64().unwrap(), x["id"].as_str().unwrap().to_string()));
        for n in ["Erpresser", "Krimi", "Krimi 1"] { assert_eq!(find(n), Some((1, "b1".into())), "{n}") }
        assert_eq!((find("Krimi Metall"), find("Krimi Digital")), (Some((2, "b8".into())), None));
        for n in ["Krimi Normal", "Krimi Normal weiblich"] { assert_eq!(find(n), Some((3, "b10".into())), "{n}") }
        for n in ["Krimi Telefon", "Krimi Telefon weiblich"] { assert_eq!(find(n), Some((4, "b9".into())), "{n}") }
        // Umsortieren: dieselbe Stimme bleibt gewählt, das Stream Deck findet sie über die Kennung am neuen Platz
        let order = |v: &View| v.cfg.presets.iter().map(|p| p.key_id()).collect::<Vec<_>>();
        tx.send(Msg::MovePreset(1, 5)).unwrap();
        let v = wait(&|v| v.cfg.preset == 5);
        assert_eq!(order(&v), ["b0", "b8", "b10", "b9", "b2", "b1", "b3", "b4", "b5", "b6"]);
        assert_eq!(voices(&v.cfg.presets).iter().find(|x| x["id"] == "b1").unwrap()["i"], 5);
        tx.send(Msg::MovePreset(2, 99)).unwrap();
        tx.send(Msg::MovePreset(5, 1)).unwrap();
        let v = wait(&|v| v.cfg.preset == 1);
        assert_eq!(order(&v), ["b0", "b1", "b8", "b10", "b9", "b2", "b3", "b4", "b5", "b6"]);
        tx.send(Msg::Link("kein link".into())).unwrap();
        wait(&|v| v.link.contains("https://"));
        tx.send(Msg::Mute).unwrap();
        wait(&|v| v.muted);
        // Umschalten bei laufendem Sound: nur stoppen, kein neuer Start (der würde ohne Gerät melden)
        live.playing.lock().unwrap().push(Playing { sound: id, frames: 1, status: Arc::default(), voice: 99 });
        tx.send(Msg::ToggleSound(id)).unwrap();
        tx.send(Msg::StopSound(id)).unwrap();
        tx.send(Msg::Mute).unwrap();
        let v = wait(&|v| !v.muted);
        assert!(!v.message.contains("Kein Audiogerät"), "Umschalten hat neu gestartet statt zu stoppen");
        live.playing.lock().unwrap().clear();
        // Ohne Gerät: klare Meldung statt hängender Wiedergabe
        tx.send(Msg::Play(id)).unwrap();
        wait(&|v| v.message.contains("Kein Audiogerät"));
        assert!(live.playing.lock().unwrap().is_empty());
        // ohne laufenden Sound startet Umschalten ihn (hier ohne Gerät: die Meldung)
        tx.send(Msg::ToggleSound(id)).unwrap();
        wait(&|v| v.message.contains("Kein Audiogerät"));
        tx.send(Msg::Quit).unwrap();
        assert!(wait_done(), "Beenden wartet auf das Sichern");
        let c = Config::load(&paths);
        assert_eq!((c.preset, c.key_stop, c.sounds.len()), (1, Some(f1), 1));
        // Beschädigte Einstellungen werden aufgehoben, der letzte gute Stand kommt zurück
        std::fs::write(paths.config(), "{kaputt").unwrap();
        assert_eq!(Config::load(&paths).sounds.len(), 1);
        assert!(paths.config().with_extension("defekt.json").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Titelliste voll: Decoy fragt, löscht nie von selbst und erst dann, wenn der neue Titel wirklich da ist.
    #[cfg(unix)]
    #[test]
    fn titel_auswahl_wenn_voll() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("sbvoll{}", std::process::id()));
        for d in ["sounds", "songs", "tools", "tmp"] { std::fs::create_dir_all(root.join(d)).unwrap() }
        let paths = Paths { root: root.clone() };
        decode::write_wav(&root.join("lied.wav"), &vec![0.1; 48_000]).unwrap();
        // Lader nachgestellt: legt die Datei dort ab, wo der echte sie ablegen würde; Links mit „kaputt“ scheitern
        std::fs::write(root.join("tools/yt-dlp"), format!("#!/bin/sh\nwhile [ $# -gt 0 ]; do case \"$1\" in -o) o=\"$2\";; *kaputt*) echo unavailable >&2; exit 1;; esac; shift; done\ncp '{}' \"${{o%.*}}.wav\"\necho Neu\necho 1\n", root.join("lied.wav").display())).unwrap();
        std::fs::set_permissions(root.join("tools/yt-dlp"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(root.join("tools/qjs"), "").unwrap();
        let mut c = Config::default();
        c.songs = (1..=19).map(|id| { std::fs::write(paths.song(id), "x").unwrap(); Song { id, title: format!("Titel {id}"), source: format!("https://a.b/{id}"), seconds: 1.0 } }).collect();
        c.next_id = 20;
        c.save(&paths).unwrap();
        let (vt, vr) = mpsc::channel();
        let (tx, _live) = start(paths.clone(), false, move |v| { let _ = vt.send(v); });
        let wait = |f: &dyn Fn(&View) -> bool| { let t = Instant::now(); loop { if let Ok(v) = vr.recv_timeout(Duration::from_secs(5)) { if f(&v) { return v } } assert!(t.elapsed() < Duration::from_secs(8), "Zeit überschritten") } };
        let ids = |v: &View| v.cfg.songs.iter().map(|s| s.id).collect::<Vec<_>>();
        // Nummer 20 passt noch, ohne Frage
        tx.send(Msg::Link("https://a.b/zwanzig".into())).unwrap();
        let v = wait(&|v| v.cfg.songs.len() == 20 && !v.linking);
        assert!(v.full.is_none() && v.cfg.songs[0].title == "Neu");
        // Nummer 21: Frage statt Löschen
        tx.send(Msg::Link("https://a.b/neu".into())).unwrap();
        let v = wait(&|v| v.full.is_some());
        assert_eq!((v.full.as_deref(), v.cfg.songs.len(), v.linking), (Some("https://a.b/neu"), 20, false));
        // Nichts oder Unbekanntes gewählt: die Frage bleibt. Abbrechen: alles bleibt
        tx.send(Msg::MakeRoom(vec![])).unwrap();
        tx.send(Msg::MakeRoom(vec![999])).unwrap();
        assert_eq!(wait(&|v| v.full.is_some()).cfg.songs.len(), 20);
        tx.send(Msg::LinkCancel).unwrap();
        assert_eq!(wait(&|v| v.full.is_none()).cfg.songs.len(), 20);
        // Download scheitert: gewählte Titel sind noch da
        tx.send(Msg::Link("https://a.b/kaputt".into())).unwrap();
        tx.send(Msg::MakeRoom(vec![3, 7])).unwrap();
        let v = wait(&|v| v.link.contains("alle noch da") && v.full.is_none() && !v.linking && v.link.contains("verfügbar"));
        assert!(v.cfg.songs.len() == 20 && paths.song(3).exists() && paths.song(7).exists());
        // Mehrere gewählt: genau die verschwinden, der neue steht oben
        tx.send(Msg::Link("https://a.b/neu".into())).unwrap();
        tx.send(Msg::MakeRoom(vec![3, 7, 19])).unwrap();
        let v = wait(&|v| v.cfg.songs.len() == 18 && !v.linking);
        assert_eq!((v.cfg.songs[0].title.as_str(), v.cfg.songs[0].source.as_str()), ("Neu", "https://a.b/neu"));
        for i in 1..=19 { assert_eq!(ids(&v).contains(&i), ![3, 7, 19].contains(&i)); assert_eq!(paths.song(i).exists(), ids(&v).contains(&i)); }
        tx.send(Msg::Quit).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(Config::load(&paths).songs.len(), 18);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Rennen (Umschalt) und Ducken (Strg) stören F-Tasten nicht, Schreibtasten bleiben genau, eigene Kombinationen gehen vor.
    #[test]
    fn tasten_mit_umschalt() {
        let root = std::env::temp_dir().join(format!("sbtasten{}", std::process::id()));
        for d in ["sounds", "songs", "tools", "tmp"] { std::fs::create_dir_all(root.join(d)).unwrap() }
        let (f5, k) = (Key { vk: 0x74, ..Default::default() }, Key { vk: 0x4B, ..Default::default() });
        let mut c = Config::default();
        c.key_mute = Some(f5);
        c.presets[1].key = Some(k);
        c.presets[2].key = Some(Key { ctrl: true, ..f5 });
        c.save(&Paths { root: root.clone() }).unwrap();
        let (vt, vr) = mpsc::channel();
        let (tx, _l) = start(Paths { root: root.clone() }, false, move |v| { let _ = vt.send(v); });
        let state = || { std::thread::sleep(Duration::from_millis(150)); vr.try_iter().last().map(|v: View| (v.muted, v.cfg.preset)) };
        state();
        tx.send(Msg::Key(Key { shift: true, ..f5 })).unwrap();
        assert!(state().unwrap().0, "Umschalt + F5 schaltet stumm");
        tx.send(Msg::Key(Key { ctrl: true, ..f5 })).unwrap();
        assert_eq!(state(), Some((true, 2)), "eigene Kombination geht vor");
        tx.send(Msg::Key(Key { shift: true, ..k })).unwrap();
        tx.send(Msg::Key(Key { alt: true, ..f5 })).unwrap();
        assert!(state().is_none_or(|s| s == (true, 2)), "Schreibtasten und Alt bleiben genau");
        tx.send(Msg::Quit).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        std::fs::remove_dir_all(root).unwrap();
    }
}
