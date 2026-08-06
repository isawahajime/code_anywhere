#!/usr/bin/env bash
# Build the distribution DMG for anywhere (macOS).
#
# Custom layout instead of tauri's default: no Applications symlink (the app
# self-installs on double-click), fixed window, designed background, hidden
# file extension. Run after `npx tauri build`.
set -euo pipefail

APP_DIR="$(cd "$(dirname "${BASH_SOURCE[0]:-$0}")/.." && pwd)"
# Override APP_BUNDLE for non-default targets (e.g. universal builds in CI).
APP_BUNDLE="${APP_BUNDLE:-$APP_DIR/src-tauri/target/release/bundle/macos/anywhere.app}"
BACKGROUND="$APP_DIR/src-tauri/icons/dmg-background.png"
VERSION=$(python3 -c "import json;print(json.load(open('$APP_DIR/src-tauri/tauri.conf.json'))['version'])")
ARCH=$(uname -m | sed 's/x86_64/x64/;s/arm64/aarch64/')
OUT_DIR="$APP_DIR/src-tauri/target/release/bundle/dmg"
OUT_DMG="$OUT_DIR/anywhere_${VERSION}_${ARCH}.dmg"
VOL_NAME="anywhere"

[[ -d "$APP_BUNDLE" ]] || { echo "error: build the app first (npx tauri build)"; exit 1; }
mkdir -p "$OUT_DIR"

STAGING=$(mktemp -d)
RW_DMG=$(mktemp -u).dmg
trap 'rm -rf "$STAGING" "$RW_DMG"' EXIT

cp -R "$APP_BUNDLE" "$STAGING/"
mkdir "$STAGING/.background"
cp "$BACKGROUND" "$STAGING/.background/bg.png"

# Hide the ".app" extension on the Finder label (SetFile is the reliable way;
# the AppleScript below is a fallback for machines without Xcode CLT).
if command -v SetFile >/dev/null 2>&1; then
  SetFile -a E "$STAGING/anywhere.app"
fi

# Detach any leftover mount of OUR volume: the exact name, or the "anywhere 2"
# style suffix Finder appends to duplicates. A bare ${VOL_NAME}* would also
# match an unrelated volume that merely starts with "anywhere".
for vol in "/Volumes/${VOL_NAME}" "/Volumes/${VOL_NAME} "[0-9]*; do
  [[ -d "$vol" ]] && hdiutil detach "$vol" -quiet 2>/dev/null || true
done

# Size with headroom instead of a fixed number, so a bigger app build never
# silently turns this line into the failure point.
SIZE_MB=$(( $(du -sm "$STAGING" | cut -f1) + 16 ))
hdiutil create -srcfolder "$STAGING" -volname "$VOL_NAME" -fs HFS+ \
  -format UDRW -size "${SIZE_MB}m" "$RW_DMG" -quiet

MOUNT_OUT=$(hdiutil attach "$RW_DMG" -readwrite -noverify -noautoopen)
DEVICE=$(echo "$MOUNT_OUT" | awk 'NR==1{print $1}')
sleep 1

# Finder layout: fixed 540x380 window, background, centered icon, no chrome.
# Soft-fail on CI runners where Finder scripting may be unavailable —
# the DMG still works, just without the designed layout.
osascript <<APPLESCRIPT || echo "warning: Finder layout failed; DMG will use default appearance"
tell application "Finder"
  tell disk "$VOL_NAME"
    open
    set current view of container window to icon view
    set toolbar visible of container window to false
    set statusbar visible of container window to false
    set pathbar visible of container window to false
    set the bounds of container window to {200, 120, 740, 528}
    set viewOptions to the icon view options of container window
    set arrangement of viewOptions to not arranged
    set icon size of viewOptions to 128
    set text size of viewOptions to 12
    set background picture of viewOptions to file ".background:bg.png"
    set position of item "anywhere.app" of container window to {270, 150}
    set extension hidden of item "anywhere.app" to true
    update without registering applications
    delay 1
    close
  end tell
end tell
APPLESCRIPT

sync
hdiutil detach "$DEVICE" -quiet
rm -f "$OUT_DMG"
hdiutil convert "$RW_DMG" -format UDZO -imagekey zlib-level=9 -o "$OUT_DMG" -quiet
echo "DMG written: $OUT_DMG"
