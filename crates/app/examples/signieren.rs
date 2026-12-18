//! Unterschreibt Decoy-Updates. Läuft nur auf dem Rechner, auf dem der geheime Schlüssel liegt.
//!
//!   cargo run -p soundboard --example signieren -- schluessel <Schlüsseldatei>
//!       legt einmalig einen neuen Schlüssel an und zeigt den öffentlichen Teil für update.rs
//!   cargo run -p soundboard --example signieren -- signieren <Schlüsseldatei> <Decoy-Setup-x.y.z.exe>
//!       schreibt daneben <Decoy-Setup-x.y.z.exe>.sig zum Hochladen ins Release
//!
//! Unterschrieben wird „Dateiname, Zeilenumbruch, SHA-256 in Hex, Zeilenumbruch“, genau wie
//! update::message es prüft. Der Dateiname enthält die Version, ein altes Setup lässt sich
//! also nicht als neue Version ausgeben.
use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};
use std::{io::Read, path::Path};

fn hex(b: &[u8]) -> String { b.iter().map(|b| format!("{b:02x}")).collect() }
fn unhex<const N: usize>(s: &str) -> [u8; N] {
    let s = s.trim();
    assert_eq!(s.len(), N * 2, "Schlüsseldatei hat die falsche Länge");
    std::array::from_fn(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).expect("Schlüsseldatei ist kein Hex"))
}
fn sha(p: &Path) -> String {
    let mut f = std::fs::File::open(p).expect("Setup nicht lesbar");
    let (mut h, mut b) = (Sha256::new(), vec![0u8; 65536]);
    loop { let n = f.read(&mut b).unwrap(); if n == 0 { break } h.update(&b[..n]); }
    hex(&h.finalize())
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["schluessel", file] => {
            let file = Path::new(file);
            assert!(!file.exists(), "{} gibt es schon. Ein neuer Schlüssel würde alle bisherigen Installationen vom Update ausschließen.", file.display());
            let mut seed = [0u8; 32];
            std::fs::File::open("/dev/urandom").and_then(|mut r| r.read_exact(&mut seed)).expect("Zufall nicht verfügbar");
            let k = SigningKey::from_bytes(&seed);
            if let Some(d) = file.parent() { std::fs::create_dir_all(d).unwrap(); }
            std::fs::write(file, hex(&seed) + "\n").unwrap();
            #[cfg(unix)]
            { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600)).unwrap(); }
            println!("Geheimer Schlüssel: {}", file.display());
            println!("Öffentlicher Schlüssel für update.rs: {}", hex(k.verifying_key().as_bytes()));
        }
        ["signieren", file, setup] => {
            let k = SigningKey::from_bytes(&unhex::<32>(&std::fs::read_to_string(file).expect("Schlüsseldatei fehlt")));
            let setup = Path::new(setup);
            let name = setup.file_name().unwrap().to_string_lossy();
            assert!(name.starts_with("Decoy-Setup-") && name.ends_with(".exe"), "Das ist kein Decoy-Setup: {name}");
            let sum = sha(setup);
            let sig = k.sign(format!("{name}\n{sum}\n").as_bytes());
            let out = setup.with_file_name(format!("{name}.sig"));
            std::fs::write(&out, hex(&sig.to_bytes()) + "\n").unwrap();
            println!("{name}\nSHA-256 {sum}\nUnterschrift: {}", out.display());
        }
        _ => { eprintln!("Aufruf: signieren schluessel <Datei> | signieren signieren <Datei> <Setup.exe>"); std::process::exit(2) }
    }
}
