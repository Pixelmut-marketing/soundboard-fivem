#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod audio;
mod config;
mod core;
mod hotkeys;
mod links;
mod remote;
mod update;

use crate::core::{Level, Live, Msg, Param, Target, Toggle, View};
use slint::{CloseRequestResponse, ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::{cell::RefCell, collections::HashSet, path::PathBuf, process::Command, rc::Rc, sync::{Arc, Mutex, atomic::Ordering::Relaxed, mpsc::Sender}, time::Duration};
slint::include_modules!();

const FONT: &str = if cfg!(windows) { "Bahnschrift" } else { "DIN Alternate" };
const ALL: &str = "Alle";
/// Takt für Karaoke: läuft von selbst, sobald Mikrofon und Kopfhörer laufen
fn sync_state(r: &audio::Running, c: &config::Config, route_ms: f32) -> String {
    if r.mic.is_none() || r.headphones.is_none() { return "wartet auf Mikrofon und Kopfhörer".into() }
    let ms = route_ms + c.sync.unwrap_or(0.0) / engine::FS * 1000.0;
    if c.sync.is_some() { format!("automatisch, {ms:.0} ms, nachgemessen") } else { format!("automatisch, {ms:.0} ms") }
}

struct Ui { win: AppWindow, sounds: Rc<VecModel<SoundItem>>, picks: Rc<VecModel<SongPick>>, presets: Rc<VecModel<PresetItem>>, _timer: Timer }
struct App { tx: Sender<Msg>, live: Arc<Live>, view: Option<View>, ui: Option<Ui>, page: String, sel: u32,
    /// Titel, die für einen neuen weichen sollen (Auswahl, wenn die Liste voll ist)
    picked: HashSet<u32>,
    /// Neuere Version auf GitHub, und ob sie gerade geladen wird
    update: Option<update::Release>, updating: bool, tmp: PathBuf }
thread_local! { static APP: RefCell<Option<App>> = const { RefCell::new(None) }; }

fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> { APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f))) }
fn send(m: Msg) { with(|a| { let _ = a.tx.send(m); }); }
fn s(t: impl AsRef<str>) -> SharedString { t.as_ref().into() }
fn time(sec: f32) -> String { if sec < 10.0 { format!("{sec:.1} s").replace('.', ",") } else { format!("{}:{:02}", sec as u32 / 60, sec as u32 % 60) } }
fn clock(sec: f32) -> String { format!("{}:{:02}", sec as u32 / 60, sec as u32 % 60) }
/// Pegel für Anzeigen: -48 dB bis 0 dB auf 0 bis 1
fn meter(v: f32) -> f32 { if v < 0.004 { 0.0 } else { ((20.0 * v.log10() + 48.0) / 48.0).clamp(0.0, 1.0) } }
fn open_url(u: &str) {
    #[cfg(windows)]
    let _ = Command::new(links::system32("rundll32.exe")).args(["url.dll,FileProtocolHandler", u]).spawn();
    #[cfg(not(windows))]
    let _ = Command::new("open").arg(u).spawn();
}
/// Datei mit dem zuständigen Programm öffnen (Pfade mit Leerzeichen sicher, ohne Umweg über die Kommandozeile)
fn open_file(p: &std::path::Path) {
    #[cfg(windows)]
    unsafe {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
        let w: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
        let verb: Vec<u16> = "open".encode_utf16().chain([0]).collect();
        ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), w.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
    }
    #[cfg(not(windows))]
    let _ = Command::new("open").arg(p).spawn();
}
/// Stream-Deck-Plugin, liegt neben dem Programm; ein Doppelklick darauf installiert es in die Stream-Deck-App
fn deck_file() -> Option<PathBuf> { beside("Decoy.streamDeckPlugin") }
/// Mitgelieferte Datei neben dem Programm
fn beside(name: &str) -> Option<PathBuf> { Some(std::env::current_exe().ok()?.parent()?.join(name)).filter(|p| p.is_file()) }
fn deck_installed() -> bool { deck_version().is_some() }
/// Version des installierten Plugins ("" wenn unlesbar), None wenn keins installiert ist
fn deck_version() -> Option<String> {
    let dir = PathBuf::from(std::env::var_os("APPDATA")?).join("Elgato/StreamDeck/Plugins/de.pixelmut.soundboard.sdPlugin");
    if !dir.is_dir() { return None }
    Some(std::fs::read_to_string(dir.join("manifest.json")).ok().and_then(|t| manifest_version(&t)).unwrap_or_default())
}
fn manifest_version(t: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(t).ok()?;
    v.get("Version")?.as_str().map(str::to_string)
}
/// Ist ein älteres Plugin installiert als das, das Decoy mitbringt? Dann fehlen ihm neue Tasten.
fn deck_outdated() -> bool {
    let ours = manifest_version(include_str!("../../../streamdeck/de.pixelmut.soundboard.sdPlugin/manifest.json"));
    deck_version().is_some_and(|v| Some(v) != ours)
}
/// Kurzbeschreibung der mitgelieferten Stimmen, nach ihrer Nummer
fn note(builtin: Option<u8>) -> &'static str {
    match builtin {
        Some(0) => "Deine Stimme, sauber, ohne Effekt",
        Some(1) => "Stimmverzerrer, der schnarrt",
        Some(9) => "Tief und dunkel, für weibliche Stimmen",
        Some(8) => "Stimmverzerrer, voll und tief",
        Some(10) => "Noch dunkler, für weibliche Stimmen",
        Some(2) => "Höher und heller",
        Some(3) => "Tiefer und voller, mit mehr Brust",
        Some(4) => "Durchsage auf offener Straße, mit Hall",
        Some(5) => "Funk mit Rauschen und Klick",
        Some(6) => "Funk aus dem Hubschrauber",
        _ => "Eigene Einstellung",
    }
}
fn key(k: &Option<config::Key>) -> SharedString { k.as_ref().map(|k| s(hotkeys::label(k))).unwrap_or_default() }

fn target(a: &App, k: &str) -> Option<Target> {
    Some(match k { "sound" => Target::Sound(a.sel), "preset" => Target::Preset(a.view.as_ref()?.cfg.preset), "stop" => Target::Stop, "mute" => Target::Mute, _ => Target::Music })
}
fn target_name(t: &Option<Target>) -> &'static str {
    match t { None => "", Some(Target::Sound(_)) => "sound", Some(Target::Preset(_)) => "preset", Some(Target::Stop) => "stop", Some(Target::Mute) => "mute", Some(Target::Music) => "music" }
}

/// Liste auffrischen, ohne sie neu aufzubauen: So bleiben Scrollstelle und ein laufendes Ziehen erhalten
fn fill<R: Clone + PartialEq + 'static>(m: &VecModel<R>, new: Vec<R>) {
    if m.row_count() != new.len() { m.set_vec(new); return }
    for (i, r) in new.into_iter().enumerate() { if m.row_data(i).as_ref() != Some(&r) { m.set_row_data(i, r) } }
}
/// Überträgt den Stand des Kerns in die Oberfläche.
fn apply(a: &mut App) {
    let (Some(v), Some(ui)) = (&a.view, &a.ui) else { return };
    let (w, c) = (&ui.win, &v.cfg);
    w.global::<T>().set_light(c.light);
    w.set_muted(v.muted);
    w.set_message(s(&v.message));
    w.set_busy(v.busy);
    w.set_link_note(s(&v.link));
    w.set_linking(v.linking);
    w.set_installing(v.installing);
    w.set_capture(s(target_name(&v.capture)));
    w.set_update_version(s(a.update.as_ref().map(|r| r.version.as_str()).unwrap_or("")));
    w.set_update_busy(a.updating);

    let mut pages: Vec<String> = vec![ALL.into()];
    for p in c.sounds.iter().map(|x| &x.page).filter(|p| !p.is_empty()) { if !pages.contains(p) { pages.push(p.clone()) } }
    if !pages.contains(&a.page) { a.page = ALL.into() }
    w.set_page(s(&a.page));
    w.set_pages(ModelRc::new(VecModel::from(pages.iter().map(s).collect::<Vec<_>>())));
    let items: Vec<SoundItem> = c.sounds.iter().filter(|x| a.page == ALL || x.page == a.page)
        .map(|x| SoundItem { id: x.id as i32, name: s(&x.name), key: key(&x.key), time: s(time(x.seconds)), progress: 0.0, playing: false }).collect();
    ui.sounds.set_vec(items);
    w.set_sound_total(c.sounds.len() as i32);
    // Klar ist kein Effekt, sondern der Grundzustand: eigener Knopf „Effekt beenden“, die Kacheln sind nur Effekte
    let item = |(i, p): (usize, &config::Preset)| PresetItem { index: i as i32, name: s(&p.name), note: s(note(p.builtin)), key: key(&p.key), active: i == c.preset };
    fill(&ui.presets, c.presets.iter().enumerate().filter(|(_, p)| p.builtin != Some(0)).map(item).collect());
    if let Some(k) = c.presets.iter().enumerate().find(|(_, p)| p.builtin == Some(0)) { w.set_clean(item(k)) }
    let playing = v.music.map(|m| m.0);
    w.set_songs(ModelRc::new(VecModel::from(c.songs.iter().map(|x| SongItem { id: x.id as i32, title: s(&x.title), time: s(clock(x.seconds)), playing: playing == Some(x.id) }).collect::<Vec<_>>())));
    // Liste voll: Auswahl, welche Titel weichen. Bleibt beim Neuaufbau stehen, damit die Liste nicht springt.
    if v.full.is_none() { a.picked.clear() } else { a.picked.retain(|i| c.songs.iter().any(|x| x.id == *i)) }
    let picks: Vec<SongPick> = if v.full.is_none() { vec![] } else {
        c.songs.iter().map(|x| SongPick { id: x.id as i32, title: s(&x.title), time: s(clock(x.seconds)), playing: playing == Some(x.id), on: a.picked.contains(&x.id) }).collect()
    };
    fill(&ui.picks, picks);
    w.set_pick_count(a.picked.len() as i32);
    w.set_pick_need((c.songs.len() + 1).saturating_sub(core::MAX_SONGS).max(1) as i32);
    w.set_pick_link(s(v.full.as_deref().unwrap_or("")));
    w.set_picking(v.full.is_some());
    if let Some(x) = c.sounds.iter().find(|x| x.id == a.sel) { w.set_edit(Edit { id: x.id as i32, name: s(&x.name), page: s(&x.page), key: key(&x.key), db: x.db }) }
    let p = &c.presets[c.preset];
    w.set_voice(Voice { index: c.preset as i32, kind: p.builtin.map(|b| if matches!(b, 8..=10) { 1 } else { b as i32 }).unwrap_or(-1), name: s(&p.name), note: s(note(p.builtin)), key: key(&p.key), builtin: p.builtin.is_some(),
        pitch: p.pitch, formant: p.formant, low: p.low_cut, high: if p.high_cut <= 0.0 { 12_000.0 } else { p.high_cut },
        drive: p.drive, presence: p.presence, noise: p.noise, squelch: p.squelch, rotor: p.rotor, compress: p.compress, gain: p.gain_db, body: p.body, horn: p.horn, space: p.space, device: p.device });
    w.set_mix(Mix { mic: c.mic_db, music: c.music_db, music_me: c.music_me_db, sounds: c.sounds_db, monitor: c.monitor_db, reverb: c.reverb, size: c.reverb_size, self_listen: c.self_listen, echo: c.echo, gate: c.gate, auto: c.auto_level, duck: c.duck, light: c.light, tray: c.close_to_tray });
    let r = &v.running;
    w.set_setup(Setup { cable: s(r.cable.as_deref().unwrap_or("")), mic: s(r.mic.as_deref().unwrap_or("")), head: s(r.headphones.as_deref().unwrap_or("")), problem: s(r.problem.as_deref().unwrap_or("")),
        sync: s(sync_state(r, c, v.route_ms)), sync_ok: r.mic.is_some() && r.headphones.is_some(), measured: c.sync.is_some(), tools: v.tools, recording: v.recording, calibrating: v.calibrating, has_rec: v.has_recording,
        key_stop: key(&c.key_stop), key_mute: key(&c.key_mute), key_music: key(&c.key_music), deck: deck_installed(), deck_old: deck_outdated() });
    let list = |d: &[audio::Dev], run: &Option<String>| ModelRc::new(VecModel::from(d.iter().map(|x| DevItem { id: s(&x.id), name: s(&x.name), active: run.as_deref() == Some(x.name.as_str()) }).collect::<Vec<_>>()));
    w.set_mics(list(&v.devices.inputs, &r.mic));
    w.set_heads(list(&v.devices.outputs, &r.headphones));
    let song = v.music.and_then(|(id, p)| c.songs.iter().find(|x| x.id == id).map(|x| (x, p)));
    w.set_song_on(song.is_some());
    w.set_song_paused(song.is_some_and(|x| x.1));
    w.set_song_title(s(song.map(|x| x.0.title.as_str()).unwrap_or("")));
    w.set_song_len(s(song.map(|x| clock(x.0.seconds)).unwrap_or_default()));
    if song.is_none() { w.set_song_progress(0.0) }
}

struct Seen { lv: [f32; 5], hold: [u32; 3] }
/// Bewegte Anzeigen. Schreibt nur geänderte Werte, sonst wird nichts neu gezeichnet.
fn tick(seen: &mut Seen) {
    with(|a| {
        let Some(ui) = &a.ui else { return };
        let w = &ui.win;
        let lv = a.live.meters.take().map(meter);
        for i in 0..5 {
            // Anstieg sofort, Abfall weich, gerundet auf 1/200
            let x = lv[i].max(seen.lv[i] - 0.06);
            seen.lv[i] = if x < 0.01 { 0.0 } else { (x * 200.0).round() / 200.0 };
        }
        let (mic, voice, music, sounds, out) = (seen.lv[0], seen.lv[1], seen.lv[2], seen.lv[3], seen.lv[4]);
        if w.get_lv_mic() != mic { w.set_lv_mic(mic) }
        if w.get_lv_voice() != voice { w.set_lv_voice(voice) }
        if w.get_lv_music() != music { w.set_lv_music(music) }
        if w.get_lv_sounds() != sounds { w.set_lv_sounds(sounds) }
        if w.get_out_level() != out { w.set_out_level(out) }
        for (h, v) in seen.hold.iter_mut().zip([voice, music, sounds]) { *h = if v > 0.18 { 15 } else { h.saturating_sub(1) } }
        let muted = a.view.as_ref().is_some_and(|v| v.muted);
        let mut parts = Vec::new();
        if seen.hold[0] > 0 && !muted { parts.push("deine Stimme") }
        if seen.hold[1] > 0 { parts.push("Musik") }
        if seen.hold[2] > 0 { parts.push("Sounds") }
        let cable = a.view.as_ref().is_some_and(|v| v.running.cable.is_some());
        let t = match (cable, parts.len()) {
            (false, _) => "Das virtuelle Mikrofon fehlt noch".to_string(),
            (_, 0) if muted => "Dein Mikrofon ist stumm".into(),
            (_, 0) => "Gerade ist nichts zu hören".into(),
            (_, 1) => format!("Im Spiel zu hören: {}", parts[0]),
            (_, n) => format!("Im Spiel zu hören: {} und {}", parts[..n - 1].join(", "), parts[n - 1]),
        };
        if w.get_hears() != t.as_str() { w.set_hears(s(t)) }
        {
            let p = a.live.playing.lock().unwrap();
            for i in 0..ui.sounds.row_count() {
                let Some(mut r) = ui.sounds.row_data(i) else { continue };
                let cur = p.iter().rev().find(|x| x.sound as i32 == r.id);
                let pr = cur.map(|x| (x.status.pos.load(Relaxed) as f32 / x.frames.max(1) as f32 * 100.0).round() / 100.0).unwrap_or(0.0);
                if r.playing != cur.is_some() || r.progress != pr { r.playing = cur.is_some(); r.progress = pr; ui.sounds.set_row_data(i, r) }
            }
        }
        if let Some(m) = a.live.music.lock().unwrap().as_ref() {
            let pos = m.status.pos.load(Relaxed);
            let pr = (pos as f32 / m.frames.max(1) as f32 * 500.0).round() / 500.0;
            if w.get_song_progress() != pr { w.set_song_progress(pr) }
            let t = clock(pos as f32 / engine::FS);
            if w.get_song_pos() != t.as_str() { w.set_song_pos(s(t)) }
        }
    });
}

fn create() -> Result<(), slint::PlatformError> {
    let w = AppWindow::new()?;
    w.set_version(env!("CARGO_PKG_VERSION").into());
    w.global::<T>().set_font(s(FONT));
    w.set_hotkeys(hotkeys::AVAILABLE);
    w.set_song_max(core::MAX_SONGS as i32);
    let sounds = Rc::new(VecModel::default());
    w.set_sounds(ModelRc::from(sounds.clone()));
    let picks = Rc::new(VecModel::default());
    w.set_picks(ModelRc::from(picks.clone()));
    let presets = Rc::new(VecModel::default());
    w.set_presets(ModelRc::from(presets.clone()));
    w.on_play(|i| send(Msg::Play(i as u32)));
    w.on_stop_sound(|i| send(Msg::StopSound(i as u32)));
    w.on_preview(|i| send(Msg::Preview(i as u32)));
    w.on_select_sound(|i| { with(|a| { a.sel = i as u32; apply(a) }); });
    w.on_rename_sound(|i, t| if !t.trim().is_empty() { send(Msg::Rename(i as u32, t.to_string())) });
    w.on_page_sound(|i, t| send(Msg::Page(i as u32, t.to_string())));
    w.on_db_sound(|i, v| send(Msg::SoundDb(i as u32, v)));
    w.on_remove_sound(|i| send(Msg::Remove(i as u32)));
    w.on_import_sounds(|| {
        // Der Dialog blockiert, deshalb nicht innerhalb von `with`
        if let Some(f) = rfd::FileDialog::new().set_title("Sounds hinzufügen").add_filter("Audio", &["mp3", "wav", "ogg", "m4a", "aac", "flac", "mp4"]).pick_files() { send(Msg::Import(f)) }
    });
    w.on_select_page(|p| { with(|a| { a.page = p.to_string(); apply(a) }); });
    // Gleich hier umsortieren und nicht erst, wenn der Kern antwortet: sonst spränge die Kachel kurz zurück
    w.on_move_preset(|from, to| { with(|a| { let (f, t) = (from as usize, to as usize); if let Some(v) = &mut a.view { v.cfg.move_preset(f, t) } let _ = a.tx.send(Msg::MovePreset(f, t)); apply(a) }); });
    w.on_preset(|i| send(Msg::Preset(i as usize)));
    w.on_param(|n, v| {
        let p = match n.as_str() { "pitch" => Param::Pitch, "formant" => Param::Formant, "low" => Param::LowCut, "high" => Param::HighCut, "drive" => Param::Drive, "presence" => Param::Presence, "noise" => Param::Noise, "squelch" => Param::Squelch, "rotor" => Param::Rotor, "compress" => Param::Compress, "body" => Param::Body, "horn" => Param::Horn, "space" => Param::Space, "device" => Param::Device, _ => Param::Gain };
        // Regler ganz rechts bedeutet: Höhen nicht abschneiden
        send(Msg::Param(p, if matches!(p, Param::HighCut) && v >= 12_000.0 { 0.0 } else { v }))
    });
    w.on_voice_action(|n| { let i = with(|a| a.view.as_ref().map(|v| v.cfg.preset)).flatten(); if let Some(i) = i { send(match n.as_str() { "new" => Msg::NewPreset, "reset" => Msg::ResetPreset(i), _ => Msg::DeletePreset(i) }) } });
    w.on_rename_preset(|t| { let i = with(|a| a.view.as_ref().map(|v| v.cfg.preset)).flatten(); if let Some(i) = i { send(Msg::RenamePreset(i, t.to_string())) } });
    w.on_level(|n, v| { let l = match n.as_str() { "mic" => Level::Mic, "music" => Level::Music, "music-me" => Level::MusicMe, "sounds" => Level::Sounds, "monitor" => Level::Monitor, "reverb" => Level::Reverb, "size" => Level::ReverbSize, _ => return }; send(Msg::Level(l, v)) });
    w.on_toggle(|n| send(Msg::Toggle(match n.as_str() { "self" => Toggle::SelfListen, "echo" => Toggle::Echo, "gate" => Toggle::Gate, "auto" => Toggle::AutoLevel, "duck" => Toggle::Duck, "light" => Toggle::Light, _ => Toggle::CloseToTray })));
    w.on_stop_all(|| send(Msg::StopAll));
    w.on_mute(|| send(Msg::Mute));
    w.on_link(|u| send(Msg::Link(u.to_string())));
    w.on_pick_song(|i| { with(|a| { let i = i as u32; if !a.picked.remove(&i) { a.picked.insert(i); } apply(a) }); });
    w.on_pick_done(|ok| { let m = if ok { with(|a| Msg::MakeRoom(a.picked.iter().copied().collect())) } else { Some(Msg::LinkCancel) }; if let Some(m) = m { send(m) } });
    w.on_play_song(|i| send(Msg::PlaySong(i as u32)));
    w.on_remove_song(|i| send(Msg::RemoveSong(i as u32)));
    w.on_music(|n| send(if n == "stop" { Msg::MusicStop } else { Msg::MusicToggle }));
    w.on_seek(|t| send(Msg::Seek(t)));
    w.on_capture_key(|n| { with(|a| { let t = if n.is_empty() { None } else { target(a, &n) }; let _ = a.tx.send(Msg::Capture(t)); }); });
    w.on_clear_key(|n| { with(|a| if let Some(t) = target(a, &n) { let _ = a.tx.send(Msg::ClearKey(t)); }); });
    w.on_update(start_update);
    w.on_device(|k, id| send(Msg::Device(k.chars().next().unwrap_or('m'), id.to_string())));
    w.on_action(|n| match n.as_str() {
        "vbcable" => open_url("https://www.vb-cable.com"),
        "refresh" | "setup-open" => send(Msg::Refresh),
        "setup-close" => send(Msg::SetupDone),
        "calibrate" => send(Msg::Calibrate),
        "clear-sync" => send(Msg::ClearSync),
        "record" => send(Msg::Record(8.0)),
        "probe" => send(Msg::Record(5.0)),
        "tools" => send(Msg::InstallTools),
        "streamdeck" => match deck_file() {
            Some(p) => open_file(&p),
            None => send(Msg::Status("Die Plugin-Datei fehlt. Bitte Decoy neu installieren.".into())),
        },
        "save-rec" => if let Some(p) = rfd::FileDialog::new().set_file_name("testaufnahme.wav").add_filter("WAV", &["wav"]).save_file() { send(Msg::SaveRecording(p)) },
        _ => {}
    });
    w.window().on_close_requested(|| {
        let tray = with(|a| a.view.as_ref().is_none_or(|v| v.cfg.close_to_tray)).unwrap_or(true);
        // Fenster erst nach diesem Aufruf freigeben
        Timer::single_shot(Duration::ZERO, move || if tray { close() } else { quit() });
        CloseRequestResponse::HideWindow
    });
    let timer = Timer::default();
    let mut seen = Seen { lv: [0.0; 5], hold: [0; 3] };
    timer.start(TimerMode::Repeated, Duration::from_millis(66), move || tick(&mut seen));
    w.show()?;
    with(|a| {
        if a.view.as_ref().is_some_and(|v| !v.cfg.setup_done) { w.set_view(3) }
        a.ui = Some(Ui { win: w, sounds, picks, presets, _timer: timer });
        apply(a)
    });
    Ok(())
}
/// Oberfläche komplett entladen, der Audiokern läuft weiter.
fn close() {
    // Wartet noch jemand auf eine Taste, gilt das mit dem Fenster als abgebrochen
    send(Msg::Capture(None));
    let ui = with(|a| a.ui.take()).flatten(); if let Some(u) = ui { let _ = u.win.hide(); }
}
fn open() {
    let there = with(|a| a.ui.as_ref().map(|u| u.win.as_weak())).flatten();
    match there.and_then(|w| w.upgrade()) { Some(w) => { w.window().set_minimized(false); let _ = w.show(); } None => { let _ = create(); } }
}
/// Fenster zeigen, aus jedem Thread (zweiter Start von Decoy)
pub(crate) fn show() { let _ = slint::invoke_from_event_loop(|| Timer::single_shot(Duration::ZERO, open)); }
fn quit() {
    close();
    send(Msg::Quit);
    // Erst gehen, wenn Einstellungen und gelerntes Echo sicher gespeichert sind (dauert sonst nur Millisekunden)
    for _ in 0..200 { if core::DONE.load(std::sync::atomic::Ordering::Acquire) { break } std::thread::sleep(Duration::from_millis(10)) }
    let _ = slint::quit_event_loop();
}

/// Beim Start (nach 20 s) und danach alle 6 Stunden auf GitHub nach einer neueren Version sehen
fn watch_updates(tmp: PathBuf) {
    if !cfg!(windows) || std::env::var_os("SOUNDBOARD_NO_UPDATE").is_some() { return }
    let _ = std::thread::Builder::new().name("update".into()).spawn(move || {
        std::thread::sleep(Duration::from_secs(20));
        loop {
            // ohne Netz oder bei Fehlern still weiter, beim nächsten Mal klappt es
            if let Ok(Some(r)) = update::check(&tmp) {
                let _ = slint::invoke_from_event_loop(move || { with(|a| { if !a.updating { a.update = Some(r); apply(a) } }); });
            }
            std::thread::sleep(Duration::from_secs(6 * 3600));
        }
    });
}
/// Update laden, prüfen und still installieren; Decoy beendet sich dafür und startet danach neu
fn start_update() {
    let job = with(|a| {
        if a.updating { return None }
        let r = a.update.clone()?;
        a.updating = true;
        apply(a);
        Some((r, a.tmp.clone()))
    }).flatten();
    let Some((r, tmp)) = job else { return };
    send(Msg::Status(format!("Lade Decoy {} …", r.version)));
    let _ = std::thread::Builder::new().name("update".into()).spawn(move || {
        let res = update::download(&r, &tmp).and_then(|exe| update::run(&exe));
        let _ = slint::invoke_from_event_loop(move || match res {
            Ok(()) => { send(Msg::Status(format!("Decoy {} wird installiert und startet gleich neu.", r.version))); Timer::single_shot(Duration::from_millis(300), quit) }
            Err(e) => { with(|a| { a.updating = false; apply(a) }); send(Msg::Status(e)) }
        });
    });
}

#[cfg(windows)]
fn already_running() -> bool {
    use windows_sys::Win32::{Foundation::{ERROR_ALREADY_EXISTS, GetLastError}, System::Threading::CreateMutexW};
    let n: Vec<u16> = "Local\\SoundboardFiveM\0".encode_utf16().collect();
    unsafe { CreateMutexW(std::ptr::null(), 0, n.as_ptr()); GetLastError() == ERROR_ALREADY_EXISTS }
}
#[cfg(not(windows))]
fn already_running() -> bool { false }

/// Von Windows bei der Anmeldung gestartet (Eintrag aus dem Installer): unsichtbar im Infobereich beginnen
pub(crate) fn autostart() -> bool { std::env::args_os().any(|a| a == "--autostart") }

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if already_running() {
        if autostart() { return Ok(()) }
        #[cfg(windows)]
        unsafe { use windows_sys::Win32::UI::WindowsAndMessaging::*; AllowSetForegroundWindow(ASFW_ANY); }
        let _ = remote::show_running();
        // Liegt das Fenster hinter anderen, nach vorn holen. Das darf nur, wer gerade angeklickt wurde, also dieser Start.
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::*;
            let (class, title): (Vec<u16>, Vec<u16>) = ("Window Class\0".encode_utf16().collect(), "Decoy\0".encode_utf16().collect());
            for _ in 0..15 {
                std::thread::sleep(Duration::from_millis(100));
                let h = FindWindowW(class.as_ptr(), title.as_ptr());
                if !h.is_null() && IsWindowVisible(h) != 0 { SetForegroundWindow(h); break }
            }
        }
        return Ok(())
    }
    let paths = config::Paths::new()?;
    let tmp = paths.tmp();
    let latest: Arc<Mutex<Option<View>>> = Arc::default();
    let l2 = latest.clone();
    let with_audio = std::env::var_os("SOUNDBOARD_NO_AUDIO").is_none();
    let (tx, live) = core::start(paths, with_audio, move |v| {
        *l2.lock().unwrap() = Some(v);
        let l = l2.clone();
        let _ = slint::invoke_from_event_loop(move || {
            let v = l.lock().unwrap().take();
            if let Some(v) = v { with(|a| { let first = a.view.is_none(); if first && !v.cfg.setup_done { if let Some(u) = &a.ui { u.win.set_view(3) } } a.view = Some(v); apply(a) }); }
        });
    });
    APP.with(|a| *a.borrow_mut() = Some(App { tx, live, view: None, ui: None, page: ALL.into(), sel: 0, picked: HashSet::new(), update: None, updating: false, tmp: tmp.clone() }));
    watch_updates(tmp);
    let imports: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).filter(|p| p.is_file()).collect();
    if !imports.is_empty() { send(Msg::Import(imports)) }
    let tray = Tray::new()?;
    tray.set_pic(icon());
    tray.on_open(|| Timer::single_shot(Duration::ZERO, open));
    tray.on_quit(|| Timer::single_shot(Duration::ZERO, quit));
    if std::env::var_os("SOUNDBOARD_HIDDEN").is_none() && !autostart() { create()?; }
    if let Some(v) = latest.lock().unwrap().take() { with(|a| { a.view = Some(v); apply(a) }); }
    #[cfg(feature = "shot")]
    shots();
    slint::run_event_loop_until_quit()?;
    Ok(())
}
fn icon() -> slint::Image {
    // Gleiches Motiv wie das Programmsymbol, direkt gezeichnet
    const N: u32 = 32;
    let mut b = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(N, N);
    for (i, p) in b.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (i as u32 % N, i as u32 / N);
        let bar = |top: u32, len: u32| (top..top + 4).contains(&y) && (6..6 + len).contains(&x);
        *p = if bar(14, 20) { [240, 163, 94, 255].into() } else if bar(8, 11) || bar(20, 15) { [236, 232, 223, 255].into() } else { [21, 22, 20, 255].into() };
    }
    slint::Image::from_rgba8(b)
}

/// SHOT=Ordner: fotografiert die Ansichten und beendet sich.
#[cfg(feature = "shot")]
fn shots() {
    let dir = std::env::var("SHOT").expect("SHOT");
    let step = Rc::new(std::cell::Cell::new(0));
    let t = Box::leak(Box::new(Timer::default()));
    // Name, Breite, Höhe, Einrichten offen, Sound bearbeiten, Stimme anpassen, hell
    let views: &[(&str, u32, u32, i32, bool, bool, bool)] = &[("haupt", 1240, 780, 0, false, false, false), ("musik-laeuft", 1240, 780, 0, false, false, false),
        ("sound-bearbeiten", 1240, 780, 0, true, false, false), ("feinabstimmung", 1240, 780, 0, false, true, false), ("einrichten", 1240, 780, 3, false, false, false), ("einrichten-unten", 1240, 780, 3, false, false, false),
        ("klein", 1000, 620, 0, false, false, false), ("gross", 1920, 1080, 0, false, false, false), ("hell", 1240, 780, 0, false, false, true),
        ("ziehen", 1240, 780, 0, false, false, false), ("gezogen", 1240, 780, 0, false, false, false), ("ziehen-klein", 1000, 620, 0, false, false, true), ("einrichten-klein", 1000, 620, 3, false, false, false),
        ("voll", 1240, 780, 0, false, false, false), ("voll-klein", 1000, 620, 0, false, false, false), ("voll-hell", 1240, 780, 0, false, false, true)];
    t.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        let i = step.get();
        step.set(i + 1);
        let (n, shoot) = (i / 3, i % 3);
        let Some(v) = views.get(n) else { let _ = slint::quit_event_loop(); return };
        let w = with(|a| a.ui.as_ref().map(|u| u.win.clone_strong())).flatten().expect("Fenster");
        if v.0 == "gezogen" && shoot == 0 { return } // die gezogene Kachel hängt noch am Zeiger
        match shoot {
            0 => {
                w.window().set_size(slint::LogicalSize::new(v.1 as f32, v.2 as f32));
                w.set_view(v.3); w.set_editing(v.4); w.set_tuning(v.5); w.global::<T>().set_light(v.6);
                if v.4 { w.invoke_select_sound(1); }
                // Laufende Musik nur für das Foto vorgeben
                let on = v.0.contains("laeuft") || v.0 == "gross";
                w.set_song_on(on); w.set_song_paused(false); w.set_song_title(s(if on { "Bohemian Rhapsody (Karaoke-Version)" } else { "" }));
                w.set_song_pos(s("1:23")); w.set_song_len(s("5:55")); w.set_song_progress(if on { 0.23 } else { 0.0 });
                // dazu ein laufender Sound mit Stopp-Knopf
                with(|a| { let mut p = a.live.playing.lock().unwrap(); p.clear(); if on { p.push(core::Playing::demo(2, 100, 40)) } });
                // Titelliste voll: Auswahl mit zwei Häkchen
                let full = v.0.starts_with("voll");
                let rows = w.get_songs();
                w.set_picks(ModelRc::from(Rc::new(VecModel::from((0..if full { core::MAX_SONGS } else { 0 }).filter_map(|i| rows.row_data(i % rows.row_count().max(1)).map(|r| SongPick { id: i as i32, title: r.title, time: r.time, playing: i == 1, on: i == 1 || i == 4 })).collect::<Vec<_>>()))));
                w.set_pick_count(2); w.set_pick_link(s("https://www.youtube.com/watch?v=dQw4w9WgXcQ")); w.set_picking(full);
                // Update-Hinweis im Kopf, auch im kleinsten Fenster
                w.set_update_version(s(if on || v.0 == "klein" { "0.1.7" } else { "" }));
            }
            // Echte Mausereignisse: Kachel ziehen, loslassen, im Einrichten-Fenster ganz nach unten scrollen
            1 => {
                use slint::platform::{PointerEventButton::Left, WindowEvent as E};
                let at = slint::LogicalPosition::new;
                let send = |e| { let _ = w.window().dispatch_event_with_result(e); };
                let (a, b) = if v.2 < 700 { (at(80.0, 190.0), at(215.0, 262.0)) } else { (at(80.0, 210.0), at(215.0, 306.0)) };
                if v.0.starts_with("ziehen") {
                    send(E::PointerMoved { position: a }); send(E::PointerPressed { position: a, button: Left });
                    for k in 1..=12 { let f = k as f32 / 12.0; send(E::PointerMoved { position: at(a.x + (b.x - a.x) * f, a.y + (b.y - a.y) * f) }); }
                }
                if v.0 == "gezogen" { send(E::PointerReleased { position: b, button: Left }); send(E::PointerExited); }
                if v.0 == "einrichten-unten" { for _ in 0..60 { send(E::PointerScrolled { position: at(620.0, 400.0), delta_x: 0.0, delta_y: -120.0 }); } }
            }
            2 => { let b = w.window().take_snapshot().expect("Foto"); std::fs::write(format!("{dir}/{}_{}x{}.rgba", v.0, b.width(), b.height()), b.as_bytes()).unwrap(); }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    /// Ein älteres installiertes Stream-Deck-Plugin wird erkannt, das mitgelieferte gilt als aktuell
    #[test]
    fn altes_plugin_erkennen() {
        let root = std::env::temp_dir().join(format!("sbdeck{}", std::process::id()));
        let dir = root.join("Elgato/StreamDeck/Plugins/de.pixelmut.soundboard.sdPlugin");
        std::fs::create_dir_all(&dir).unwrap();
        unsafe { std::env::set_var("APPDATA", &root) }
        let ours = include_str!("../../../streamdeck/de.pixelmut.soundboard.sdPlugin/manifest.json");
        std::fs::write(dir.join("manifest.json"), ours).unwrap();
        assert!(super::deck_installed() && !super::deck_outdated());
        std::fs::write(dir.join("manifest.json"), r#"{ "Name": "Decoy", "Version": "1.0.0.0" }"#).unwrap();
        assert!(super::deck_installed() && super::deck_outdated());
        std::fs::remove_dir_all(&root).unwrap();
        assert!(!super::deck_installed() && !super::deck_outdated());
    }
}
