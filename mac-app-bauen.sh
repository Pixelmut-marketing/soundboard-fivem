#!/bin/sh
# Baut dist/Soundboard.app zum Ausprobieren auf dem Mac. Nichts wird installiert:
# Das Programm liegt nur in diesem Ordner, seine Daten unter ~/Library/Application Support/Soundboard.
set -e
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
cargo build -q -p soundboard --release

A=dist/Soundboard.app
V=$(sed -n 's/^version = "\(.*\)"/\1/p' crates/app/Cargo.toml | head -1)
rm -rf "$A"; mkdir -p "$A/Contents/MacOS" "$A/Contents/Resources"
cp target/release/soundboard "$A/Contents/MacOS/soundboard"

# Symbol aus der 256er-Stufe der Windows-Datei
T=$(mktemp -d); I="$T/Soundboard.iconset"; mkdir "$I"
python3 - crates/app/assets/icon.ico "$T/icon256.png" <<'E'
import struct, sys
d = open(sys.argv[1], 'rb').read()
for i in range(struct.unpack('<H', d[4:6])[0]):
    e = d[6 + 16 * i: 22 + 16 * i]
    if e[0] == 0:
        size, off = struct.unpack('<II', e[8:16]); open(sys.argv[2], 'wb').write(d[off:off + size])
E
for s in 16 32 128 256; do
  sips -z $s $s "$T/icon256.png" --out "$I/icon_${s}x${s}.png" >/dev/null
  d=$((s * 2)); [ $d -le 256 ] && sips -z $d $d "$T/icon256.png" --out "$I/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$I" -o "$A/Contents/Resources/Soundboard.icns"; rm -rf "$T"

cat > "$A/Contents/Info.plist" <<E
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Soundboard</string>
  <key>CFBundleDisplayName</key><string>Soundboard</string>
  <key>CFBundleIdentifier</key><string>de.pixelmut.soundboard</string>
  <key>CFBundleExecutable</key><string>soundboard</string>
  <key>CFBundleIconFile</key><string>Soundboard</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$V</string>
  <key>CFBundleVersion</key><string>$V</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>Das Soundboard mischt deine Stimme mit Sounds und Musik.</string>
</dict></plist>
E
codesign --force --sign - "$A" 2>/dev/null
echo "$A"
