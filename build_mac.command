#!/bin/bash
# Build macOS d'inspecto : application universelle (Apple Silicon + Intel) et outil en ligne de
# commande, FFmpeg embarqué. Résultat : dist/mac/inspecto_vX.Y.Z_mac.dmg (les fichiers Windows de
# dist/ sont gardés).
#
# Signature : avec ton certificat « Developer ID Application » s'il est installé, sinon signature
# locale (ad hoc). Notarisation avec le profil du trousseau « inspecto-notarization » (créé avec
#   xcrun notarytool store-credentials inspecto-notarization), ou celui donné par NOTARY_PROFILE.
# L'appli puis le DMG sont notarisés et agrafés ; le build se termine par le contrôle de
# Gatekeeper sur l'appli du DMG. Sans notarisation réussie, le DMG est nommé « NOT_NOTARISED ».

set -euo pipefail
cd "$(dirname "$0")"
STAGE=""
finish() {
  CODE=$?
  [[ -z "$STAGE" ]] || rm -rf "$STAGE"
  echo
  [[ $CODE == 0 ]] || echo "*** BUILD FAILED: nothing to publish. ***"
  read -r -p "Press Enter to close." _ || true
}
trap finish EXIT

VERSION="$(sed -n 's/.*"version" *: *"\([^"]*\)".*/\1/p' version.json | head -1)"
CARGO_VERSION="$(sed -n 's/^version *= *"\([^"]*\)".*/\1/p' Cargo.toml | head -1)"
[[ -n "$VERSION" && "$VERSION" == "$CARGO_VERSION" ]] || { echo "Version mismatch: version.json says \"$VERSION\", Cargo.toml says \"$CARGO_VERSION\"."; exit 1; }
FF="vendor/ffmpeg/mac"
command -v cargo >/dev/null && command -v rustup >/dev/null || { echo "Rust (rustup) is not installed: https://rustup.rs"; exit 1; }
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
rm -rf "$APP" "$OUT/inspecto-cli" "$OUT"/inspecto_v*_mac.zip "$OUT"/inspecto-cli_v*_mac.zip "$OUT"/inspecto_v*_mac*.dmg
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$OUT/inspecto-cli"

lipo -create -output "$APP/Contents/MacOS/inspecto" \
  target/aarch64-apple-darwin/release/inspecto-app target/x86_64-apple-darwin/release/inspecto-app
cp "$FF/ffmpeg" "$FF/ffprobe" "$APP/Contents/MacOS/"
cp THIRD_PARTY_NOTICES.md "$APP/Contents/Resources/"
cp assets/icon/inspecto.icns "$APP/Contents/Resources/inspecto.icns"
cp "$FF/LICENSE.txt" "$APP/Contents/Resources/FFMPEG_LICENSE.txt"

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

# Notarisation. Renvoie 0 si Apple accepte le fichier ; sinon affiche la raison (journal d'Apple).
NOTARY_PROFILE="${NOTARY_PROFILE:-inspecto-notarization}"
notarise() {
  local FILE="$1" OUTPUT ID STATUS
  echo "Notarising $(basename "$FILE") with profile $NOTARY_PROFILE (a few minutes)..."
  OUTPUT="$(xcrun notarytool submit "$FILE" --keychain-profile "$NOTARY_PROFILE" --wait 2>&1)" || true
  ID="$(echo "$OUTPUT" | sed -n 's/^ *id: *//p' | head -1)"
  STATUS="$(echo "$OUTPUT" | sed -n 's/^ *status: *//p' | tail -1)"
  if [[ "$STATUS" == "Accepted" ]]; then
    echo "Apple accepted $(basename "$FILE")."
    return 0
  fi
  echo "Apple did NOT accept $(basename "$FILE") (status: ${STATUS:-unknown})."
  echo "$OUTPUT" | tail -8
  if [[ -n "$ID" ]]; then
    echo "--- Apple's log ---"
    xcrun notarytool log "$ID" --keychain-profile "$NOTARY_PROFILE" 2>&1 | head -60 || true
  fi
  return 1
}

# Peut-on notariser ? « ready », ou la raison pour laquelle on ne peut pas.
NOTARY="ready"
if [[ -z "$IDENTITY" ]]; then
  NOTARY="no Developer ID certificate in the keychain"
else
  CHECK="$(xcrun notarytool history --keychain-profile "$NOTARY_PROFILE" 2>&1)" || {
    if echo "$CHECK" | grep -q "No Keychain password item"; then
      NOTARY="keychain profile \"$NOTARY_PROFILE\" not found on this Mac (create it once with: xcrun notarytool store-credentials $NOTARY_PROFILE)"
    else
      NOTARY="Apple's notary service could not be reached or refused the profile: $(echo "$CHECK" | head -2 | tr '\n' ' ')"
    fi
  }
fi

STAGE="$(mktemp -d)"
NOTARISED=0
if [[ "$NOTARY" == "ready" ]]; then
  # L'appli d'abord : son ticket est agrafé dans l'appli elle-même, celle que l'utilisateur
  # glissera dans Applications. Elle s'ouvrira alors aussi sur un Mac hors ligne.
  ditto -c -k --keepParent "$APP" "$STAGE/inspecto.zip"
  notarise "$STAGE/inspecto.zip" && xcrun stapler staple "$APP" && NOTARISED=1
  rm -f "$STAGE/inspecto.zip"
fi

# Installeur DMG : l'appli, un raccourci vers Applications (glisser-déposer) et l'outil en ligne de
# commande. hdiutil est fourni avec macOS : aucune dépendance de plus.
DMG="$OUT/inspecto_v${VERSION}_mac.dmg"
ditto "$APP" "$STAGE/inspecto.app"
ln -s /Applications "$STAGE/Applications"
ditto "$OUT/inspecto-cli" "$STAGE/Command line tool"
hdiutil create -volname "inspecto ${VERSION}" -srcfolder "$STAGE" -fs HFS+ -format UDZO -ov "$DMG" >/dev/null
if [[ -n "$IDENTITY" ]]; then codesign --force --timestamp -s "$IDENTITY" "$DMG"; fi

if [[ $NOTARISED == 1 ]]; then
  # Le DMG ensuite : sa notarisation couvre aussi l'outil en ligne de commande.
  NOTARISED=0
  notarise "$DMG" && xcrun stapler staple "$DMG" && NOTARISED=1
fi

# Contrôle qui fait foi : l'appli du DMG monté, vue par Gatekeeper comme sur le Mac d'un utilisateur.
if [[ $NOTARISED == 1 ]]; then
  MOUNT="$(mktemp -d)"
  hdiutil attach "$DMG" -nobrowse -readonly -mountpoint "$MOUNT" >/dev/null
  VERDICT="$(spctl -a -t exec -vv "$MOUNT/inspecto.app" 2>&1 || true)"
  hdiutil detach "$MOUNT" >/dev/null || true
  rmdir "$MOUNT" 2>/dev/null || true
  echo "$VERDICT"
  if ! echo "$VERDICT" | grep -q "source=Notarized Developer ID"; then
    NOTARISED=0
    NOTARY="Gatekeeper does not see the app of the DMG as notarised"
  fi
fi

echo
if [[ $NOTARISED == 1 ]]; then
  echo "=== NOTARISED. Ready to publish: $DMG ==="
else
  # Un DMG non notarisé ne porte pas le nom du fichier à publier.
  BAD="$OUT/inspecto_v${VERSION}_mac_NOT_NOTARISED.dmg"
  mv "$DMG" "$BAD"
  [[ "$NOTARY" == "ready" ]] && NOTARY="Apple refused the app or the DMG, see above"
  echo "=== NOT NOTARISED: $NOTARY ==="
  echo "=== For your own tests only, do not publish: $BAD ==="
fi
