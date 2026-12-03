# Brief: Soundboard für FiveM (Arbeitstitel)

Stand: 3. Dezember 2026. Entwurf, noch nicht freigegeben. Es ist noch kein Code geschrieben.

## Ziel

Ein kleines Windows-Programm, das Mikrofon, Sounds und Musik zu einem sauberen Signal mischt.
FiveM bekommt dieses Signal als Mikrofon. Andere Spieler hören Stimme, Effekte und Musik zusammen.

## Deine Entscheidungen

| Thema | Entscheidung |
|---|---|
| Spiel-PC | Eigener Windows-PC. Entwickelt wird auf dem Mac |
| FiveM | GTA V Legacy, FiveM-Voice / pma-voice |
| Sprechen | Push-to-Talk, du hältst die Taste selbst. Die App simuliert keine Tastendrücke |
| Virtuelles Mikrofon | VB-CABLE |
| Audio-Setup | Mikrofon und Kopfhörer |
| Steuerung | Tastatur-Hotkeys, Stream Deck, MIDI-Pad, Handy/Tablet |
| Karaoke-Extras | Tonart ändern, Auto-Tune, Songtexte |
| Gesang entfernen | Entfällt |
| Stimmverzerrer | Vor allem Krimi-Klang, gut verständlich |
| Design | Ruhig und minimal |
| Im Spiel | Mal sichtbar auf dem zweiten Bildschirm, mal im Infobereich |
| Verbreitung | Erst nur du, später kostenloser Download |
| Test und Build | Privates GitHub-Repo baut die Windows-Installer, du testest |
| Reihenfolge | Drei Etappen, Test nach jeder Etappe |

## Feste Bedingung: minimale Ressourcen

FiveM hat immer Vorrang. Die folgenden Werte sind Ziele. Gemessen wird auf deinem PC.

- Audiokern mit aktiven Stimmeffekten: unter 1 % CPU-Gesamtlast
- Arbeitsspeicher im Infobereich: unter 60 MB
- Im Infobereich: Oberfläche entladen, keine Grafikkarten-Last
- Sichtbar: Oberfläche zeichnet nur bei Änderungen neu
- Kein mitgelieferter Browser, kein Electron
- Ein Effekt, der aus ist, rechnet nicht
- Das Werkzeug für Links läuft nur beim Laden, mit niedriger Priorität, und beendet sich danach
- Auto-Tune kommt nur in die Version, wenn das CPU-Ziel hält

## Etappe 1: Audiokern

**Sounds**
- Eigene Dateien importieren (MP3, WAV, OGG, M4A, FLAC), benennen, in Seiten ordnen
- Auslösen per Klick oder globalem Hotkey, mehrere gleichzeitig, Lautstärke je Sound
- Ein Hotkey stoppt alles

**Links**
- YouTube-Link einfügen, Audio laden, abspielen, pausieren, springen
- Vor dem Start vollständig geladen, damit nichts stockt

**Stimme**
- Presets: Krimi, Heller, Dunkler, Megafon, Funkgerät, Helikopter-Funk mit Rotorgeräusch
- Freie Regler, eigene Presets, Hotkeys zum Umschalten

**Mischung**
- Alle Quellen auf gleiche Lautheit gebracht, Begrenzer gegen Übersteuern
- Getrennte Regler für Stimme, Musik und Sounds. Keine automatische Absenkung, außer du schaltest sie ein
- Hall auf der Stimme für Karaoke
- Takt-Ausgleich: Du hörst die Musik etwas früher, als dein Gesang in der App ankommt. Die App misst das einmal und verschiebt die Musik im Mix für die anderen passend
- Für Mono ausgelegt, weil FiveM das Mikrofon in Mono überträgt

**Mithören**
- Musik und Sounds auf deinen Kopfhörern, eigene Stimme auf Wunsch

**Installation**
- Installer mit Einrichtungs-Assistent: VB-CABLE, Mikrofon, Kopfhörer, Testaufnahme

## Etappe 2: Karaoke

Tonart ändern, Auto-Tune, Songtexte, sofern für den Song verfügbar.

## Etappe 3: Steuerung

Stream Deck, MIDI-Pad, Bedienseite für Handy und Tablet im Heimnetz.

## Annahmen, bitte prüfen

- Eigenständiges Programm statt Localhost-Seite: globale Hotkeys und geringe Verzögerung gehen im Browser nicht zuverlässig
- Windows 10 und 11, 64 Bit
- Oberfläche zuerst auf Deutsch, Englisch vor der Veröffentlichung
- Kein Konto, keine Telemetrie, alles bleibt lokal
- Lenis und GSAP entfallen, weil es keine Website ist und beides Ressourcen kostet
- Technik: Rust. Installation auf dem Mac ist erlaubt, sobald dieser Brief freigegeben ist

## Grenzen, die die App nicht ändern kann

- FiveM Legacy überträgt Mono, laut Quellcode mit 48 kbit/s als Standard. Karaoke klingt deshalb nie wie das Original
- FiveM filtert das Mikrofon standardmäßig als Sprache. Bei pma-voice schaltet `/setvoiceintent music` das ab, sofern der Server es erlaubt. Nach dem Verlassen des Servers gilt wieder Sprache
- Die automatische Pegelregelung von FiveM bleibt an. Wie stark sie den Mix verändert, zeigt erst der Test im Spiel
- Ein Stimmverzerrer garantiert keine Anonymität

## Vor der Veröffentlichung zu klären

- YouTube: Audio aus Links zu ziehen verstößt in der Regel gegen die Nutzungsbedingungen. Nutzer laden diese Komponente selbst nach
- VB-CABLE: Mitliefern erlaubt, wenn Herkunft (www.vb-cable.com) und Spendenhinweis klar genannt sind
- Ohne kostenpflichtiges Code-Zertifikat warnt Windows beim Installieren
- Endgültiger Name

## Abnahme Etappe 1

- Testaufnahme ohne Knacken, Übersteuern oder Aussetzer
- Stimme und Musik im Mix im Takt
- Mitspieler bestätigen im Spiel: beides verständlich, gleich laut
- Ressourcen-Ziele auf deinem PC gemessen, während FiveM läuft
