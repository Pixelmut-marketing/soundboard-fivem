//! Updates über die Releases des öffentlichen GitHub-Repos. Decoy fragt beim Start und danach alle 6 Stunden nach,
//! ob es eine neuere Version gibt. Geladen wird erst auf Klick: der Installer aus dem Release, geprüft gegen die
//! mitveröffentlichte Prüfsumme. Er läuft still, beendet Decoy, ersetzt es und startet es wieder; Sounds, Titel
//! und Einstellungen bleiben, wo sie sind.
use crate::links;
use std::path::{Path, PathBuf};

const LATEST: &str = "https://api.github.com/repos/Pixelmut-marketing/soundboard-fivem/releases/latest";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, PartialEq)]
pub struct Release { pub version: String, pub setup: String, pub setup_name: String, pub sum: String }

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
    Some(Release { setup: url(&setup_name)?, sum: url(&format!("{setup_name}.sha256"))?, setup_name, version })
}

/// Fragt bei GitHub nach. `Ok(None)`: Decoy ist aktuell.
pub fn check(tmp: &Path) -> Result<Option<Release>, String> {
    std::fs::create_dir_all(tmp).map_err(|e| e.to_string())?;
    let f = tmp.join("latest.json");
    links::fetch(LATEST, &f)?;
    let t = std::fs::read_to_string(&f).map_err(|e| e.to_string());
    let _ = std::fs::remove_file(&f);
    Ok(parse(&t?, CURRENT))
}

/// Lädt den Installer und prüft ihn. Liefert den Pfad, wenn er vollständig und unverändert ist.
pub fn download(r: &Release, tmp: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(tmp).map_err(|e| e.to_string())?;
    let (sums, exe) = (tmp.join("update.sha256"), tmp.join(&r.setup_name));
    links::fetch(&r.sum, &sums)?;
    links::fetch(&r.setup, &exe)?;
    let want = links::checksum_for(&std::fs::read_to_string(&sums).map_err(|e| e.to_string())?, &r.setup_name).ok_or("Prüfsumme des Updates fehlt")?;
    let _ = std::fs::remove_file(&sums);
    if links::sha(&exe)? != want { let _ = std::fs::remove_file(&exe); return Err("Das Update kam beschädigt an und wurde verworfen. Bitte später noch einmal.".into()) }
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
            {{"name":"Decoy-Setup-0.1.6.exe.sha256","browser_download_url":"https://github.com/Pixelmut-marketing/soundboard-fivem/releases/download/v0.1.6/Decoy-Setup-0.1.6.exe.sha256"}}]}}"#);
        let r = parse(&j("v0.1.6", ""), "0.1.5").expect("Update");
        assert_eq!(r.version, "0.1.6");
        assert!(r.setup.ends_with("/Decoy-Setup-0.1.6.exe") && r.sum.ends_with(".sha256"));
        // schon aktuell, Vorabversion, fremde Adresse oder fehlende Prüfsumme: kein Update
        assert_eq!(parse(&j("v0.1.6", ""), "0.1.6"), None);
        assert_eq!(parse(&j("v0.1.6", "").replace(r#""prerelease":false"#, r#""prerelease":true"#), "0.1.5"), None);
        assert_eq!(parse(&j("v0.1.6", "").replace("https://github.com/", "https://example.com/"), "0.1.5"), None);
        assert_eq!(parse(&j("v0.1.6", "").replace(".exe.sha256", ".exe.txt"), "0.1.5"), None);
        assert_eq!(parse("kein json", "0.1.5"), None);
    }
}
