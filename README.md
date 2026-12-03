# Soundboard

Sounds, Musik aus Links und Stimmeffekte als Mikrofon für FiveM. Windows 10 und 11, 64 Bit.

- `crates/engine`: Audiokern ohne Plattformabhängigkeiten, vollständig getestet
- `crates/app`: Programm (Geräte, Tasten, Links, Oberfläche)
- `installer`: Inno Setup
- `brief.md`: Auftrag und Entscheidungen

Fremde Bestandteile: Oberfläche mit [Slint](https://slint.dev), virtuelles Mikrofon [VB-CABLE](https://www.vb-cable.com) von VB-Audio (Donationware),
Links über [yt-dlp](https://github.com/yt-dlp/yt-dlp) und [QuickJS-NG](https://github.com/quickjs-ng/quickjs), die Nutzer selbst nachladen.

Entwickeln: `cargo test`, `cargo run -p soundboard`. Ohne Audiogeräte: `SOUNDBOARD_NO_AUDIO=1`.
