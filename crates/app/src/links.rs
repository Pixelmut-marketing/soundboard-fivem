//! Audio aus Links. Die Werkzeuge lädt der Nutzer einmalig selbst nach (yt-dlp und QuickJS).
//! Sie laufen nur während des Ladens, mit niedrigster Priorität.
use crate::config::Paths;
use sha2::{Digest, Sha256};
use std::{fs, io::Read, path::{Path, PathBuf}, process::{Command, Stdio}};

const YTDLP_BASE: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/";
const YTDLP: &str = if cfg!(windows) { "yt-dlp.exe" } else { "yt-dlp_macos" };
const QJS: (&str, &str) = if cfg!(windows) {
    ("https://github.com/quickjs-ng/quickjs/releases/download/v0.18.0/qjs-windows-x86_64.exe", "ff03398d74ea6e6bd3a8e58058f7003225abcac229d7d57775b7aaae812a49c7")
} else {
    ("https://github.com/quickjs-ng/quickjs/releases/download/v0.18.0/qjs-darwin-arm64", "91fe89916d3b0a6c01c4dc8382a99c3c1fd91ecfc214aa81ca051902bcce590d")
};
pub const MAX_MINUTES: u32 = 20;

fn ytdlp(p: &Paths) -> PathBuf { p.tools().join(if cfg!(windows) { "yt-dlp.exe" } else { "yt-dlp" }) }
fn qjs(p: &Paths) -> PathBuf { p.tools().join(if cfg!(windows) { "qjs.exe" } else { "qjs" }) }
pub fn ready(p: &Paths) -> bool { ytdlp(p).is_file() && qjs(p).is_file() }

/// Nur http und https, keine Leer- oder Steuerzeichen.
pub fn valid_url(u: &str) -> Option<String> {
    let u = u.trim();
    let l = u.to_ascii_lowercase();
    let rest = l.strip_prefix("https://").or_else(|| l.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next()?;
    (host.contains('.') && u.len() < 2000 && !u.chars().any(|c| c.is_whitespace() || c.is_control() || c == '"')).then(|| u.to_string())
}

pub(crate) fn quiet(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; cmd.creation_flags(0x0800_0000 | 0x0000_0040); } // ohne Fenster, IDLE_PRIORITY_CLASS
    cmd.stdin(Stdio::null())
}
pub(crate) fn curl() -> PathBuf {
    if cfg!(windows) { system32("curl.exe") } else { "/usr/bin/curl".into() }
}
/// Windows-Programme nur mit vollem Pfad starten, nie über den Suchpfad
pub(crate) fn system32(name: &str) -> PathBuf { PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join("System32").join(name) }
pub(crate) fn fetch(url: &str, to: &Path) -> Result<(), String> {
    let o = quiet(Command::new(curl()).args(["-fsSL", "--proto", "=https", "--proto-redir", "=https", "--connect-timeout", "20", "--retry", "2", "-o"]).arg(to).arg(url))
        .stderr(Stdio::piped()).output().map_err(|e| format!("Download nicht möglich: {e}"))?;
    if o.status.success() { Ok(()) } else { let _ = fs::remove_file(to); Err(format!("Download fehlgeschlagen. {}", String::from_utf8_lossy(&o.stderr).trim())) }
}
pub(crate) fn sha(p: &Path) -> Result<String, String> {
    let mut f = fs::File::open(p).map_err(|e| e.to_string())?;
    let (mut h, mut b) = (Sha256::new(), vec![0u8; 65536]);
    loop { let n = f.read(&mut b).map_err(|e| e.to_string())?; if n == 0 { break } h.update(&b[..n]); }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}
fn place(tmp: &Path, dst: &Path) -> Result<(), String> {
    #[cfg(unix)]
    { use std::os::unix::fs::PermissionsExt; let _ = fs::set_permissions(tmp, fs::Permissions::from_mode(0o755)); }
    let _ = fs::remove_file(dst);
    fs::rename(tmp, dst).map_err(|e| format!("Konnte nicht gespeichert werden: {e}"))
}
pub fn checksum_for(list: &str, name: &str) -> Option<String> {
    list.lines().find_map(|l| { let (h, n) = l.split_once(char::is_whitespace)?; (n.trim().trim_start_matches('*') == name && h.len() == 64).then(|| h.to_lowercase()) })
}

/// Lädt oder aktualisiert die Werkzeuge und prüft die Prüfsummen.
pub fn install(p: &Paths, mut status: impl FnMut(&str)) -> Result<(), String> {
    let t = p.tmp();
    status("Lade yt-dlp …");
    let (sums, exe) = (t.join("sums"), t.join("ytdlp.part"));
    fetch(&format!("{YTDLP_BASE}SHA2-256SUMS"), &sums)?;
    fetch(&format!("{YTDLP_BASE}{YTDLP}"), &exe)?;
    let want = checksum_for(&fs::read_to_string(&sums).map_err(|e| e.to_string())?, YTDLP).ok_or("Prüfsumme nicht gefunden")?;
    if sha(&exe)? != want { let _ = fs::remove_file(&exe); return Err("Prüfsumme von yt-dlp stimmt nicht, Datei verworfen.".into()) }
    place(&exe, &ytdlp(p))?;
    if !qjs(p).is_file() {
        status("Lade QuickJS …");
        let q = t.join("qjs.part");
        fetch(QJS.0, &q)?;
        if sha(&q)? != QJS.1 { let _ = fs::remove_file(&q); return Err("Prüfsumme von QuickJS stimmt nicht, Datei verworfen.".into()) }
        place(&q, &qjs(p))?;
    }
    Ok(())
}

pub struct Loaded { pub title: String, pub file: PathBuf, /** Dauer laut Seite in Sekunden */ pub seconds: Option<f32> }

/// Nur vollständige Dateien über normales HTTPS: Streaming-Häppchen (HLS) landen ohne ffmpeg
/// als Rohdaten in der Datei und klingen dann verzerrt und zerhackt.
pub const FORMATS: &str = "bestaudio[ext=m4a][protocol^=http]/bestaudio[acodec^=mp4a][protocol^=http]/bestaudio[ext=mp3][protocol^=http]\
/bestaudio[ext=ogg][protocol^=http]/bestaudio[ext=wav][protocol^=http]/best[ext=mp4][acodec^=mp4a][protocol^=http]";

/// Weicht die Länge stark von der Angabe der Seite ab, ist die Datei falsch gelesen worden.
pub fn length_ok(expected: Option<f32>, got: f32) -> bool {
    match expected { Some(e) if e > 1.0 => (got - e).abs() <= (e * 0.03).max(2.5), _ => true }
}

pub fn load(p: &Paths, url: &str, job: u32) -> Result<Loaded, String> {
    let url = valid_url(url).ok_or("Das ist kein gültiger Link.")?;
    if !ready(p) { return Err("Für Links fehlt noch die Link-Komponente.".into()) }
    let tag = format!("link{job}");
    let out = p.tmp().join(format!("{tag}.%(ext)s"));
    let mut c = Command::new(ytdlp(p));
    c.args(["--ignore-config", "--no-playlist", "--no-warnings", "--no-progress", "--no-mtime", "--no-part", "--quiet", "--no-simulate", "--print", "before_dl:%(title)s", "--print", "before_dl:%(duration)s",
            "-f", FORMATS,
            "--max-filesize", "300M", "--socket-timeout", "20", "--retries", "2", "--encoding", "utf-8"])
        .arg("--match-filters").arg(format!("!is_live & duration <=? {}", MAX_MINUTES * 60))
        .arg("--js-runtimes").arg(format!("quickjs:{}", qjs(p).display()))
        .arg("--cache-dir").arg(p.tools().join("cache"))
        .arg("-o").arg(&out).arg("--").arg(&url);
    let o = quiet(&mut c).stdout(Stdio::piped()).stderr(Stdio::piped()).output().map_err(|e| format!("Link-Komponente startet nicht: {e}"))?;
    let file = fs::read_dir(p.tmp()).map_err(|e| e.to_string())?.flatten().map(|e| e.path())
        .find(|f| f.file_stem().is_some_and(|s| s.to_string_lossy() == tag));
    let err = String::from_utf8_lossy(&o.stderr);
    match file {
        Some(file) if o.status.success() => {
            let t = String::from_utf8_lossy(&o.stdout);
            let mut l = t.lines().map(str::trim);
            let title = l.next().filter(|t| !t.is_empty()).unwrap_or("Unbenannter Titel").to_string();
            let seconds = l.next().and_then(|d| d.parse::<f32>().ok());
            Ok(Loaded { title, file, seconds })
        }
        f => { if let Some(f) = f { let _ = fs::remove_file(f); } Err(explain(&err, o.status.success())) }
    }
}

pub fn explain(err: &str, success: bool) -> String {
    let e = err.to_lowercase();
    if success { return format!("Nichts geladen. Livestreams und Titel über {MAX_MINUTES} Minuten werden übersprungen.") }
    let m = if e.contains("sign in") || e.contains("confirm you") { "YouTube verlangt für dieses Video eine Anmeldung." }
        else if e.contains("private") || e.contains("unavailable") || e.contains("removed") { "Dieses Video ist nicht verfügbar." }
        else if e.contains("requested format") { "Für diesen Link gibt es kein passendes Audioformat." }
        else if e.contains("unsupported url") { "Diese Seite wird nicht unterstützt." }
        else if e.contains("getaddrinfo") || e.contains("resolve") || e.contains("timed out") { "Keine Verbindung zur Seite." }
        else if e.contains("403") || e.contains("429") { "Die Seite lehnt den Abruf gerade ab. Oft hilft es, die Link-Komponente zu aktualisieren." }
        else { "Der Link konnte nicht geladen werden. Oft hilft es, die Link-Komponente zu aktualisieren." };
    m.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn urls() {
        assert!(valid_url(" https://www.youtube.com/watch?v=abc ").is_some());
        for u in ["", "youtube.com", "file:///etc/passwd", "--exec=calc", "https://", "https://a.b/ --exec x", "javascript:1"] { assert!(valid_url(u).is_none(), "{u}"); }
    }
    #[test]
    fn laenge() {
        assert!(length_ok(Some(200.0), 201.0) && length_ok(None, 5.0) && length_ok(Some(10.0), 12.0));
        // 44,1 statt 48 kHz: 8 % zu lang
        assert!(!length_ok(Some(200.0), 217.7));
    }
    #[test]
    fn pruefsummen() {
        let h = "a".repeat(64);
        let l = format!("{h}  yt-dlp.exe\n{}  yt-dlp", "b".repeat(64));
        assert_eq!(checksum_for(&l, "yt-dlp.exe"), Some(h));
        assert_eq!(checksum_for(&l, "fehlt"), None);
    }
    /// Ablauf mit einem nachgestellten Werkzeug: Argumente, Titel, Datei, Fehlerfall.
    #[cfg(unix)]
    #[test]
    fn ablauf_mit_attrappe() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("sblink{}", std::process::id()));
        let p = Paths { root: root.clone() };
        for d in ["tools", "tmp"] { fs::create_dir_all(root.join(d)).unwrap(); }
        let script = "#!/bin/sh\nfor a in \"$@\"; do last=\"$a\"; if [ \"$prev\" = \"-o\" ]; then o=\"$a\"; fi; prev=\"$a\"; done\ncase \"$last\" in *fail*) echo 'ERROR: Private video' >&2; exit 1;; *skip*) exit 0;; esac\necho 'Mein Lied'\necho 61.5\necho x > \"$(echo \"$o\" | sed 's/%(ext)s/m4a/')\"\n";
        for f in [ytdlp(&p), qjs(&p)] { fs::write(&f, script).unwrap(); fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap(); }
        let l = load(&p, "https://example.com/ok", 1).unwrap();
        assert_eq!(l.title, "Mein Lied");
        assert_eq!(l.seconds, Some(61.5));
        assert!(l.file.ends_with("link1.m4a"));
        assert_eq!(load(&p, "https://example.com/fail", 2).err().unwrap(), "Dieses Video ist nicht verfügbar.");
        assert!(load(&p, "https://example.com/skip", 3).err().unwrap().contains("Livestreams"));
        fs::remove_dir_all(root).unwrap();
    }
}
