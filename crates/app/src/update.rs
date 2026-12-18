//! Updates über die Releases des öffentlichen GitHub-Repos. Decoy fragt beim Start und danach alle 6 Stunden nach,
//! ob es eine neuere Version gibt. Geladen wird erst auf Klick: der Installer aus dem Release, geprüft gegen die
//! mitveröffentlichte Prüfsumme. Er läuft still, beendet Decoy, ersetzt es und startet es wieder; Sounds, Titel
//! und Einstellungen bleiben, wo sie sind.
//!
//! Seit 0.1.12 zählt ein Release nur, wenn Pixelmut es unterschrieben hat: `Decoy-Setup-x.y.z.exe.sig` ist eine
//! Ed25519-Unterschrift über Dateiname und SHA-256 des Setups. Der geheime Schlüssel liegt nur auf dem Rechner des
//! Entwicklers, nicht bei GitHub. Wer das GitHub-Konto übernimmt, kann damit kein Update unterschieben: Decoy
//! bietet unsignierte oder falsch signierte Releases gar nicht erst an. Signiert wird mit examples/signieren.rs.
use crate::links;
use ed25519_dalek::{Signature, VerifyingKey};
use std::path::{Path, PathBuf};

/// Öffentlicher Teil des Pixelmut-Schlüssels
const KEY: &str = "e7723728911506166fa2c784144a0781c12ee98432520234f09599a3a26046f2";

const LATEST: &str = "https://api.github.com/repos/Pixelmut-marketing/soundboard-fivem/releases/latest";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, PartialEq)]
pub struct Release { pub version: String, pub setup: String, pub setup_name: String, pub sum: String, pub sig: String,
    /// SHA-256 des Setups, erst nach geprüfter Unterschrift gesetzt
    pub sha: String }

/// Was unterschrieben wird
fn message(name: &str, sha: &str) -> String { format!("{name}\n{sha}\n") }

fn unhex<const N: usize>(s: &str) -> Option<[u8; N]> {
    let s = s.trim();
    if s.len() != N * 2 || !s.is_ascii() { return None }
    let mut out = [0u8; N];
    for (i, o) in out.iter_mut().enumerate() { *o = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?; }
    Some(out)
}

/// Stammt die Prüfsumme `sha` für `name` wirklich von Pixelmut?
fn signed(key: &str, name: &str, sha: &str, sig: &str) -> bool {
    let (Some(k), Some(s)) = (unhex::<32>(key), unhex::<64>(sig)) else { return false };
    let Ok(k) = VerifyingKey::from_bytes(&k) else { return false };
    k.verify_strict(message(name, sha).as_bytes(), &Signature::from_bytes(&s)).is_ok()
}

/// "v0.1.6" oder "0.1.6" als Zahlen
fn parts(v: &str) -> Option<Vec<u32>> {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let p: Option<Vec<u32>> = v.split('.').map(|x| x.parse().ok()).collect();
    p.filter(|p| !p.is_empty())
}
/// Ist `a` neuer als `b`?
pub fn newer(a: &str, b: &str) -> bool {
    match (parts(a), parts(b)) {
        (Some(mut a), Some(mut b)) => { let n = a.len().max(b.len()); a.resize(n, 0); b.resize(n, 0); a > b }
        _ => false,
    }
}

/// Aus der Antwort von GitHub: ein Release, das neuer ist als `current`, mit Installer und Prüfsumme
pub fn parse(json: &str, current: &str) -> Option<Release> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    if v.get("draft")?.as_bool()? || v.get("prerelease").and_then(|p| p.as_bool()).unwrap_or(false) { return None }
    let version = v.get("tag_name")?.as_str()?.trim_start_matches(['v', 'V']).to_string();
    if !newer(&version, current) { return None }
    let assets = v.get("assets")?.as_array()?;
    let url = |name: &str| assets.iter().find(|a| a.get("name").and_then(|n| n.as_str()) == Some(name))
        .and_then(|a| a.get("browser_download_url")?.as_str()).filter(|u| u.starts_with("https://github.com/")).map(str::to_string);
    let setup_name = format!("Decoy-Setup-{version}.exe");
    Some(Release { setup: url(&setup_name)?, sum: url(&format!("{setup_name}.sha256"))?, sig: url(&format!("{setup_name}.sig"))?, setup_name, version, sha: String::new() })
}

/// Kleine Datei laden und als Text lesen
fn text(url: &str, f: &Path) -> Result<String, String> {
    links::fetch(url, f)?;
    let t = std::fs::read_to_string(f).map_err(|e| e.to_string());
    let _ = std::fs::remove_file(f);
    t
}

/// Fragt bei GitHub nach. `Ok(None)`: Decoy ist aktuell. Ein neueres Release ohne gültige Unterschrift wird nicht angeboten.
pub fn check(tmp: &Path) -> Result<Option<Release>, String> { check_from(tmp, CURRENT, KEY) }

fn check_from(tmp: &Path, current: &str, key: &str) -> Result<Option<Release>, String> {
    std::fs::create_dir_all(tmp).map_err(|e| e.to_string())?;
    let Some(mut r) = parse(&text(LATEST, &tmp.join("latest.json"))?, current) else { return Ok(None) };
    let sha = links::checksum_for(&text(&r.sum, &tmp.join("update.sha256"))?, &r.setup_name).ok_or("Prüfsumme des Updates fehlt")?;
    if !signed(key, &r.setup_name, &sha, &text(&r.sig, &tmp.join("update.sig"))?) { return Err("Update ohne gültige Unterschrift, wird ignoriert".into()) }
    r.sha = sha;
    Ok(Some(r))
}

/// Lädt den Installer und prüft ihn. Liefert den Pfad, wenn er vollständig und unverändert ist.
pub fn download(r: &Release, tmp: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(tmp).map_err(|e| e.to_string())?;
    // nur mit unterschriebener Prüfsumme aus check()
    if r.sha.len() != 64 { return Err("Update ohne gültige Unterschrift".into()) }
    let exe = tmp.join(&r.setup_name);
    links::fetch(&r.setup, &exe)?;
    if links::sha(&exe)? != r.sha { let _ = std::fs::remove_file(&exe); return Err("Das Update kam beschädigt an und wurde verworfen. Bitte später noch einmal.".into()) }
    Ok(exe)
}

/// Startet den Installer still. Er beendet Decoy selbst und startet es nach dem Ersetzen neu.
pub fn run(setup: &Path) -> Result<(), String> {
    std::process::Command::new(setup).args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/neustart=1"]).spawn()
        .map(|_| ()).map_err(|e| format!("Update konnte nicht gestartet werden: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versionen_vergleichen() {
        assert!(newer("0.1.6", "0.1.5") && newer("v0.2.0", "0.1.9") && newer("0.1.10", "0.1.9") && newer("1.0", "0.9.9"));
        assert!(!newer("0.1.5", "0.1.5") && !newer("0.1.4", "0.1.5") && !newer("0.1.5.0", "0.1.5") && !newer("kaputt", "0.1.5"));
    }
    #[test]
    fn release_lesen() {
        let j = |tag: &str, extra: &str| format!(r#"{{"tag_name":"{tag}","draft":false,"prerelease":false{extra},"assets":[
            {{"name":"Decoy-Setup-0.1.6.exe","browser_download_url":"https://github.com/Pixelmut-marketing/soundboard-fivem/releases/download/v0.1.6/Decoy-Setup-0.1.6.exe"}},
            {{"name":"Decoy-Setup-0.1.6.exe.sha256","browser_download_url":"https://github.com/Pixelmut-marketing/soundboard-fivem/releases/download/v0.1.6/Decoy-Setup-0.1.6.exe.sha256"}},
            {{"name":"Decoy-Setup-0.1.6.exe.sig","browser_download_url":"https://github.com/Pixelmut-marketing/soundboard-fivem/releases/download/v0.1.6/Decoy-Setup-0.1.6.exe.sig"}}]}}"#);
        let r = parse(&j("v0.1.6", ""), "0.1.5").expect("Update");
        assert_eq!(r.version, "0.1.6");
        assert!(r.setup.ends_with("/Decoy-Setup-0.1.6.exe") && r.sum.ends_with(".sha256") && r.sig.ends_with(".exe.sig") && r.sha.is_empty());
        // schon aktuell, Vorabversion, fremde Adresse oder fehlende Prüfsumme: kein Update
        assert_eq!(parse(&j("v0.1.6", ""), "0.1.6"), None);
        assert_eq!(parse(&j("v0.1.6", "").replace(r#""prerelease":false"#, r#""prerelease":true"#), "0.1.5"), None);
        assert_eq!(parse(&j("v0.1.6", "").replace("https://github.com/", "https://example.com/"), "0.1.5"), None);
        assert_eq!(parse(&j("v0.1.6", "").replace(".exe.sha256", ".exe.txt"), "0.1.5"), None);
        assert_eq!(parse("kein json", "0.1.5"), None);
        // ohne Unterschrift-Datei: kein Update
        assert_eq!(parse(&j("v0.1.6", "").replace(".exe.sig", ".exe.txt"), "0.1.5"), None);
    }

    #[test]
    fn unterschrift() {
        use ed25519_dalek::{Signer, SigningKey};
        let k = SigningKey::from_bytes(&[7u8; 32]);
        let key: String = k.verifying_key().as_bytes().iter().map(|b| format!("{b:02x}")).collect();
        let sha = "ab".repeat(32);
        let sig: String = k.sign(message("Decoy-Setup-0.2.0.exe", &sha).as_bytes()).to_bytes().iter().map(|b| format!("{b:02x}")).collect();
        assert!(signed(&key, "Decoy-Setup-0.2.0.exe", &sha, &format!("{sig}\n")));
        // andere Datei, andere Version, anderer Schlüssel, kaputte Unterschrift: abgelehnt
        assert!(!signed(&key, "Decoy-Setup-0.2.0.exe", &"cd".repeat(32), &sig));
        assert!(!signed(&key, "Decoy-Setup-9.9.9.exe", &sha, &sig));
        assert!(!signed(KEY, "Decoy-Setup-0.2.0.exe", &sha, &sig));
        assert!(!signed(&key, "Decoy-Setup-0.2.0.exe", &sha, &sig[2..]));
        assert!(!signed(&key, "Decoy-Setup-0.2.0.exe", &sha, ""));
        // ohne geprüfte Prüfsumme lädt download() nichts
        let r = Release { version: "0.2.0".into(), setup: String::new(), setup_name: "x.exe".into(), sum: String::new(), sig: String::new(), sha: String::new() };
        assert!(download(&r, &std::env::temp_dir()).is_err());
    }

    /// Echtes Release auf GitHub prüfen: cargo test -p soundboard -- --ignored live_release
    #[test]
    #[ignore]
    fn live_release() {
        let tmp = std::env::temp_dir().join(format!("decoy-live-{}", std::process::id()));
        let r = check_from(&tmp, "0.0.1", KEY).expect("Prüfung").expect("Release");
        assert_eq!(r.sha.len(), 64);
        println!("{} unterschrieben, SHA-256 {}", r.setup_name, r.sha);
        let _ = std::fs::remove_dir_all(tmp);
    }
}
