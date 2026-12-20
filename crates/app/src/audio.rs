//! Geräteanbindung. Das virtuelle Kabel gibt den Takt vor, Mikrofon und Kopfhörer werden angeglichen.
use cpal::{Device, FromSample, SampleFormat, SizedSample, Stream, StreamConfig, traits::{DeviceTrait, HostTrait, StreamTrait}};
use engine::{RATE, link::{LinkRx, LinkStats, LinkTx, link}, mixer::{MAX_BLOCK, Mixer}, resample::Resampler};
use std::sync::{Arc, Mutex, atomic::{AtomicBool, AtomicU32, Ordering::*}};

/// Gerätelaufzeiten, wie sie die Geräte selbst melden (Mikrosekunden, geglättet)
#[derive(Default)]
pub struct DeviceDelay { pub mic: AtomicU32, pub head: AtomicU32 }
fn smooth_store(a: &AtomicU32, us: f64) {
    let old = a.load(Relaxed) as f64;
    let new = if old == 0.0 { us } else { old + (us - old) / 32.0 };
    a.store(new.clamp(0.0, 1e6) as u32, Relaxed);
}

#[derive(Clone, Debug, PartialEq)]
pub struct Dev { pub id: String, pub name: String }
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Devices { pub inputs: Vec<Dev>, pub outputs: Vec<Dev>, pub cable: Option<Dev> }

fn dev(d: &Device) -> Option<Dev> { Some(Dev { id: d.id().ok()?.to_string(), name: d.to_string() }) }
pub fn is_cable(n: &str) -> bool { let n = n.to_lowercase(); n.contains("vb-audio virtual cable") || n.starts_with("cable input") || n.starts_with("cable output") || n == "vb-cable" }

pub fn devices() -> Devices {
    let h = cpal::default_host();
    let all_in: Vec<Dev> = h.input_devices().map(|i| i.filter_map(|d| dev(&d)).collect()).unwrap_or_default();
    let all_out: Vec<Dev> = h.output_devices().map(|i| i.filter_map(|d| dev(&d)).collect()).unwrap_or_default();
    let cable = all_out.iter().find(|d| is_cable(&d.name)).cloned();
    // Das Kabel darf weder Mikrofon noch Kopfhörer sein, sonst entsteht eine Schleife
    Devices { inputs: all_in.into_iter().filter(|d| !is_cable(&d.name)).collect(), outputs: all_out.into_iter().filter(|d| !is_cable(&d.name)).collect(), cable }
}

fn find(id: &Option<String>, input: bool) -> Option<Device> {
    let h = cpal::default_host();
    if let Some(d) = id.as_ref().and_then(|s| s.parse().ok()).and_then(|i| h.device_by_id(&i)) { return Some(d) }
    let d = if input { h.default_input_device() } else { h.default_output_device() }?;
    if !is_cable(&d.to_string()) { return Some(d) }
    // Windows macht VB-CABLE bei der Installation gern zum Standardgerät
    if input { h.input_devices().ok()?.find(|d| !is_cable(&d.to_string())) } else { h.output_devices().ok()?.find(|d| !is_cable(&d.to_string())) }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Running { pub mic: Option<String>, pub headphones: Option<String>, pub cable: Option<String>, pub problem: Option<String>,
    /// Kennungen der laufenden Geräte, um ein zurückgekehrtes Wunschgerät zu erkennen
    pub mic_id: Option<String>, pub head_id: Option<String> }
fn id_of(d: &Device) -> Option<String> { d.id().ok().map(|i| i.to_string()) }

/// Läuft etwas nicht wie gewünscht (Gerät fehlt oder ein Ersatz springt ein)?
pub fn lacking(mic: &Option<String>, head: &Option<String>, r: &Running) -> bool {
    r.mic.is_none() || r.headphones.is_none() || r.cable.is_none() || (mic.is_some() && mic != &r.mic_id) || (head.is_some() && head != &r.head_id)
}
/// Ohne eigene Wahl gilt das Windows-Standardgerät. Ist das inzwischen ein anderes als das laufende?
/// Nur kurz nach dem Autostart wichtig: da melden sich USB- und Funk-Headsets oft erst nach Decoy.
pub fn default_moved(mic: &Option<String>, head: &Option<String>, r: &Running) -> bool {
    let moved = |input, run: &Option<String>| find(&None, input).and_then(|d| id_of(&d)).is_some_and(|i| run.as_ref() != Some(&i));
    (mic.is_none() && moved(true, &r.mic_id)) || (head.is_none() && moved(false, &r.head_id))
}
/// Würde ein Neustart der Geräte das beheben? Das gewählte Gerät ist wieder da, oder es gibt endlich eines.
pub fn better(mic: &Option<String>, head: &Option<String>, r: &Running, d: &Devices) -> bool {
    let gain = |want: &Option<String>, name: &Option<String>, id: &Option<String>, list: &[Dev]| match want {
        Some(w) if list.iter().any(|x| &x.id == w) => id.as_ref() != Some(w),
        _ => name.is_none() && !list.is_empty(),
    };
    gain(mic, &r.mic, &r.mic_id, &d.inputs) || gain(head, &r.headphones, &r.head_id, &d.outputs) || (r.cable.is_none() && d.cable.is_some())
}

pub struct Io { _streams: Vec<Stream>, pub broken: Arc<AtomicBool>, pub stats: Vec<Arc<LinkStats>>, pub running: Running }

struct Master { mixer: Arc<Mutex<Mixer>>, mic: Option<LinkRx<1>>, mon: Option<LinkTx<2>>,
    /// Laufzeiten für den Weg Kopfhörer → Mikrofon: Geräte und Verbindung zum Kopfhörer
    dev: Arc<DeviceDelay>, head_link: Option<Arc<LinkStats>>,
    mic_f: Vec<[f32; 1]>, mic_b: Vec<f32>, out_b: Vec<f32>, mon_b: Vec<[f32; 2]>, pos: usize, len: usize }
impl Master {
    fn new(mixer: Arc<Mutex<Mixer>>, mic: Option<LinkRx<1>>, mon: Option<LinkTx<2>>, dev: Arc<DeviceDelay>, head_link: Option<Arc<LinkStats>>) -> Self {
        Self { mixer, mic, mon, dev, head_link, mic_f: vec![[0.0]; MAX_BLOCK], mic_b: vec![0.0; MAX_BLOCK], out_b: vec![0.0; MAX_BLOCK], mon_b: vec![[0.0; 2]; MAX_BLOCK], pos: 0, len: 0 }
    }
    /// Weg vom Kopfhörersignal bis zurück ans Mikrofon in Samples (48 kHz), aus allem, was Geräte und Verbindungen melden
    fn route(&self) -> f32 {
        let us = (self.dev.mic.load(Relaxed) + self.dev.head.load(Relaxed)) as f32;
        us * RATE as f32 / 1e6 + self.mic.as_ref().map_or(0.0, |m| m.stats.delay()) + self.head_link.as_ref().map_or(0.0, |l| l.delay())
    }
    fn block(&mut self, n: usize) {
        let n = n.clamp(1, MAX_BLOCK);
        match &mut self.mic {
            Some(m) => { m.read(&mut self.mic_f[..n]); for (a, b) in self.mic_b.iter_mut().zip(&self.mic_f[..n]) { *a = b[0] } }
            None => self.mic_b[..n].fill(0.0),
        }
        let route = self.route();
        match self.mixer.try_lock() {
            Ok(mut m) => { m.set_route(route); m.render(&self.mic_b[..n], &mut self.out_b[..n], &mut self.mon_b[..n]) }
            Err(_) => { self.out_b[..n].fill(0.0); self.mon_b[..n].fill([0.0; 2]); }
        }
        if let Some(t) = &mut self.mon { for f in &self.mon_b[..n] { t.push(*f) } }
        self.pos = 0;
        self.len = n;
    }
    /// Ein Frame: (Kabel mono, Kopfhörer stereo). `left` = Frames bis Blockende, damit genau passend gerechnet wird.
    #[inline]
    fn frame(&mut self, left: usize) -> (f32, [f32; 2]) {
        if self.pos >= self.len { self.block(left) }
        let i = self.pos;
        self.pos += 1;
        (self.out_b[i], self.mon_b[i])
    }
}

fn to_any<T: SizedSample + FromSample<f32>>(v: f32) -> T { T::from_sample(v.clamp(-1.0, 1.0)) }

fn out_stream<T: SizedSample + FromSample<f32> + Send + 'static>(d: &Device, c: StreamConfig, mut fill: impl FnMut(usize, &mut dyn FnMut([f32; 2])) + Send + 'static, broken: Arc<AtomicBool>, lat: Option<Arc<DeviceDelay>>) -> Result<Stream, cpal::Error> {
    let ch = c.channels as usize;
    let rate = c.sample_rate as f64;
    d.build_output_stream::<T, _, _>(c, move |data: &mut [T], info: &cpal::OutputCallbackInfo| {
        let frames = data.len() / ch;
        if let Some(l) = &lat {
            // Bis der Block im Ohr ist: Vorrat im Gerät, im Mittel plus halber Block
            let t = info.timestamp();
            smooth_store(&l.head, t.playback.saturating_duration_since(t.callback).as_secs_f64() * 1e6 + frames as f64 / 2.0 / rate * 1e6);
        }
        let mut it = data.chunks_exact_mut(ch);
        fill(frames, &mut |f| {
            let Some(o) = it.next() else { return };
            match ch {
                1 => o[0] = to_any((f[0] + f[1]) * 0.5),
                _ => { o[0] = to_any(f[0]); o[1] = to_any(f[1]); for x in &mut o[2..] { *x = to_any(0.0) } }
            }
        });
    }, move |e| on_error(e, &broken), None)
}
fn on_error(e: cpal::Error, broken: &AtomicBool) {
    // Diese Meldungen beenden den Ton nicht, ein Neustart würde ihn nur unterbrechen
    use cpal::ErrorKind::*;
    if !matches!(e.kind(), Xrun | RealtimeDenied | DeviceChanged) { broken.store(true, Release) }
}
/// `lat`: beim Kopfhörer die Gerätelaufzeit mitschreiben
fn build_out(d: &Device, fill: impl FnMut(usize, &mut dyn FnMut([f32; 2])) + Send + 'static, broken: &Arc<AtomicBool>, lat: Option<Arc<DeviceDelay>>) -> Result<Stream, cpal::Error> {
    let s = d.default_output_config()?;
    let (f, c): (_, StreamConfig) = (s.sample_format(), s.into());
    let b = broken.clone();
    match f {
        SampleFormat::F32 => out_stream::<f32>(d, c, fill, b, lat),
        SampleFormat::I16 => out_stream::<i16>(d, c, fill, b, lat),
        SampleFormat::I32 => out_stream::<i32>(d, c, fill, b, lat),
        _ => out_stream::<f32>(d, c, fill, b, lat),
    }
}
fn in_stream<T: SizedSample + Send + 'static>(d: &Device, c: StreamConfig, mut tx: LinkTx<1>, broken: Arc<AtomicBool>, lat: Arc<DeviceDelay>) -> Result<Stream, cpal::Error> where f32: FromSample<T> {
    let ch = c.channels as usize;
    let rate = c.sample_rate as f64;
    d.build_input_stream::<T, _, _>(c, move |data: &[T], info: &cpal::InputCallbackInfo| {
        // Wie alt die Werte sind, wenn sie ankommen: der erste Wert des Blocks, im Mittel minus halber Block
        let t = info.timestamp();
        let frames = (data.len() / ch) as f64;
        smooth_store(&lat.mic, (t.callback.saturating_duration_since(t.capture).as_secs_f64() * 1e6 - frames / 2.0 / rate * 1e6).max(0.0));
        for f in data.chunks_exact(ch) {
            // Manche Geräte liefern das Mikrofon nur auf einem Kanal, daher der lautere der ersten beiden
            let a = f32::from_sample_(f[0]);
            let v = if ch > 1 { let b = f32::from_sample_(f[1]); if a.abs() >= b.abs() { a } else { b } } else { a };
            tx.push([v]);
        }
    }, move |e| on_error(e, &broken), None)
}

/// Startet alle drei Geräte. Fehlt eines, läuft der Rest trotzdem.
pub fn start(mixer: Arc<Mutex<Mixer>>, mic: &Option<String>, head: &Option<String>, cable: &Option<String>) -> Io {
    let broken = Arc::new(AtomicBool::new(false));
    let dev = Arc::new(DeviceDelay::default());
    let mut io = Io { _streams: vec![], broken: broken.clone(), stats: vec![], running: Running::default() };
    let mut problems = Vec::new();

    let mic_rx = match find(mic, true) {
        Some(d) => match d.default_input_config() {
            Ok(s) => {
                let rate = s.sample_rate();
                let (tx, rx) = link::<1>(rate, RATE, 14.0);
                let (f, c): (_, StreamConfig) = (s.sample_format(), s.into());
                let st = match f {
                    SampleFormat::I16 => in_stream::<i16>(&d, c, tx, broken.clone(), dev.clone()),
                    SampleFormat::I32 => in_stream::<i32>(&d, c, tx, broken.clone(), dev.clone()),
                    _ => in_stream::<f32>(&d, c, tx, broken.clone(), dev.clone()),
                };
                match st.and_then(|s| s.play().map(|_| s)) {
                    Ok(s) => { io._streams.push(s); io.running.mic = Some(d.to_string()); io.running.mic_id = id_of(&d); io.stats.push(rx.stats.clone()); Some(rx) }
                    Err(e) => { problems.push(format!("Mikrofon: {e}")); None }
                }
            }
            Err(e) => { problems.push(format!("Mikrofon: {e}")); None }
        },
        None => { problems.push("Kein Mikrofon gefunden".into()); None }
    };

    let hd = find(head, false);
    let cb = devices_cable(cable);
    let hrate = hd.as_ref().and_then(|d| d.default_output_config().ok()).map(|c| c.sample_rate());

    if let Some(cd) = cb {
        let crate_ = cd.default_output_config().map(|c| c.sample_rate()).unwrap_or(RATE);
        let mon = hd.as_ref().zip(hrate).map(|(d, r)| (d, link::<2>(RATE, r, 14.0)));
        let (mon_tx, mon_rx) = match mon { Some((d, (t, r))) => (Some(t), Some((d, r))), None => (None, None) };
        let head_link = mon_rx.as_ref().map(|(_, r)| r.stats.clone());
        let mut m = Master::new(mixer, mic_rx, mon_tx, dev.clone(), head_link);
        let res = if crate_ == RATE {
            build_out(&cd, move |n, put| for i in 0..n { let (o, _) = m.frame(n - i); put([o, o]) }, &broken, None)
        } else {
            let k = RATE as f64 / crate_ as f64;
            let mut rs: Resampler<1> = Resampler::new(32, k);
            build_out(&cd, move |n, put| for i in 0..n {
                let left = (((n - i) as f64 * k) as usize).max(1);
                let o = rs.next(k, || Some([m.frame(left).0])).unwrap_or([0.0])[0];
                put([o, o])
            }, &broken, None)
        };
        match res.and_then(|s| s.play().map(|_| s)) {
            Ok(s) => { io._streams.push(s); io.running.cable = Some(cd.to_string()); }
            Err(e) => problems.push(format!("Virtuelles Kabel: {e}")),
        }
        if let Some((d, mut rx)) = mon_rx {
            io.stats.push(rx.stats.clone());
            let mut buf = vec![[0f32; 2]; 4096];
            let res = build_out(d, move |n, put| {
                let mut left = n;
                while left > 0 {
                    let k = left.min(256);
                    rx.read(&mut buf[..k]);
                    for f in &buf[..k] { put(*f) }
                    left -= k;
                }
            }, &broken, Some(dev.clone()));
            match res.and_then(|s| s.play().map(|_| s)) {
                Ok(s) => { io._streams.push(s); io.running.headphones = Some(d.to_string()); io.running.head_id = id_of(d); }
                Err(e) => problems.push(format!("Kopfhörer: {e}")),
            }
        }
    } else if let (Some(d), Some(r)) = (hd, hrate) {
        // Ohne Kabel gibt der Kopfhörer den Takt vor, damit Vorhören trotzdem geht
        let mut m = Master::new(mixer, mic_rx, None, dev.clone(), None);
        let k = RATE as f64 / r as f64;
        let mut rs: Resampler<2> = Resampler::new(32, k);
        let res = build_out(&d, move |n, put| for i in 0..n {
            if r == RATE { put(m.frame(n - i).1) }
            else {
                let left = (((n - i) as f64 * k) as usize).max(1);
                put(rs.next(k, || Some(m.frame(left).1)).unwrap_or([0.0; 2]))
            }
        }, &broken, Some(dev.clone()));
        match res.and_then(|s| s.play().map(|_| s)) {
            Ok(s) => { io._streams.push(s); io.running.headphones = Some(d.to_string()); io.running.head_id = id_of(&d); }
            Err(e) => problems.push(format!("Kopfhörer: {e}")),
        }
    } else { problems.push("Kein Kopfhörer gefunden".into()) }

    if !problems.is_empty() { io.running.problem = Some(problems.join(" · ")) }
    io
}

fn devices_cable(id: &Option<String>) -> Option<Device> {
    let h = cpal::default_host();
    if let Some(d) = id.as_ref().and_then(|s| s.parse().ok()).and_then(|i| h.device_by_id(&i)) { return Some(d) }
    h.output_devices().ok()?.find(|d| is_cable(&d.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::mixer::{Cmd, Settings, mixer};
    use std::f64::consts::TAU;
    /// Mikrofon und Kabel mit krummen Raten: der Ton muss sauber und ohne Aussetzer durchkommen.
    #[test]
    fn weg_durch_alle_raten() {
        for (mic_rate, cable_rate) in [(48_000u32, 48_000u32), (44_100, 48_000), (16_000, 48_000), (48_000, 44_100), (96_000, 96_000)] {
            let (m, mut h) = mixer();
            let _ = h.cmd.push(Cmd::Settings(Settings { gate: false, auto_level: false, ..Default::default() }));
            let (mut tx, rx) = link::<1>(mic_rate, RATE, 14.0);
            let stats = rx.stats.clone();
            let mut ma = Master::new(Arc::new(Mutex::new(m)), Some(rx), None, Arc::default(), None);
            let k = RATE as f64 / cable_rate as f64;
            let mut rs: Resampler<1> = Resampler::new(32, k);
            let (mut sent, mut y) = (0u64, Vec::new());
            let n = (cable_rate / 100) as usize;
            for c in 0..800u64 {
                let due = (c + 1) * (mic_rate / 100) as u64;
                while sent < due { tx.push([0.3 * (TAU * 440.0 * sent as f64 / mic_rate as f64).sin() as f32]); sent += 1 }
                for i in 0..n {
                    let o = if cable_rate == RATE { ma.frame(n - i).0 } else { let l = (((n - i) as f64 * k) as usize).max(1); rs.next(k, || Some([ma.frame(l).0])).unwrap()[0] };
                    y.push(o);
                }
            }
            let t = &y[y.len() / 2..];
            let w = TAU * 440.0 / cable_rate as f64;
            let jump = t.windows(3).map(|w| (w[0] - 2.0 * w[1] + w[2]).abs()).fold(0f32, f32::max) as f64 / (0.3 * w * w);
            let rms = (t.iter().map(|v| v * v).sum::<f32>() / t.len() as f32).sqrt();
            println!("Mikrofon {mic_rate}, Kabel {cable_rate}: Pegel {rms:.3} (soll 0.212), Knackmaß {jump:.2}");
            assert!((rms - 0.212).abs() < 0.006 && jump < 1.3);
            assert_eq!(stats.underruns.load(Relaxed), 0);
        }
    }
    /// Headset abgezogen und wieder eingesteckt, Ruhezustand, Kabel nachträglich installiert
    #[test]
    fn geraet_kommt_zurueck() {
        let s = |x: &str| Some(x.to_string());
        let dev = |x: &str| Dev { id: x.into(), name: x.into() };
        let all = Devices { inputs: vec![dev("headset-mic"), dev("webcam")], outputs: vec![dev("headset"), dev("monitor")], cable: Some(dev("kabel")) };
        let gone = Devices { inputs: vec![dev("webcam")], outputs: vec![dev("monitor")], cable: Some(dev("kabel")) };
        let run = |m: Option<&str>, h: Option<&str>, c: Option<&str>| Running { mic: m.map(Into::into), mic_id: m.map(Into::into), headphones: h.map(Into::into), head_id: h.map(Into::into), cable: c.map(Into::into), problem: None };
        let (m, h) = (s("headset-mic"), s("headset"));
        // alles wie gewählt: nie nachsehen, nie neu starten
        let ok = run(Some("headset-mic"), Some("headset"), Some("kabel"));
        assert!(!lacking(&m, &h, &ok) && !better(&m, &h, &ok, &all));
        // Ersatz läuft, Headset noch weg: warten. Wieder da: zurückwechseln
        let repl = run(Some("webcam"), Some("monitor"), Some("kabel"));
        assert!(lacking(&m, &h, &repl) && !better(&m, &h, &repl, &gone) && better(&m, &h, &repl, &all));
        // Beim Aufwachen war gar nichts da
        let none = run(None, None, Some("kabel"));
        assert!(!better(&None, &None, &none, &Devices { cable: Some(dev("kabel")), ..Default::default() }) && better(&None, &None, &none, &gone));
        // Standardgerät ohne eigene Wahl: ein neues Gerät allein ist kein Grund
        assert!(!lacking(&None, &None, &repl) && !better(&None, &None, &repl, &all));
        // VB-CABLE gerade erst installiert
        assert!(better(&m, &h, &run(Some("headset-mic"), Some("headset"), None), &all));
    }
    #[test]
    fn kabel_wird_erkannt() {
        for n in ["CABLE Input (VB-Audio Virtual Cable)", "CABLE Output (VB-Audio Virtual Cable)", "VB-Cable"] { assert!(is_cable(n), "{n}") }
        for n in ["Kopfhörer (USB Audio)", "Mikrofon (Realtek)", "Cable Matters USB"] { assert!(!is_cable(n), "{n}") }
    }
}
