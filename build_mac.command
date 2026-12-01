#!/bin/bash
# Build macOS d'inspecto : application universelle (Apple Silicon + Intel) et outil en ligne de
# commande, FFmpeg embarqué. Résultat : dist/mac/inspecto_vX.Y.Z_mac.dmg (les fichiers Windows de
# dist/ sont gardés).
#
# Signature : avec ton certificat « Developer ID Application » s'il est installé, sinon signature
# locale (ad hoc). Notarisation avec le profil du trousseau « inspecto-notarization » (créé avec
#   xcrun notarytool store-credentials inspecto-notarization), ou celui donné par NOTARY_PROFILE.

set -euo pipefail
cd "$(dirname "$0")"
finish() { echo; read -r -p "Press Enter to close." _ || true; }
trap finish EXIT

VERSION="$(sed -n 's/.*"version" *: *"\([^"]*\)".*/\1/p' version.json | head -1)"
FF="vendor/ffmpeg/mac"
command -v cargo >/dev/null || { echo "Rust is not installed: https://rustup.rs"; exit 1; }
# FFmpeg : compilé au premier build (~15 min), réutilisé ensuite.
scripts/fetch_ffmpeg.sh mac

rustup target add aarch64-apple-darwin x86_64-apple-darwin >/dev/null
for T in aarch64-apple-darwin x86_64-apple-darwin; do
  echo "Building $T..."
  MACOSX_DEPLOYMENT_TARGET=11.0 cargo build --release --target "$T" -p inspecto-gui -p inspecto-cli
done

OUT="dist/mac"
APP="$OUT/inspecto.app"
mkdir -p "$OUT"
rm -rf "$APP" "$OUT/inspecto-cli" "$OUT"/inspecto_v*_mac.zip "$OUT"/inspecto-cli_v*_mac.zip "$OUT"/inspecto_v*_mac.dmg
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$OUT/inspecto-cli"

lipo -create -output "$APP/Contents/MacOS/inspecto" \
  target/aarch64-apple-darwin/release/inspecto-app target/x86_64-apple-darwin/release/inspecto-app
cp "$FF/ffmpeg" "$FF/ffprobe" "$APP/Contents/MacOS/"
cp THIRD_PARTY_NOTICES.md "$APP/Contents/Resources/"
cp assets/icon/inspecto.icns "$APP/Contents/Resources/inspecto.icns"
[[ -f "$FF/LICENSE.txt" ]] && cp "$FF/LICENSE.txt" "$APP/Contents/Resources/FFMPEG_LICENSE.txt"

lipo -create -output "$OUT/inspecto-cli/inspecto" \
  target/aarch64-apple-darwin/release/inspecto target/x86_64-apple-darwin/release/inspecto
cp "$FF/ffmpeg" "$FF/ffprobe" "$OUT/inspecto-cli/"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>inspecto</string>
  <key>CFBundleDisplayName</key><string>inspecto</string>
  <key>CFBundleIdentifier</key><string>fr.just-edit.inspecto</string>
  <key>CFBundleExecutable</key><string>inspecto</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleIconFile</key><string>inspecto</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST

IDENTITY="$(security find-identity -v -p codesigning 2>/dev/null | grep 'Developer ID Application' | head -1 | sed 's/.*"\(.*\)".*/\1/' || true)"
if [[ -n "$IDENTITY" ]]; then
  echo "Signing with: $IDENTITY"
  SIGN=(codesign --force --options runtime --timestamp -s "$IDENTITY")
else
  echo "No Developer ID certificate: ad hoc signature (Gatekeeper will warn on other Macs)."
  SIGN=(codesign --force -s -)
fi
for F in "$APP/Contents/MacOS/ffmpeg" "$APP/Contents/MacOS/ffprobe" "$APP/Contents/MacOS/inspecto" \
         "$OUT/inspecto-cli/inspecto" "$OUT/inspecto-cli/ffmpeg" "$OUT/inspecto-cli/ffprobe"; do
  "${SIGN[@]}" "$F"
done
"${SIGN[@]}" "$APP"

# Installeur DMG : l'appli, un raccourci vers Applications (glisser-déposer) et l'outil en ligne de
# commande. hdiutil est fourni avec macOS : aucune dépendance de plus.
DMG="$OUT/inspecto_v${VERSION}_mac.dmg"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"; finish' EXIT
ditto "$APP" "$STAGE/inspecto.app"
ln -s /Applications "$STAGE/Applications"
ditto "$OUT/inspecto-cli" "$STAGE/Command line tool"
hdiutil create -volname "inspecto ${VERSION}" -srcfolder "$STAGE" -fs HFS+ -format UDZO -ov "$DMG" >/dev/null
if [[ -n "$IDENTITY" ]]; then codesign --force --timestamp -s "$IDENTITY" "$DMG"; fi

NOTARY_PROFILE="${NOTARY_PROFILE:-inspecto-notarization}"
if [[ -z "$IDENTITY" ]]; then
  echo "Not notarised: a Developer ID signature is required."
elif ! xcrun notarytool history --keychain-profile "$NOTARY_PROFILE" >/dev/null 2>&1; then
  echo "Not notarised: keychain profile \"$NOTARY_PROFILE\" not found."
  echo "Create it once with: xcrun notarytool store-credentials $NOTARY_PROFILE"
else
  # La notarisation du DMG couvre tout ce qu'il contient (appli et outil en ligne de commande).
  echo "Notarising with profile $NOTARY_PROFILE..."
  xcrun notarytool submit "$DMG" --keychain-profile "$NOTARY_PROFILE" --wait
  xcrun stapler staple "$DMG"
  xcrun stapler staple "$APP"
fi
echo "Done: $DMG"
