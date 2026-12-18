#!/usr/bin/env python3
"""Baut installer/Lizenzen.txt: Hinweise und die Lizenztexte aller Bibliotheken, die in der Windows-Fassung stecken.
Nach Änderungen an Cargo.lock neu ausführen: python3 installer/lizenzen.py (--pruefen meldet nur, ob sie aktuell ist)"""
import collections, json, pathlib, re, subprocess, sys
here = pathlib.Path(__file__).parent
meta = json.loads(subprocess.run(["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", "x86_64-pc-windows-msvc"],
                                 cwd=here.parent, check=True, capture_output=True).stdout)
# nur was wirklich im Programm landet, keine Werkzeuge zum Bauen oder Testen und keine abgewählten Teile
tree = subprocess.run(["cargo", "tree", "--locked", "-p", "soundboard", "--target", "x86_64-pc-windows-msvc", "-e", "normal,no-proc-macro", "--prefix", "none", "--format", "{p}"],
                      cwd=here.parent, check=True, capture_output=True, text=True).stdout
used = {tuple(l.split()[:2]) for l in tree.splitlines() if l.strip()}
libs = sorted((p for p in meta["packages"] if p["source"] and (p["name"], "v" + p["version"]) in used), key=lambda p: (p["name"], p["version"]))
out = [(here / "hinweise.txt").read_text(encoding="utf-8-sig").rstrip(), "", "=" * 100, "", f"BIBLIOTHEKEN IN DECOY ({len(libs)})", ""]
texts = collections.OrderedDict()
for p in libs:
    out.append(f'{p["name"]} {p["version"]}, {p["license"] or "siehe Lizenztext"}, {p["repository"] or "https://crates.io/crates/" + p["name"]}')
    root = pathlib.Path(p["manifest_path"]).parent
    found = [f for f in sorted(root.iterdir()) if f.is_file() and re.match(r"(?i)(un)?(licen[cs]e|copying|notice|copyright)", f.name)]
    if (root / "LICENSES").is_dir(): found += sorted((root / "LICENSES").iterdir())
    for f in found:
        t = f.read_text(errors="replace").replace("\r\n", "\n").strip()
        if len(t) < 60: continue
        texts.setdefault(re.sub(r"\s+", " ", t), (t, []))[1].append(f'{p["name"]} {p["version"]}')
out += ["", "=" * 100, "", "LIZENZTEXTE"]
for t, who in texts.values():
    out += ["", "-" * 100, "Gilt für: " + ", ".join(dict.fromkeys(who)), "", t]
text = "\n".join(out) + "\n"
dest = here / "Lizenzen.txt"
if "--pruefen" in sys.argv:
    sys.exit(0 if dest.exists() and dest.read_text(encoding="utf-8-sig") == text else "Lizenzen.txt ist veraltet: python3 installer/lizenzen.py ausführen")
dest.write_text(text, encoding="utf-8-sig")  # mit Kennung, damit jeder Windows-Editor Umlaute richtig zeigt
print(f"{len(libs)} Bibliotheken, {len(texts)} Lizenztexte, {len(text) // 1024} KB")
missing = [p["name"] + " " + str(p["license"]) for p in libs if not any(f'{p["name"]} {p["version"]}' in w for _, w in texts.values())]
print("ohne eigenen Lizenztext:", ", ".join(missing))
