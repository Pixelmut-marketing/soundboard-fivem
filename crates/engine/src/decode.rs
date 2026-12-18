//! Audiodateien einlesen und in den Zwischenspeicher schreiben:
//! 48 kHz, Stereo, 16 Bit. Abspielen kostet danach fast keine Rechenzeit.
use crate::{RATE, TARGET_LUFS, db_to_lin, loudness::Loudness, resample::Resampler};
use std::{collections::VecDeque, fs::File, io::{self, BufWriter, Read, Seek, SeekFrom, Write}, path::Path};
use symphonia::core::{codecs::audio::AudioDecoderOptions, errors::Error as SErr,
    formats::{FormatOptions, TrackType, probe::Hint}, io::MediaSourceStream, meta::MetadataOptions};

pub const HEADER: u64 = 32;
const MAGIC: &[u8; 8] = b"SBCACHE1";
/// Nur echte Abtastraten. Eine manipulierte Datei könnte sonst mit 1 Hz die Platte oder mit Milliarden Hz den
/// Arbeitsspeicher füllen (Größe der Filtertabelle hängt an der Rate).
const RATES: std::ops::RangeInclusive<u32> = 4_000..=768_000;
/// Längste Datei: 3 Stunden, umgewandelt rund 2 GB. Schutz vor kleinen Dateien, die sich riesig entpacken.
pub const MAX_SECONDS: u64 = 3 * 3600;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Info { pub frames: u64, pub lufs: f32, pub peak: f32 }
impl Info {
    pub fn seconds(&self) -> f32 { self.frames as f32 / RATE as f32 }
    /// Verstärkung auf die Ziel-Lautheit, begrenzt, damit leise Dateien nicht rauschen.
    pub fn gain(&self) -> f32 {
        let db = (TARGET_LUFS - self.lufs).clamp(-30.0, 12.0);
        let room = 3.0 - 20.0 * self.peak.max(1e-4).log10();
        db_to_lin(db.min(room))
    }
}

#[derive(Debug)]
pub enum Error { Io(io::Error), Unsupported, Empty, Broken, TooLong }
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "Datei konnte nicht gelesen oder geschrieben werden: {e}"),
            Error::Unsupported => f.write_str("Dieses Audioformat wird nicht unterstützt."),
            Error::Empty => f.write_str("Die Datei enthält keinen Ton."),
            Error::Broken => f.write_str("Die Datei ist beschädigt."),
            Error::TooLong => write!(f, "Die Datei ist länger als {} Stunden.", MAX_SECONDS / 3600),
        }
    }
}
impl From<io::Error> for Error { fn from(e: io::Error) -> Self { if e.kind() == io::ErrorKind::FileTooLarge { Error::TooLong } else { Error::Io(e) } } }

struct Sink { w: BufWriter<File>, loud: Loudness, frames: u64, peak: f32, scale: f32 }
impl Sink {
    fn push(&mut self, f: [f32; 2]) -> io::Result<()> {
        let f = f.map(|v| v * self.scale);
        self.loud.push(f[0], f[1]);
        self.peak = self.peak.max(f[0].abs()).max(f[1].abs());
        self.frames += 1;
        for v in f { self.w.write_all(&((v * 32767.0).round().clamp(-32768.0, 32767.0) as i16).to_le_bytes())?; }
        Ok(())
    }
}

/// Wandelt `src` um. Schreibt erst in eine Nebendatei, damit nie ein halber Cache liegen bleibt.
pub fn import(src: &Path, dst: &Path) -> Result<Info, Error> {
    let tmp = dst.with_extension("tmp");
    let r = import_to(src, &tmp);
    match r {
        Ok(i) => { std::fs::rename(&tmp, dst)?; Ok(i) }
        Err(e) => { let _ = std::fs::remove_file(&tmp); Err(e) }
    }
}

/// Dekodiert `src` vollständig, auf 48 kHz Stereo umgerechnet, und reicht jedes Frame an `out`.
fn decode_all(src: &Path, mut out: impl FnMut([f32; 2]) -> io::Result<()>) -> Result<u64, Error> {
    let mss = MediaSourceStream::new(Box::new(File::open(src)?), Default::default());
    let mut hint = Hint::new();
    if let Some(e) = src.extension().and_then(|e| e.to_str()) { hint.with_extension(e); }
    let mut fmt = symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default()).map_err(|_| Error::Unsupported)?;
    let track = fmt.default_track(TrackType::Audio).ok_or(Error::Empty)?;
    let params = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or(Error::Unsupported)?;
    let mut dec = symphonia::default::get_codecs().make_audio_decoder(params, &AudioDecoderOptions::default()).map_err(|_| Error::Unsupported)?;
    let id = track.id;

    let mut frames = 0u64;
    let mut emit = |f: [f32; 2]| {
        frames += 1;
        if frames > MAX_SECONDS * RATE as u64 { return Err(io::ErrorKind::FileTooLarge.into()) }
        out(f.map(|v| if v.is_finite() { v } else { 0.0 }))
    };
    let mut buf: Vec<f32> = Vec::new();
    let mut q: VecDeque<[f32; 2]> = VecDeque::new();
    let mut rs: Option<(Resampler<2>, f64)> = None;
    let mut rate = 0u32;
    let (mut packets, mut broken, mut any) = (0u32, 0u32, false);
    loop {
        let pkt = match fmt.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(SErr::IoError(e)) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(_) => { if !any { return Err(Error::Broken) } else { break } }
        };
        if pkt.track_id != id { continue; }
        packets += 1;
        let a = match dec.decode(&pkt) { Ok(a) => a, Err(SErr::DecodeError(_)) => { broken += 1; continue }, Err(_) => break };
        any = true;
        let (r, ch) = (a.spec().rate(), a.spec().channels().count().max(1));
        // Wechselnde Rate mitten im Strom: das ist kein sauberes Audio, sondern falsch erkannter Inhalt
        if rate != 0 && r != rate { return Err(Error::Broken) }
        if rate == 0 {
            if !RATES.contains(&r) { return Err(Error::Broken) }
            rate = r;
            if r != RATE { let k = r as f64 / RATE as f64; rs = Some((Resampler::new(64, k), k)); }
        }
        buf.resize(a.samples_interleaved(), 0.0);
        a.copy_to_slice_interleaved(&mut buf);
        for f in buf.chunks_exact(ch) {
            let s = if ch == 1 { [f[0], f[0]] } else { [f[0], f[1]] };
            match &mut rs {
                None => emit(s)?,
                Some((r, k)) => {
                    q.push_back(s);
                    while let Some(o) = r.next(*k, || q.pop_front()) { emit(o)?; }
                }
            }
        }
    }
    // Filterlaufzeit mit Stille am Ende ausgleichen
    if let Some((r, k)) = &mut rs {
        for _ in 0..r.delay() as usize {
            q.push_back([0.0; 2]);
            while let Some(o) = r.next(*k, || q.pop_front()) { emit(o)?; }
        }
    }
    // Viele kaputte Pakete: verzerrt und zerhackt, lieber gar nicht als so abspielen
    if broken > 3 && broken * 50 > packets { return Err(Error::Broken); }
    Ok(frames)
}

fn import_to(src: &Path, tmp: &Path) -> Result<Info, Error> {
    // Erst die Spitze messen: laut gemasterte Musik liegt nach dem Dekodieren oft über 0 dBFS und
    // würde in 16 Bit hart abgeschnitten. Dann so weit absenken, dass nichts verzerrt.
    let mut peak = 0f32;
    if decode_all(src, |f| { peak = peak.max(f[0].abs()).max(f[1].abs()); Ok(()) })? == 0 { return Err(Error::Empty); }
    let scale = if peak > 0.99 { 0.99 / peak } else { 1.0 };
    let mut file = BufWriter::new(File::create(tmp)?);
    file.write_all(&[0; HEADER as usize])?;
    let mut sink = Sink { w: file, loud: Loudness::new(), frames: 0, peak: 0.0, scale };
    decode_all(src, |f| sink.push(f))?;
    if sink.frames == 0 { return Err(Error::Empty); }
    let info = Info { frames: sink.frames, lufs: sink.loud.integrated(), peak: sink.peak };
    let mut f = sink.w.into_inner().map_err(|e| e.into_error())?;
    f.seek(SeekFrom::Start(0))?;
    f.write_all(MAGIC)?;
    f.write_all(&info.frames.to_le_bytes())?;
    f.write_all(&info.lufs.to_le_bytes())?;
    f.write_all(&info.peak.to_le_bytes())?;
    f.sync_all()?;
    Ok(info)
}

pub fn read_info(p: &Path) -> Result<Info, Error> {
    let mut f = File::open(p)?;
    let len = f.metadata()?.len();
    let mut h = [0u8; HEADER as usize];
    f.read_exact(&mut h).map_err(|_| Error::Broken)?;
    if &h[..8] != MAGIC { return Err(Error::Broken); }
    let frames = u64::from_le_bytes(h[8..16].try_into().unwrap());
    if len != HEADER + frames * 4 { return Err(Error::Broken); }
    Ok(Info { frames, lufs: f32::from_le_bytes(h[16..20].try_into().unwrap()), peak: f32::from_le_bytes(h[20..24].try_into().unwrap()) })
}

/// Die ersten `frames` Frames, verschachtelt. Damit startet ein Sound ohne Wartezeit.
pub fn read_head(p: &Path, frames: usize) -> Result<Vec<i16>, Error> {
    let mut f = File::open(p)?;
    f.seek(SeekFrom::Start(HEADER))?;
    let mut b = Vec::new();
    f.take(frames as u64 * 4).read_to_end(&mut b)?;
    Ok(b.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect())
}

/// Mono-Aufnahme als WAV (48 kHz, 16 Bit) sichern.
pub fn write_wav(p: &Path, data: &[f32]) -> io::Result<()> {
    let mut w = BufWriter::new(File::create(p)?);
    let n = data.len() as u32 * 2;
    w.write_all(b"RIFF")?; w.write_all(&(36 + n).to_le_bytes())?; w.write_all(b"WAVEfmt ")?; w.write_all(&16u32.to_le_bytes())?;
    w.write_all(&1u16.to_le_bytes())?; w.write_all(&1u16.to_le_bytes())?; w.write_all(&RATE.to_le_bytes())?; w.write_all(&(RATE * 2).to_le_bytes())?;
    w.write_all(&2u16.to_le_bytes())?; w.write_all(&16u16.to_le_bytes())?; w.write_all(b"data")?; w.write_all(&n.to_le_bytes())?;
    for v in data { w.write_all(&((v * 32767.0).round().clamp(-32768.0, 32767.0) as i16).to_le_bytes())?; }
    w.flush()
}
