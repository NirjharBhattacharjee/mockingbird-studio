#!/bin/zsh
# Builds a release and writes mockingbird-studio.app into the target
# folder (CARGO_TARGET_DIR or target/), or into the folder given as the
# first argument. Installs nothing. Signs with sign-local.sh's certificate
# if it exists, so macOS keeps the app's permissions across rebuilds.
set -euo pipefail
REPO=${0:A:h:h}
TARGET=${CARGO_TARGET_DIR:-$REPO/target}
OUT=${1:-$TARGET}
APP=$OUT/mockingbird-studio.app

cargo build --release --locked -p mockingbird-studio --manifest-path "$REPO/Cargo.toml"

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$TARGET/release/mockingbird-studio" "$APP/Contents/MacOS/"
# The window's "How?" links open these copies.
cp "$REPO/docs/OBS.md" "$REPO/docs/STREAMING.md" "$APP/Contents/Resources/"
# The app's licence, the MIT notice for the code from before it, and the
# notices of the crates and fonts in the binary.
cp "$REPO/LICENSE" "$REPO/LICENSE-MIT" "$APP/Contents/Resources/"
python3 "$REPO/scripts/notices.py" "$APP/Contents/Resources"

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
ICONSET=$TMP/icon.iconset
mkdir "$ICONSET"
for s in 16 32 128 256 512; do
  sips -z $s $s "$REPO/app/icons/icon.png" --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) "$REPO/app/icons/icon.png" --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/icon.icns"

VERSION=$(cargo metadata --no-deps --format-version 1 --manifest-path "$REPO/Cargo.toml" |
  python3 -c 'import json, sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"] == "mockingbird-studio"))')
# LSUIElement: the encoder and the permission check, started from this
# bundle, show no Dock icon. The window makes itself an ordinary app.
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>mockingbird-studio</string>
  <key>CFBundleDisplayName</key><string>mockingbird studio</string>
  <key>CFBundleIdentifier</key><string>dev.mockingbird.studio</string>
  <key>CFBundleExecutable</key><string>mockingbird-studio</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>LSUIElement</key><true/>
  <key>NSCameraUsageDescription</key><string>Studio puts your camera in the stream.</string>
  <key>NSMicrophoneUsageDescription</key><string>Studio puts your voice in the stream.</string>
</dict>
</plist>
PLIST
if ! "$REPO/scripts/sign-local.sh" "$APP"; then
  echo "sign-local: certificate signing failed, signing ad hoc (grants won't carry over)" >&2
  codesign --force --sign - "$APP"
fi
echo "$APP"
