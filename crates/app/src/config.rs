//! Einstellungen und Bibliothek. Alles lokal, eine JSON-Datei.
use engine::{fx::VoiceParams, mixer::Settings};
use serde::{Deserialize, Serialize};
use std::{fs, io::{self, Write}, path::{Path, PathBuf}};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub struct Key { pub vk: u16, #[serde(default)] pub ctrl: bool, #[serde(default)] pub alt: bool, #[serde(default)] pub shift: bool }
impl Key {
    /// Taste, mit der man nichts schreibt: F1 bis F24, Ziffernblock, Pause, Rollen, Medientasten
    pub fn plain(&self) -> bool { matches!(self.vk, 0x70..=0x87 | 0x60..=0x6F | 0x13 | 0x91 | 0xB0..=0xB3) }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Sound { pub id: u32, pub name: String, #[serde(default)] pub page: String, #[serde(default)] pub db: f32, #[serde(default)] pub key: Option<Key>,
    #[serde(default)] pub seconds: f32 }

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Song { pub id: u32, pub title: String, #[serde(default)] pub source: String, pub seconds: f32 }

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Preset { pub name: String, pub key: Option<Key>, pub pitch: f32, pub formant: f32, pub low_cut: f32, pub high_cut: f32, pub drive: f32,
    pub presence: f32, pub noise: f32, pub squelch: f32, pub rotor: f32, pub compress: f32, pub gain_db: f32,
    pub body: f32, pub horn: f32, pub space: f32, pub mask: f32, pub device: f32,
    /// Art des Stimmverzerrers (0 Schnarren, 1 Digitalchip, 2 Gehäuse)
    pub device_kind: u8,
    /// Für weibliche Stimmen: hohe Stimmen zuerst in die Männerlage holen
    pub female: bool,
    /// Mitgeliefert: lässt sich umbenennen, anpassen und zurücksetzen, aber nicht löschen
    pub builtin: Option<u8>,
    /// Feste Nummer eigener Stimmen, damit Stream-Deck-Tasten auch nach dem Umbenennen passen (0 = noch keine)
    pub uid: u32 }
impl Default for Preset { fn default() -> Self { Self::from("", VoiceParams::CLEAN) } }
impl Preset {
    pub fn from(name: &str, p: VoiceParams) -> Self {
        Self { name: name.into(), key: None, pitch: p.pitch, formant: p.formant, low_cut: p.low_cut, high_cut: p.high_cut, drive: p.drive, presence: p.presence,
               noise: p.noise, squelch: p.squelch, rotor: p.rotor, compress: p.compress, gain_db: p.gain_db, body: p.body, horn: p.horn, space: p.space, mask: p.mask, device: p.device, device_kind: p.device_kind, female: p.female, builtin: None, uid: 0 }
    }
    pub fn params(&self) -> VoiceParams {
        let c = |v: f32, a: f32, b: f32| if v.is_finite() { v.clamp(a, b) } else { a.max(0.0) };
        VoiceParams { pitch: c(self.pitch, -12.0, 12.0), formant: c(self.formant, -8.0, 8.0), low_cut: c(self.low_cut, 0.0, 2000.0),
            high_cut: if self.high_cut <= 0.0 { 0.0 } else { c(self.high_cut, 1200.0, 16000.0) }, drive: c(self.drive, 0.0, 1.0), presence: c(self.presence, 0.0, 1.0),
            noise: c(self.noise, 0.0, 1.0), squelch: c(self.squelch, 0.0, 1.0), rotor: c(self.rotor, 0.0, 1.0), compress: c(self.compress, 0.0, 1.0), gain_db: c(self.gain_db, -12.0, 12.0),
            body: c(self.body, 0.0, 1.0), horn: c(self.horn, 0.0, 1.0), space: c(self.space, 0.0, 1.0), mask: c(self.mask, 0.0, 1.0), device: c(self.device, 0.0, 1.0), device_kind: self.device_kind.min(2), female: self.female }
    }
    /// Feste Kennung fürs Stream Deck, unabhängig vom Namen
    pub fn key_id(&self) -> String { match self.builtin { Some(b) => format!("b{b}"), None => format!("c{}", self.uid) } }
    /// Namen, unter denen eine mitgelieferte Stimme früher oder ab Werk hieß: Ältere Stream-Deck-Tasten merken sich nur den Namen.
    /// „Krimi Telefon“ und „Krimi Normal“ hießen kurz 1 und 8, heute heißen 9 und 10 so; diese Namen gehören darum nur noch denen.
    pub fn old_names(&self) -> Vec<String> {
        let mut v: Vec<String> = match self.builtin { Some(1) => vec!["Krimi".into()], Some(8) => vec!["Krimi Metall".into()],
            Some(9) => vec!["Krimi Telefon weiblich".into()], Some(10) => vec!["Krimi Normal weiblich".into()], _ => vec![] };
        v.extend(self.builtin.and_then(Self::builtin).map(|p| p.name));
        v
    }
    /// Mitgelieferte Stimmen in der Reihenfolge der Anzeige. Die Nummer bleibt fest, auch wenn neue dazukommen
    /// oder welche wegfallen (7 war „Krimi Digital“ und wird nicht neu vergeben).
    pub fn builtins() -> Vec<Self> {
        [(0, "Klar", VoiceParams::CLEAN), (1, "Krimi 1", VoiceParams::CRIME), (8, "Krimi 2", VoiceParams::CRIME_METAL),
         (10, "Krimi Normal", VoiceParams::CRIME_METAL_FEMALE), (9, "Krimi Telefon", VoiceParams::CRIME_FEMALE),
         (2, "Heller", VoiceParams::BRIGHT), (3, "Dunkler", VoiceParams::DARK),
         (4, "Megafon", VoiceParams::MEGAPHONE), (5, "Funkgerät", VoiceParams::RADIO), (6, "Helikopter", VoiceParams::HELI)]
            .into_iter().map(|(i, n, p)| Self { builtin: Some(i), ..Self::from(n, p) }).collect()
    }
    /// Die mitgelieferte Stimme mit dieser Nummer, frisch
    pub fn builtin(id: u8) -> Option<Self> { Self::builtins().into_iter().find(|p| p.builtin == Some(id)) }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub mic: Option<String>, pub headphones: Option<String>, pub cable: Option<String>,
    pub mic_db: f32, pub music_db: f32, pub sounds_db: f32, pub monitor_db: f32,
    /// Musik nur im eigenen Kopfhörer lauter oder leiser
    pub music_me_db: f32,
    /// Mithören als Spiegel: genau das hören, was die anderen hören
    pub self_listen: bool,
    /// Echo vom eigenen Kopfhörer aus dem Mikrofon herausrechnen
    pub echo: bool,
    /// Störgeräusche entfernen, ohne Sprache stumm
    pub gate: bool, pub auto_level: bool,
    pub reverb: f32, pub reverb_size: f32, pub duck: bool,
    /// Feinkorrektur aus der Messung zum automatisch ermittelten Weg Kopfhörer → Mikrofon (Samples), None = nicht gemessen
    pub sync: Option<f32>,
    pub sounds: Vec<Sound>, pub songs: Vec<Song>, pub presets: Vec<Preset>,
    pub key_stop: Option<Key>, pub key_mute: Option<Key>, pub key_music: Option<Key>,
    pub preset: usize, pub light: bool, pub setup_done: bool, pub close_to_tray: bool, pub next_id: u32,
    /// Stand der mitgelieferten Stimmen und der Link-Zwischenspeicher, für Aktualisierungen
    #[serde(default)] pub version: u32,
}
/// 2: Stimmen neu abgestimmt, Links ohne Übersteuern eingelesen
/// 3: Takt-Ausgleich läuft automatisch, eine Messung ist nur noch Feinkorrektur
/// 4: Megafon wieder wie in 0.1.1, dazu Hall im Freien; Klar ist „Ohne Effekt“ und hat keine eigenen Einstellungen mehr
/// 5: Musik macht in den Mitten Platz, Brustton und Verdichtung umgerechnet
/// 6: Krimi ganz neu gebaut (voll, verständlich), dazu Krimi Digital und Krimi Metall direkt dahinter
/// 7: Krimi heißt Krimi Telefon, Krimi Metall heißt Krimi Normal, Krimi Digital entfällt; beide gibt es auch für weibliche Stimmen
/// 8: Krimi 1 und Krimi 2 (vorher Telefon und Normal), die weiblichen Fassungen heißen Krimi Telefon und Krimi Normal; neue Reihenfolge
pub const VERSION: u32 = 8;
impl Default for Config {
    fn default() -> Self {
        let s = Settings::default();
        Self { mic: None, headphones: None, cable: None, mic_db: s.mic_db, music_db: s.music_db, sounds_db: s.sounds_db, monitor_db: s.monitor_db, music_me_db: s.music_me_db,
            self_listen: false, echo: true, gate: true, auto_level: true, reverb: 0.0, reverb_size: 0.5, duck: true, sync: None,
            sounds: vec![], songs: vec![], presets: Preset::builtins(),
            key_stop: None, key_mute: None, key_music: None, preset: 0, light: false, setup_done: false, close_to_tray: true, next_id: 1, version: VERSION }
    }
}
impl Config {
    pub fn settings(&self, mic_mute: bool) -> Settings {
        Settings { mic_db: self.mic_db, music_db: self.music_db, sounds_db: self.sounds_db, monitor_db: self.monitor_db, music_me_db: self.music_me_db, mic_mute, self_listen: self.self_listen, echo: self.echo,
            gate: self.gate, auto_level: self.auto_level, reverb: self.reverb, reverb_size: self.reverb_size,
            duck_db: if self.duck { 8.0 } else { 0.0 }, sync: self.sync.unwrap_or(0.0) }
    }
    /// Mitgelieferte Stimmen auf den neuen Klang bringen (Tasten bleiben) und Link-Titel neu laden lassen,
    /// weil ältere Fassungen laute Musik beim Einlesen übersteuert haben.
    fn upgrade(&mut self, p: &Paths) {
        if self.version < 2 {
            for x in self.presets.iter_mut() {
                if let Some(n) = x.builtin.and_then(Preset::builtin) { *x = Preset { key: x.key, ..n } }
            }
            for s in self.songs.drain(..) { let _ = fs::remove_file(p.song(s.id)); }
        }
        // Frühere Messungen enthielten den ganzen Weg; jetzt misst die App den selbst, die alte Zahl passt nicht mehr
        if self.version < 3 { self.sync = None }
        if self.version < 4 {
            for x in self.presets.iter_mut().filter(|x| matches!(x.builtin, Some(0) | Some(1) | Some(4))) {
                if let Some(n) = x.builtin.and_then(Preset::builtin) { *x = Preset { key: x.key, ..n } }
            }
        }
        // Musik macht jetzt in den Mitten Platz statt nur leiser zu werden; das soll gleich an sein
        if self.version < 5 {
            self.duck = true;
            // Brustton und Verdichtung wirken jetzt bei jedem Effekt; die mitgelieferten Werte sind so umgerechnet,
            // dass die Effekte gleich klingen. Nur unverstellte Werte werden ersetzt, eigene bleiben.
            let old: [(u8, f32, f32, f32); 4] = [(1, 0.7, 0.35, 0.0), (3, 0.25, 0.6, 0.0), (5, 0.8, 0.0, 0.0), (6, 0.85, 0.0, 0.0)];
            for x in self.presets.iter_mut() {
                let Some((_, c, b, g)) = old.iter().find(|o| Some(o.0) == x.builtin).copied() else { continue };
                let Some(n) = x.builtin.and_then(Preset::builtin) else { continue };
                if x.compress == c { x.compress = n.compress }
                if x.body == b { x.body = n.body }
                if x.gain_db == g { x.gain_db = n.gain_db }
            }
        }
        // Krimi ist ein anderer Klang geworden (voll statt Telefon, verständlich): ganz neu, Taste bleibt.
        // Dazu die zwei weiteren Arten direkt hinter Krimi; die gewählte Stimme bleibt dieselbe.
        if self.version < 6 {
            for x in self.presets.iter_mut().filter(|x| x.builtin == Some(1)) { if let Some(n) = Preset::builtin(1) { *x = Preset { key: x.key, ..n } } }
            let at = self.presets.iter().position(|x| x.builtin == Some(1)).map(|i| i + 1).unwrap_or(self.presets.len());
            let add: Vec<Preset> = [7, 8].into_iter().filter(|b| !self.presets.iter().any(|x| x.builtin == Some(*b))).filter_map(Preset::builtin).collect();
            if self.preset >= at { self.preset += add.len() }
            for (k, x) in add.into_iter().enumerate() { self.presets.insert(at + k, x) }
        }
        // Neue Namen und die weiblichen Fassungen direkt dahinter. Klang, eigene Einstellungen und Tasten bleiben,
        // ebenso die gewählte Stimme; war es Krimi Digital, gilt danach Krimi Telefon.
        if self.version < 7 {
            let (chosen, mut sel) = (self.preset, None);
            let old = std::mem::take(&mut self.presets);
            let has = |b: u8| old.iter().any(|x| x.builtin == Some(b));
            let (has9, has10) = (has(9), has(10));
            for (i, mut x) in old.into_iter().enumerate() {
                if x.builtin == Some(7) { continue }
                match x.builtin {
                    Some(1) if x.name == "Krimi" => x.name = "Krimi Telefon".into(),
                    Some(8) if x.name == "Krimi Metall" => x.name = "Krimi Normal".into(),
                    _ => {}
                }
                if i == chosen { sel = Some(self.presets.len()) }
                let more = match x.builtin { Some(1) if !has9 => Preset::builtin(9), Some(8) if !has10 => Preset::builtin(10), _ => None };
                self.presets.push(x);
                self.presets.extend(more);
            }
            self.preset = sel.or_else(|| self.presets.iter().position(|x| x.builtin == Some(1))).unwrap_or(0);
        }
        // Neue Namen und Reihenfolge. Selbst vergebene Namen, Klang, Tasten und die gewählte Stimme bleiben.
        if self.version < 8 {
            for x in self.presets.iter_mut() {
                let new = match (x.builtin, x.name.as_str()) {
                    (Some(1), "Krimi Telefon") => "Krimi 1", (Some(8), "Krimi Normal") => "Krimi 2",
                    (Some(9), "Krimi Telefon weiblich") => "Krimi Telefon", (Some(10), "Krimi Normal weiblich") => "Krimi Normal",
                    _ => continue,
                };
                x.name = new.into();
            }
            // Nur diese sechs tauschen untereinander die Plätze, alle anderen stehen, wo sie standen
            const ORDER: [u8; 6] = [1, 8, 10, 9, 2, 3];
            let rank = |x: &Preset| ORDER.iter().position(|o| Some(*o) == x.builtin);
            let slots: Vec<usize> = (0..self.presets.len()).filter(|&i| rank(&self.presets[i]).is_some()).collect();
            let mut from = slots.clone();
            from.sort_by_key(|&i| rank(&self.presets[i]));
            let moved: Vec<Preset> = from.iter().map(|&i| self.presets[i].clone()).collect();
            for (&to, x) in slots.iter().zip(moved) { self.presets[to] = x }
            if let Some(k) = from.iter().position(|&i| i == self.preset) { self.preset = slots[k] }
        }
        self.version = VERSION;
    }
    /// Stimme an einen anderen Platz schieben, die dazwischen rücken auf. Gewählt bleibt dieselbe Stimme.
    pub fn move_preset(&mut self, from: usize, to: usize) {
        if from == to || from.max(to) >= self.presets.len() { return }
        let p = self.presets.remove(from);
        self.presets.insert(to, p);
        let s = self.preset;
        self.preset = if s == from { to } else if from < s && s <= to { s - 1 } else if to <= s && s < from { s + 1 } else { s };
    }
    pub fn new_id(&mut self) -> u32 { let i = self.next_id; self.next_id += 1; i }
    pub fn load(p: &Paths) -> Self {
        let f = p.config();
        let read = |f: &Path| fs::read(f).ok().and_then(|b| serde_json::from_slice::<Config>(&b).ok());
        let mut c = if !f.exists() { Self::default() } else {
            match read(&f) {
                // Lesbarer Stand: als Sicherung aufheben, falls die Datei einmal beschädigt wird (Stromausfall, volle Platte)
                Some(c) => { let _ = fs::copy(&f, p.backup()); Self::ready(c, p) }
                None => {
                    // Beschädigte Datei aufheben statt überschreiben, dann den letzten guten Stand nehmen
                    let _ = fs::rename(&f, f.with_extension("defekt.json"));
                    read(&p.backup()).map(|c| Self::ready(c, p)).unwrap_or_default()
                }
            }
        };
        // Neue Nummern nie auf vorhandene Dateien legen, auch wenn die Einstellungen neu beginnen
        c.next_id = c.next_id.max(p.highest_id().saturating_add(1));
        c
    }
    /// Gelesene Einstellungen auf den heutigen Stand bringen
    fn ready(mut c: Self, p: &Paths) -> Self {
        if c.presets.is_empty() { c.presets = Preset::builtins() }
        if c.version < VERSION { c.upgrade(p) }
        c.next_id = c.next_id.max(1 + c.sounds.iter().map(|s| s.id).chain(c.songs.iter().map(|s| s.id)).chain(c.presets.iter().map(|p| p.uid)).max().unwrap_or(0));
        for i in 0..c.presets.len() { if c.presets[i].builtin.is_none() && c.presets[i].uid == 0 { c.presets[i].uid = c.new_id() } }
        c
    }
    pub fn save(&self, p: &Paths) -> io::Result<()> {
        let f = p.config();
        let t = f.with_extension("tmp");
        // Erst ganz auf der Platte, dann tauschen: auch nach einem Stromausfall gibt es immer einen vollständigen Stand
        let mut o = fs::File::create(&t)?;
        o.write_all(serde_json::to_string_pretty(self)?.as_bytes())?;
        o.sync_all()?;
        drop(o);
        fs::rename(t, f)
    }
}

#[derive(Clone)]
pub struct Paths { pub root: PathBuf }
impl Paths {
    pub fn new() -> io::Result<Self> {
        let base = if let Some(d) = std::env::var_os("SOUNDBOARD_DIR") { PathBuf::from(d) }
            else if cfg!(windows) { PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("Soundboard") }
            else { PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library/Application Support/Soundboard") };
        let p = Self { root: base };
        for d in ["sounds", "songs", "tools", "tmp"] { fs::create_dir_all(p.root.join(d))?; }
        // Reste eines abgebrochenen Imports
        for e in fs::read_dir(p.root.join("tmp"))?.flatten() { let _ = fs::remove_file(e.path()); }
        Ok(p)
    }
    pub fn config(&self) -> PathBuf { self.root.join("config.json") }
    pub fn backup(&self) -> PathBuf { self.root.join("config.sicherung.json") }
    /// Höchste Nummer unter den gespeicherten Sounds und Titeln
    fn highest_id(&self) -> u32 {
        ["sounds", "songs"].iter().filter_map(|d| fs::read_dir(self.root.join(d)).ok()).flatten().flatten()
            .filter_map(|e| e.path().file_stem()?.to_str()?.parse::<u32>().ok()).max().unwrap_or(0)
    }
    pub fn sound(&self, id: u32) -> PathBuf { self.root.join("sounds").join(format!("{id}.sbc")) }
    pub fn song(&self, id: u32) -> PathBuf { self.root.join("songs").join(format!("{id}.sbc")) }
    pub fn tools(&self) -> PathBuf { self.root.join("tools") }
    pub fn tmp(&self) -> PathBuf { self.root.join("tmp") }
}
pub fn stem(p: &Path) -> String { p.file_stem().map(|s| s.to_string_lossy().trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "Sound".into()) }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn beschaedigte_einstellungen_kommen_aus_der_sicherung() {
        let root = std::env::temp_dir().join(format!("sb-config-sicherung{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for d in ["sounds", "songs"] { fs::create_dir_all(root.join(d)).unwrap(); }
        let p = Paths { root };
        let mut c = Config::default();
        c.music_db = -7.0;
        c.save(&p).unwrap();
        assert_eq!(Config::load(&p).music_db, -7.0);
        // Stromausfall beim Schreiben: leere Datei, Nullen oder halber Text
        for bad in [&b""[..], &[0u8; 64], b"{\"music_db\":", &[0xff, 0xfe, 0x00]] {
            fs::write(p.config(), bad).unwrap();
            assert_eq!(Config::load(&p).music_db, -7.0);
            assert!(p.config().with_extension("defekt.json").exists());
            c.save(&p).unwrap();
        }
        // Ganz ohne lesbaren Stand: neue Nummern überschreiben keine vorhandenen Dateien
        fs::write(p.sound(41), b"x").unwrap();
        fs::write(p.config(), "{").unwrap();
        fs::remove_file(p.backup()).unwrap();
        assert_eq!(Config::load(&p).next_id, 42);
        fs::remove_dir_all(&p.root).unwrap();
    }
    #[test]
    fn alte_einstellungen_bekommen_neue_stimmen() {
        let root = std::env::temp_dir().join("sb-config-upgrade");
        let _ = fs::remove_dir_all(&root);
        for d in ["sounds", "songs"] { fs::create_dir_all(root.join(d)).unwrap(); }
        let p = Paths { root };
        fs::write(p.song(7), b"alt").unwrap();
        // Stand von 0.1.1: Dunkler mit altem Klang und Taste, ein geladener Titel, kein Versionsfeld
        fs::write(p.config(), r#"{"presets":[{"name":"Klar","builtin":0},{"name":"Dunkler","pitch":-4.0,"formant":-2.0,"key":{"vk":112},"builtin":3},
            {"name":"Meine","pitch":2.0}],"songs":[{"id":7,"title":"Alt","seconds":3.0}],"next_id":8}"#).unwrap();
        let c = Config::load(&p);
        assert_eq!(c.version, VERSION);
        let find = |c: &Config, n: &str| c.presets.iter().position(|x| x.name == n).unwrap();
        let d = &c.presets[find(&c, "Dunkler")];
        assert_eq!((d.pitch, d.body, d.key.map(|k| k.vk)), (VoiceParams::DARK.pitch, VoiceParams::DARK.body, Some(112)));
        assert_eq!(c.presets[find(&c, "Meine")].pitch, 2.0, "eigene Stimmen bleiben");
        assert!(c.songs.is_empty() && !p.song(7).exists());
        // Zweites Laden ändert nichts mehr
        c.save(&p).unwrap();
        let mut c2 = Config::load(&p);
        c2.presets[1].pitch = 1.0;
        // Selbst sortierte Reihenfolge bleibt, die gewählte Stimme wandert mit
        c2.preset = 3;
        let mine = c2.presets[3].name.clone();
        c2.move_preset(3, 2);
        c2.save(&p).unwrap();
        let c3 = Config::load(&p);
        assert_eq!((c3.presets[1].pitch, c3.preset, &c3.presets[2].name), (1.0, 2, &mine));
    }
    #[test]
    fn megafon_wieder_wie_frueher() {
        let root = std::env::temp_dir().join("sb-config-upgrade-4");
        let _ = fs::remove_dir_all(&root);
        for d in ["sounds", "songs"] { fs::create_dir_all(root.join(d)).unwrap(); }
        let p = Paths { root };
        // Stand von 0.1.3: Megafon mit Trichter und Taste, Klar verstellt, Krimi angepasst
        fs::write(p.config(), r#"{"version":3,"presets":[{"name":"Klar","builtin":0,"pitch":2.0,"key":{"vk":116}},{"name":"Krimi","builtin":1,"pitch":-5.0,"key":{"vk":118}},
            {"name":"Megafon","builtin":4,"horn":1.0,"low_cut":600.0,"key":{"vk":117}}]}"#).unwrap();
        let c = Config::load(&p);
        assert_eq!((c.presets[0].params(), c.presets[0].key.map(|k| k.vk)), (VoiceParams::CLEAN, Some(116)));
        assert_eq!((c.presets[1].params(), c.presets[1].key.map(|k| k.vk)), (VoiceParams::CRIME, Some(118)), "Krimi ganz neu, Taste bleibt");
        // dahinter die Krimi-Arten, die später dazukamen
        assert_eq!((c.presets[5].params(), c.presets[5].key.map(|k| k.vk)), (VoiceParams::MEGAPHONE, Some(117)));
        assert_eq!(VoiceParams::MEGAPHONE.horn, 0.0);
        assert!(c.duck, "Musik macht beim Update Platz für die Stimme");
        assert_eq!(c.presets[1].body, VoiceParams::CRIME.body, "Brustton auf die neue Wirkung umgerechnet");
    }
    #[test]
    fn krimi_wird_beim_update_neu() {
        let root = std::env::temp_dir().join("sb-config-upgrade-6");
        let _ = fs::remove_dir_all(&root);
        for d in ["sounds", "songs"] { fs::create_dir_all(root.join(d)).unwrap(); }
        let p = Paths { root };
        // Stand von 0.1.6: alter Krimi mit Taste, eigene Stimme bleibt unberührt
        fs::write(p.config(), r#"{"version":5,"presets":[{"name":"Klar","builtin":0},{"name":"Krimi","builtin":1,"pitch":-7.0,"low_cut":260.0,"high_cut":3600.0,"mask":1.0,"device":0.7,"key":{"vk":118}},
            {"name":"Meine","pitch":-3.0,"device":0.5}],"preset":2}"#).unwrap();
        let c = Config::load(&p);
        assert_eq!((c.presets[1].params(), c.presets[1].key.map(|k| k.vk)), (VoiceParams::CRIME, Some(118)));
        // die weiteren Krimi-Arten stehen direkt dahinter, die eigene Stimme rückt nach
        assert_eq!((c.presets[2].params(), c.presets[2].name.as_str()), (VoiceParams::CRIME_METAL, "Krimi 2"));
        assert_eq!((c.presets[4].params(), c.presets[4].name.as_str()), (VoiceParams::CRIME_FEMALE, "Krimi Telefon"));
        assert_eq!((c.presets[5].pitch, c.presets[5].device), (-3.0, 0.5));
        assert_eq!(c.preset, 5, "die eigene Stimme bleibt gewählt");
    }
    /// Stand von 0.1.15: neue Namen, Digital weg, weibliche Fassungen dazu. Einstellungen, Tasten und Wahl bleiben.
    #[test]
    fn krimi_umbenannt_und_weiblich_dazu() {
        let root = std::env::temp_dir().join(format!("sb-config-upgrade-7-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for d in ["sounds", "songs"] { fs::create_dir_all(root.join(d)).unwrap(); }
        let p = Paths { root };
        let file = |sel: usize| format!(r#"{{"version":6,"preset":{sel},"next_id":5,"presets":[{{"name":"Klar","builtin":0}},
            {{"name":"Krimi","builtin":1,"pitch":-4.0,"formant":-2.5,"mask":1.0,"device":0.3,"key":{{"vk":118}}}},
            {{"name":"Krimi Digital","builtin":7,"device_kind":1,"mask":1.0,"key":{{"vk":119}}}},
            {{"name":"Krimi Metall","builtin":8,"pitch":-5.0,"device_kind":2,"mask":1.0,"key":{{"vk":120}}}},
            {{"name":"Heller","builtin":2,"pitch":4.0}},{{"name":"Digital 2","pitch":-5.0,"device":0.7,"device_kind":1,"mask":1.0}}]}}"#);
        for (sel, want) in [(0, "Klar"), (1, "Krimi 1"), (2, "Krimi 1"), (3, "Krimi 2"), (4, "Heller"), (5, "Digital 2")] {
            fs::write(p.config(), file(sel)).unwrap();
            let c = Config::load(&p);
            assert_eq!(c.presets.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(),
                ["Klar", "Krimi 1", "Krimi 2", "Krimi Normal", "Krimi Telefon", "Heller", "Digital 2"]);
            assert_eq!(c.presets[c.preset].name, want);
            assert_eq!((c.presets[1].pitch, c.presets[1].device, c.presets[1].key.map(|k| k.vk)), (-4.0, 0.3, Some(118)), "eigene Einstellung und Taste bleiben");
            assert_eq!(c.presets[2].key.map(|k| k.vk), Some(120));
            assert_eq!((c.presets[4].params(), c.presets[3].params()), (VoiceParams::CRIME_FEMALE, VoiceParams::CRIME_METAL_FEMALE));
            assert!(!c.presets[1].params().female && !c.presets[2].params().female, "bisherige Effekte bleiben, wie sie sind");
            assert_eq!(c.presets[6].params().device_kind, 1, "eigene Stimme mit Digitalklang klingt weiter so");
            assert_eq!((c.presets[6].uid, c.next_id), (5, 6), "eigene Stimme bekommt eine feste Nummer");
            // Umbenannt und gespeichert: bleibt so
            let mut c = c;
            c.presets[1].name = "Mein Krimi".into();
            c.save(&p).unwrap();
            let c = Config::load(&p);
            assert_eq!((c.presets.len(), c.presets[1].name.as_str(), c.presets[6].uid), (7, "Mein Krimi", 5));
        }
        fs::remove_dir_all(&p.root).unwrap();
    }
    /// Stand von 0.1.17: Krimi 1 und 2, weibliche Fassungen als Krimi Normal und Telefon, neue Reihenfolge.
    #[test]
    fn krimi_1_und_2_mit_neuer_reihenfolge() {
        let root = std::env::temp_dir().join(format!("sb-config-upgrade-8-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for d in ["sounds", "songs"] { fs::create_dir_all(root.join(d)).unwrap(); }
        let p = Paths { root };
        let old = [("Klar", Some(0)), ("Krimi Telefon", Some(1)), ("Krimi Telefon weiblich", Some(9)), ("Krimi Normal", Some(8)), ("Krimi Normal weiblich", Some(10)),
            ("Heller", Some(2)), ("Dunkler", Some(3)), ("Megafon", Some(4)), ("Funkgerät", Some(5)), ("Helikopter", Some(6)), ("Krimi Normal weiblich 2", None)];
        let new = ["Klar", "Krimi 1", "Krimi 2", "Krimi Normal", "Krimi Telefon", "Heller", "Dunkler", "Megafon", "Funkgerät", "Helikopter", "Krimi Normal weiblich 2"];
        assert_eq!(Preset::builtins().iter().map(|x| x.name.clone()).collect::<Vec<_>>(), new[..10], "neu installiert steht alles genauso");
        for sel in 0..old.len() {
            let mut c = Config { version: 7, preset: sel, ..Config::default() };
            c.presets = old.iter().enumerate().map(|(i, (n, b))| Preset { name: n.to_string(), builtin: *b, uid: if b.is_none() { 77 } else { 0 }, gain_db: 0.1 * i as f32,
                key: Some(Key { vk: 100 + i as u16, ..Key::default() }), ..b.and_then(Preset::builtin).unwrap_or_default() }).collect();
            let before = c.presets.clone();
            // einmal über die Datei, sonst direkt: spart langsamen Prüfrechnern viele Schreibvorgänge
            if sel == 0 { c.save(&p).unwrap(); c = Config::load(&p) } else { c.upgrade(&p) }
            assert_eq!(c.presets.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), new);
            // jede Stimme behält Klang, eigene Einstellung und Taste, gewählt bleibt dieselbe
            for b in &before {
                let n = c.presets.iter().find(|x| x.key_id() == b.key_id()).unwrap();
                assert_eq!((n.params(), n.key), (b.params(), b.key), "{}", b.name);
            }
            assert_eq!(c.presets[c.preset].key_id(), before[sel].key_id());
        }
        // Selbst vergebene Namen bleiben
        let mut c = Config { version: 7, ..Config::default() };
        for x in c.presets.iter_mut().filter(|x| x.builtin == Some(9)) { x.name = "Chefin".into() }
        c.save(&p).unwrap();
        assert_eq!(Config::load(&p).presets.iter().find(|x| x.builtin == Some(9)).unwrap().name, "Chefin");
        fs::remove_dir_all(&p.root).unwrap();
    }
    #[test]
    fn stand_0_1_2_behaelt_titel_und_stimmen() {
        let root = std::env::temp_dir().join("sb-config-upgrade-3");
        let _ = fs::remove_dir_all(&root);
        for d in ["sounds", "songs"] { fs::create_dir_all(root.join(d)).unwrap(); }
        let p = Paths { root };
        fs::write(p.song(3), b"titel").unwrap();
        fs::write(p.config(), r#"{"version":2,"sync":3600.0,"presets":[{"name":"Klar","builtin":0},{"name":"Meine","pitch":2.0}],
            "songs":[{"id":3,"title":"Neu","seconds":3.0}],"next_id":4}"#).unwrap();
        let c = Config::load(&p);
        assert_eq!((c.version, c.sync, c.echo), (VERSION, None, true));
        assert_eq!(c.presets[0].params(), VoiceParams::CLEAN);
        assert_eq!(c.songs.len(), 1);
        assert!(p.song(3).exists());
        assert_eq!(c.presets[1].pitch, 2.0);
    }
}
