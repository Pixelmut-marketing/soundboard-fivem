//! Fernsteuerung für das Stream Deck: ein winziger HTTP-Dienst, nur auf diesem Rechner erreichbar (127.0.0.1).
//! Er schläft, bis eine Anfrage kommt, und reicht Befehle genauso an den Kern weiter wie die Hotkeys.
//!
//! Schutz vor Webseiten: Jede Anfrage braucht die Kopfzeile `X-Soundboard: 1` und darf keine `Origin`
//! mitbringen. Browser setzen bei Anfragen fremder Seiten immer `Origin` und dürfen eigene Kopfzeilen nur nach
//! einer Rückfrage senden, die hier nie erlaubt wird. Die `Host`-Prüfung verhindert Umwege über fremde Namen.
use crate::core::Msg;
use std::{io::{Read, Write}, net::{TcpListener, TcpStream}, sync::{Arc, Condvar, Mutex, atomic::{AtomicUsize, Ordering::Relaxed}, mpsc::Sender}, time::{Duration, Instant}};

pub const PORT: u16 = 47811;
/// So lange wartet eine Statusabfrage höchstens auf eine Änderung
const WAIT: Duration = Duration::from_secs(20);
const MAX_CONN: usize = 16;

/// Aktueller Stand für das Stream Deck, mit Zähler für Änderungen.
pub struct Board { state: Mutex<(u64, String)>, cv: Condvar }
impl Board {
    pub fn new() -> Arc<Self> { Arc::new(Self { state: Mutex::new((0, "{}".into())), cv: Condvar::new() }) }
    /// Neuen Stand setzen; nur bei echter Änderung werden wartende Abfragen geweckt.
    pub fn set(&self, json: String) {
        let mut s = self.state.lock().unwrap();
        if s.1 != json { s.0 += 1; s.1 = json; self.cv.notify_all(); }
    }
    /// Wartet, bis sich der Stand gegenüber `known` geändert hat (höchstens `WAIT`).
    fn wait(&self, known: u64, max: Duration) -> (u64, String) {
        let s = self.state.lock().unwrap();
        let (s, _) = self.cv.wait_timeout_while(s, max, |s| s.0 == known).unwrap();
        s.clone()
    }
}

/// Startet den Dienst. Ist der Port belegt (z. B. zweites Fenster), läuft die App ohne Fernsteuerung weiter.
pub fn start(tx: Sender<Msg>, board: Arc<Board>) {
    let Ok(l) = TcpListener::bind(("127.0.0.1", PORT)) else { return };
    let _ = std::thread::Builder::new().name("stream-deck".into()).spawn(move || serve(l, tx, board, PORT));
}

/// Decoy läuft schon (oft unsichtbar im Infobereich): das laufende Programm bitten, sein Fenster zu zeigen
pub fn show_running() -> std::io::Result<()> {
    let mut s = TcpStream::connect_timeout(&([127, 0, 0, 1], PORT).into(), Duration::from_secs(1))?;
    s.set_read_timeout(Some(Duration::from_secs(2)))?;
    s.set_write_timeout(Some(Duration::from_secs(2)))?;
    write!(s, "POST /show HTTP/1.1\r\nHost: 127.0.0.1:{PORT}\r\nX-Soundboard: 1\r\nContent-Length: 0\r\n\r\n")?;
    let _ = s.read(&mut [0; 256]);
    Ok(())
}

fn serve(l: TcpListener, tx: Sender<Msg>, board: Arc<Board>, port: u16) {
    let open = Arc::new(AtomicUsize::new(0));
    for s in l.incoming().flatten() {
        if open.load(Relaxed) >= MAX_CONN { continue }
        open.fetch_add(1, Relaxed);
        let (tx, board, o2) = (tx.clone(), board.clone(), open.clone());
        let ok = std::thread::Builder::new().name("stream-deck-anfrage".into()).stack_size(128 * 1024).spawn(move || {
            let _ = handle(s, &tx, &board, port);
            o2.fetch_sub(1, Relaxed);
        });
        if ok.is_err() { open.fetch_sub(1, Relaxed); }
    }
}

fn reply(mut s: TcpStream, code: &str, body: &str) -> std::io::Result<()> {
    write!(s, "HTTP/1.1 {code}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}", body.len())
}

fn handle(mut s: TcpStream, tx: &Sender<Msg>, board: &Board, port: u16) -> std::io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(3)))?;
    s.set_write_timeout(Some(Duration::from_secs(3)))?;
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let start = Instant::now();
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = s.read(&mut chunk)?;
        if n == 0 || buf.len() > 8192 || start.elapsed() > Duration::from_secs(3) { return Ok(()) }
        buf.extend_from_slice(&chunk[..n]);
    }
    let head = String::from_utf8_lossy(&buf);
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let (method, target) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    let (mut marked, mut origin, mut host_ok) = (false, false, false);
    for l in lines {
        let Some((k, v)) = l.split_once(':') else { continue };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
        match k.as_str() {
            "x-soundboard" => marked = v == "1",
            "origin" => origin = true,
            "host" => host_ok = v == format!("127.0.0.1:{port}") || v == format!("localhost:{port}"),
            _ => {}
        }
    }
    if method != "POST" || !marked || origin || !host_ok { return reply(s, "403 Forbidden", r#"{"error":"nicht erlaubt"}"#) }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    let msg = match parts.as_slice() {
        ["state"] => {
            let known = query.split('&').find_map(|q| q.strip_prefix("v=")).and_then(|v| v.parse().ok()).unwrap_or(u64::MAX);
            let (v, json) = board.wait(known, WAIT);
            return reply(s, "200 OK", &format!(r#"{{"v":{v},"board":{json}}}"#));
        }
        ["show"] => { crate::show(); return reply(s, "200 OK", r#"{"ok":true}"#) }
        ["sound", id] => id.parse().ok().map(Msg::Play),
        ["sound", id, "stop"] => id.parse().ok().map(Msg::StopSound),
        ["sound", id, "toggle"] => id.parse().ok().map(Msg::ToggleSound),
        ["voice", i] => i.parse().ok().map(Msg::Preset),
        ["voice-off"] => Some(Msg::PresetOff),
        ["song", id] => id.parse().ok().map(Msg::PlaySong),
        ["music", "toggle"] => Some(Msg::MusicToggle),
        ["music", "stop"] => Some(Msg::MusicStop),
        ["music", "restart"] => Some(Msg::MusicRestart),
        ["stop"] => Some(Msg::StopAll),
        ["mute"] => Some(Msg::Mute),
        _ => None,
    };
    match msg {
        Some(m) => { let _ = tx.send(m); reply(s, "200 OK", r#"{"ok":true}"#) }
        None => reply(s, "404 Not Found", r#"{"error":"unbekannt"}"#),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn ask(port: u16, req: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }
    fn post(port: u16, path: &str) -> String {
        ask(port, &format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Soundboard: 1\r\nContent-Length: 0\r\n\r\n"))
    }

    #[test]
    fn befehle_und_schutz() {
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel();
        let board = Board::new();
        board.set(r#"{"voice":2}"#.into());
        let b2 = board.clone();
        std::thread::spawn(move || serve(l, tx, b2, port));
        assert!(post(port, "/sound/7").contains("200 OK"));
        assert!(matches!(rx.recv_timeout(Duration::from_secs(1)), Ok(Msg::Play(7))));
        assert!(post(port, "/sound/7/stop").contains("200 OK"));
        assert!(matches!(rx.recv_timeout(Duration::from_secs(1)), Ok(Msg::StopSound(7))));
        assert!(post(port, "/sound/7/toggle").contains("200 OK"));
        assert!(matches!(rx.recv_timeout(Duration::from_secs(1)), Ok(Msg::ToggleSound(7))));
        assert!(post(port, "/voice/3").contains("200 OK"));
        assert!(matches!(rx.recv_timeout(Duration::from_secs(1)), Ok(Msg::Preset(3))));
        for (p, want) in [("/music/restart", "restart"), ("/music/toggle", "toggle"), ("/music/stop", "stop"), ("/song/4", "song"), ("/voice-off", "off"), ("/stop", "all")] {
            assert!(post(port, p).contains("200 OK"), "{p}");
            let m = rx.recv_timeout(Duration::from_secs(1)).unwrap();
            let got = match m { Msg::MusicRestart => "restart", Msg::MusicToggle => "toggle", Msg::MusicStop => "stop", Msg::PlaySong(4) => "song", Msg::PresetOff => "off", Msg::StopAll => "all", _ => "?" };
            assert_eq!(got, want);
        }
        // Zweiter Start: Fenster zeigen, ohne etwas abzuspielen
        assert!(post(port, "/show").contains("200 OK") && rx.try_recv().is_err());
        // Webseiten und fremde Namen kommen nicht durch
        let web = ask(port, &format!("POST /sound/7 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Soundboard: 1\r\nOrigin: https://example.com\r\n\r\n"));
        assert!(web.contains("403"));
        let plain = ask(port, &format!("POST /sound/7 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"));
        assert!(plain.contains("403"));
        let rebind = ask(port, "POST /sound/7 HTTP/1.1\r\nHost: boese.example:80\r\nX-Soundboard: 1\r\n\r\n");
        assert!(rebind.contains("403"));
        let get = ask(port, &format!("GET /sound/7 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Soundboard: 1\r\n\r\n"));
        assert!(get.contains("403"));
        assert!(rx.try_recv().is_err(), "abgewiesene Anfragen dürfen nichts auslösen");
        assert!(post(port, "/gibtsnicht").contains("404"));
        // Stand: sofort beim ersten Mal, danach erst bei Änderung
        let s = post(port, "/state");
        assert!(s.contains(r#""v":1"#) && s.contains(r#""voice":2"#), "{s}");
        let b3 = board.clone();
        std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(150)); b3.set(r#"{"voice":5}"#.into()); });
        let t = Instant::now();
        let s = post(port, "/state?v=1");
        assert!(s.contains(r#""voice":5"#) && t.elapsed() >= Duration::from_millis(100), "{s}");
    }
}
