# Decoy

Sounds, Musik und Stimmeffekte als Mikrofon für FiveM. Kostenlos, für Windows, ohne Konto.

[**Neueste Version herunterladen**](https://github.com/Pixelmut-marketing/soundboard-fivem/releases/latest)

## Was dein PC braucht

| | |
|---|---|
| System | Windows 10 oder 11, 64 Bit (nicht für ARM-Geräte getestet, kein Mac, kein Linux) |
| Virtuelles Mikrofon | [VB-CABLE](https://www.vb-cable.com) von VB-Audio, kostenlos. Ohne VB-CABLE hören dich die anderen nicht über Decoy |
| Ton | Ein Mikrofon und ein **Kopfhörer**. Bei Lautsprechern landet die Musik doppelt im Mikrofon |
| Speicherplatz | Rund 100 MB, dazu etwa 50 MB je geladenem Titel (höchstens 20 Titel) |
| Internet | Nur für Links und Updates. Sounds und Stimmen laufen ohne |
| Rechte | Decoy braucht keine Administratorrechte, nur die Installation von VB-CABLE |
| Stream Deck | Auf Wunsch, mit der Stream-Deck-App ab Version 7.1 |

Decoy ist sparsam: im Hintergrund belegt es nur wenige Megabyte Arbeitsspeicher. Ein Spiele-PC, auf dem FiveM läuft, reicht immer.

## Installieren

1. **VB-CABLE installieren.** Von [www.vb-cable.com](https://www.vb-cable.com) laden, entpacken, `VBCABLE_Setup_x64.exe` mit Rechtsklick „Als Administrator ausführen“, danach den PC neu starten.
2. **Decoy installieren.** `Decoy-Setup-….exe` öffnen. Windows warnt bei neuen Programmen ohne gekauftes Zertifikat mit „Der Computer wurde durch Windows geschützt“. Prüfe zuerst die Datei (siehe unten), dann „Weitere Informationen“ und „Trotzdem ausführen“.
3. **Einrichten.** Decoy starten, oben rechts auf „Einrichten“ und die Schritte der Reihe nach durchgehen: Mikrofon wählen, Kopfhörer wählen, Testaufnahme machen.
4. **FiveM einstellen.** Als Mikrofon `CABLE Output` wählen. Für Musik im FiveM-Hauptmenü, also vor dem Verbinden, unter Einstellungen die Rauschunterdrückung im Sprachchat ausschalten.
5. **Für vollen Klang bei Musik** nach dem Beitreten eines Servers in der F8-Konsole `setvoiceintent music` eingeben. Das gilt, bis du den Server verlässt.

Für Musik aus Links lädt Decoy auf Knopfdruck einmalig yt-dlp und QuickJS nach (rund 26 MB).

### Ist die Datei echt?

Nimm Decoy nur von dieser Seite oder direkt von der Person, die es dir empfohlen hat. Zu jeder Version gibt es eine Prüfsumme (`.sha256`). In der PowerShell zeigt dieser Befehl die Summe deiner Datei, beide müssen gleich sein:

```powershell
Get-FileHash .\Decoy-Setup-X.Y.Z.exe
```

## Updates

Gibt es eine neue Version, erscheint in Decoy oben ein Knopf. Ein Klick lädt, prüft und installiert sie. Deine Sounds, Titel und Einstellungen bleiben. Ab Version 0.1.12 installiert Decoy nur Updates mit gültiger Unterschrift.

## Wenn etwas nicht klappt

| Problem | Lösung |
|---|---|
| „Das virtuelle Mikrofon fehlt noch“ | VB-CABLE installieren, PC neu starten, unter Einrichten auf „Erneut prüfen“ |
| Die anderen hören nichts | In FiveM `CABLE Output` als Mikrofon wählen und die Sprechtaste halten |
| Musik klingt abgehackt oder dumpf | Rauschunterdrückung in FiveM aus, dann `setvoiceintent music` in F8 |
| Ein Link lädt nicht mehr | Unter Einrichten, Schritt „Links“, auf „Aktualisieren“ |
| Decoy ist weg, läuft aber noch | Es sitzt im Infobereich neben der Uhr. Ein neuer Start holt das Fenster zurück |

## Datenschutz und Sicherheit

- Kein Konto, keine Werbung, keine Statistik. Stimme und Aufnahmen bleiben auf deinem PC.
- Tasten werden nur mit deinen belegten Tasten verglichen, nicht gespeichert, nicht verschickt. Decoy greift nicht in das Spiel ein.
- Beim Start und alle sechs Stunden fragt Decoy bei GitHub nach einer neuen Version.
- Der Anschluss für das Stream Deck ist nur vom eigenen PC erreichbar und weist Webseiten ab.
- Alles liegt in `%APPDATA%\Soundboard`.

## Was du beachten musst

- Benutze nur Sounds und Musik, die du verwenden darfst. Audio aus YouTube-Links zu laden verstößt in der Regel gegen die Nutzungsbedingungen von YouTube.
- Halte dich an die Regeln deines Servers. Manche verbieten Soundboards oder Stimmverzerrer.
- Nimm niemanden heimlich auf und gib dich nicht als eine echte Person aus.
- Decoy gehört nicht zu Rockstar Games, Cfx.re (FiveM), YouTube, VB-Audio oder Elgato.

Die vollständigen [Hinweise](installer/hinweise.txt) und [Lizenzen](installer/Lizenzen.txt) stehen auch im Programm unter Einrichten, ganz unten.

## Bestandteile

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-light.svg)](https://slint.dev)

Virtuelles Mikrofon: [VB-CABLE](https://www.vb-cable.com) von VB-Audio (Donationware). Links: [yt-dlp](https://github.com/yt-dlp/yt-dlp) und [QuickJS-NG](https://github.com/quickjs-ng/quickjs), beide lädt jeder selbst nach.

<details>
<summary>Entwickeln</summary>

- `crates/engine`: Audiokern ohne Plattformabhängigkeiten
- `crates/app`: Programm (Geräte, Tasten, Links, Oberfläche)
- `installer`: Inno Setup, Hinweise und Lizenzen
- `streamdeck`: Plugin für das Elgato Stream Deck

Testen mit `cargo test --release`, ohne Audiogeräte mit `SOUNDBOARD_NO_AUDIO=1`. Nach Änderungen an den Bibliotheken `python3 installer/lizenzen.py` ausführen.
</details>
