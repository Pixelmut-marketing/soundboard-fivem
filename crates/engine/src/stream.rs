//! Abspielen aus dem Zwischenspeicher: kurzer Anfang im Arbeitsspeicher, der Rest von der Platte.
//! Ein einziger Hintergrund-Thread, der ohne laufende Sounds vollständig schläft.
use crate::{decode::HEADER, db_to_lin};
use rtrb::{Consumer, Producer, RingBuffer};
use std::{fs::File, io::{Read, Seek, SeekFrom}, path::Path, sync::{Arc, atomic::{AtomicBool, AtomicU64, Ordering::*}, mpsc}, time::Duration};

/// 2 s Stereo: überbrückt auch eine träge Platte, während das Spiel lädt
const RING: usize = 192_000;
/// Länge des Anfangs im Arbeitsspeicher (0,25 s).
pub const HEAD_FRAMES: usize = 12_000;

#[derive(Default)]
pub struct Status { pub pos: AtomicU64, pub done: AtomicBool, pub underruns: AtomicU64 }

struct Job { file: File, left: u64, tx: Producer<i16>, eof: Arc<AtomicBool> }

pub struct Voice {
    pub id: u32,
    head: Arc<[i16]>, hp: usize,
    rx: Consumer<i16>, eof: Arc<AtomicBool>,
    gain: f32, target: f32, base: f32, fade: f32, fade_to: f32, fade_step: f32,
    paused: bool,
    /// Vom Mischer gesetzt: gehört auf den Musikkanal
    pub music: bool,
    /// Nur im Kopfhörer, nicht für die anderen
    pub preview: bool,
    pub status: Arc<Status>, pos: u64,
}
impl Voice {
    pub fn set_gain(&mut self, db: f32) { self.target = self.base * db_to_lin(db); }
    pub fn stop(&mut self) { self.fade_to = 0.0; self.fade_step = 1.0 / 960.0; }
    pub fn pause(&mut self, on: bool) { self.paused = on; self.fade_to = if on { 0.0 } else { 1.0 }; self.fade_step = 1.0 / 480.0; }
    #[inline]
    fn pull(&mut self) -> Option<[f32; 2]> {
        let (l, r) = if self.hp + 1 < self.head.len() {
            let f = (self.head[self.hp], self.head[self.hp + 1]);
            self.hp += 2;
            f
        } else {
            if self.rx.slots() < 2 { return None; }
            (self.rx.pop().ok()?, self.rx.pop().ok()?)
        };
        Some([l as f32 / 32768.0, r as f32 / 32768.0])
    }
    /// Addiert auf `out` (Stereo, verschachtelt). Liefert false, wenn fertig.
    pub fn mix(&mut self, out: &mut [f32]) -> bool {
        let mut alive = true;
        for o in out.chunks_exact_mut(2) {
            if self.fade < self.fade_to { self.fade = (self.fade + self.fade_step).min(self.fade_to) }
            else if self.fade > self.fade_to { self.fade = (self.fade - self.fade_step).max(self.fade_to) }
            if self.fade <= 0.0 && self.fade_to <= 0.0 {
                if !self.paused { alive = false; }
                break;
            }
            self.gain += (self.target - self.gain) * 0.002;
            match self.pull() {
                Some(f) => {
                    let g = self.gain * self.fade;
                    o[0] += f[0] * g;
                    o[1] += f[1] * g;
                    self.pos += 1;
                }
                None => {
                    // EOF nur gültig, wenn der Puffer danach wirklich leer ist
                    if self.eof.load(Acquire) && self.rx.slots() < 2 { alive = false; }
                    else { self.status.underruns.fetch_add(1, Relaxed); }
                    break;
                }
            }
        }
        self.status.pos.store(self.pos, Relaxed);
        if !alive { self.status.done.store(true, Release); }
        alive
    }
}

#[derive(Clone)]
pub struct Streamer { tx: mpsc::Sender<Job> }
impl Streamer {
    pub fn start() -> Self {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new().name("streamer".into()).stack_size(128 * 1024).spawn(move || run(rx)).expect("Thread");
        Self { tx }
    }
    /// `from` = Startframe. `head` nur verwenden, wenn von vorn gespielt wird.
    pub fn open(&self, id: u32, path: &Path, head: Option<Arc<[i16]>>, from: u64, gain: f32, db: f32) -> std::io::Result<Box<Voice>> {
        let head: Arc<[i16]> = if from == 0 { head.unwrap_or_else(|| Arc::from([])) } else { Arc::from([]) };
        let skip = from + head.len() as u64 / 2;
        let mut file = File::open(path)?;
        let total = file.metadata()?.len().saturating_sub(HEADER) / 4;
        file.seek(SeekFrom::Start(HEADER + skip * 4))?;
        let (tx, rx) = RingBuffer::new(RING);
        let eof = Arc::new(AtomicBool::new(false));
        let mut job = Job { file, left: total.saturating_sub(skip), tx, eof: eof.clone() };
        if head.is_empty() { fill(&mut job, &mut vec![0; 16_384]); }
        let _ = self.tx.send(job);
        let g = gain * db_to_lin(db);
        Ok(Box::new(Voice {
            id, head, hp: 0, rx, eof, gain: g, target: g, base: gain,
            fade: if from == 0 { 1.0 } else { 0.0 }, fade_to: 1.0, fade_step: 1.0 / 480.0, paused: false, music: false, preview: false,
            status: Arc::new(Status { pos: AtomicU64::new(from), ..Default::default() }), pos: from,
        }))
    }
}

/// Füllt den Puffer. Liefert false, wenn der Auftrag beendet ist.
fn fill(j: &mut Job, buf: &mut [u8]) -> bool {
    loop {
        if j.tx.is_abandoned() { return false; }
        let frames = (j.tx.slots() / 2).min(buf.len() / 4).min(j.left as usize);
        if j.left == 0 { j.eof.store(true, Release); return false; }
        if frames == 0 { return true; }
        let b = &mut buf[..frames * 4];
        if j.file.read_exact(b).is_err() { j.left = 0; j.eof.store(true, Release); return false; }
        if let Ok(c) = j.tx.write_chunk_uninit(frames * 2) {
            c.fill_from_iter(b.chunks_exact(2).map(|s| i16::from_le_bytes([s[0], s[1]])));
        }
        j.left -= frames as u64;
    }
}

fn run(rx: mpsc::Receiver<Job>) {
    let mut jobs: Vec<Job> = Vec::new();
    let mut buf = vec![0u8; 16_384];
    loop {
        let m = if jobs.is_empty() { rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected) } else { rx.recv_timeout(Duration::from_millis(100)) };
        match m {
            Ok(j) => jobs.push(j),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
        jobs.retain_mut(|j| fill(j, &mut buf));
    }
}
