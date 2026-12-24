#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

BINARY="$REPO_ROOT/target/aarch64-apple-darwin/release/todo-txt-rs"
VERSION=""
BUNDLE_VERSION=""
MIN_MACOS="${MACOSX_DEPLOYMENT_TARGET:-11.0}"
ICON="$REPO_ROOT/assets/icon.png"
OUTPUT_DIR=""
DMG_NAME="Todo-Txt-macos-arm64.dmg"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary)
      BINARY="$2"
      shift 2
      ;;
    --version)
      VERSION="$2"
      shift 2
      ;;
    --bundle-version)
      BUNDLE_VERSION="$2"
      shift 2
      ;;
    --min-macos)
      MIN_MACOS="$2"
      shift 2
      ;;
    --icon)
      ICON="$2"
      shift 2
      ;;
    --output-dir)
      OUTPUT_DIR="$2"
      shift 2
      ;;
    --dmg-name)
      DMG_NAME="$2"
      shift 2
      ;;
    *)
      echo "Unknown argument: $1" >&2
      exit 1
      ;;
  esac
done

if [[ -z "$VERSION" ]]; then
  VERSION="$(python3 - "$REPO_ROOT/Cargo.toml" <<'PY'
import re, sys
text = open(sys.argv[1], encoding="utf-8").read()
m = re.search(r'^version\s*=\s*"([^"]+)"', text, re.MULTILINE)
if not m:
    sys.exit("Could not find version in Cargo.toml")
print(m.group(1))
PY
)"
fi

if [[ -z "$BUNDLE_VERSION" ]]; then
  BUNDLE_VERSION="$(python3 - "$VERSION" <<'PY'
import re, sys
m = re.match(r'^v?([0-9]+\.[0-9]+\.[0-9]+)', sys.argv[1])
print(m.group(1) if m else "0.1.0")
PY
)"
fi

if [[ -z "$OUTPUT_DIR" ]]; then
  OUTPUT_DIR="$(dirname "$BINARY")"
fi

PLIST_TEMPLATE="$SCRIPT_DIR/Info.plist.template"

for required_file in "$BINARY" "$ICON" "$PLIST_TEMPLATE"; do
  if [[ ! -f "$required_file" ]]; then
    echo "Missing required file: $required_file" >&2
    exit 1
  fi
done

for tool in sips iconutil plutil codesign ditto hdiutil shasum python3; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "Missing required tool: $tool" >&2
    exit 1
  fi
done

mkdir -p "$OUTPUT_DIR"
OUTPUT_DIR="$(cd "$OUTPUT_DIR" && pwd)"

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

APP_BUNDLE="$WORK_DIR/Todo.txt.app"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources"

cp "$BINARY" "$APP_BUNDLE/Contents/MacOS/todo-txt-rs"
chmod 755 "$APP_BUNDLE/Contents/MacOS/todo-txt-rs"

printf 'APPL????' > "$APP_BUNDLE/Contents/PkgInfo"

ICONSET_DIR="$WORK_DIR/AppIcon.iconset"
mkdir -p "$ICONSET_DIR"

icon_specs=(
  "icon_16x16.png:16"
  "icon_16x16@2x.png:32"
  "icon_32x32.png:32"
  "icon_32x32@2x.png:64"
  "icon_128x128.png:128"
  "icon_128x128@2x.png:256"
  "icon_256x256.png:256"
  "icon_256x256@2x.png:512"
  "icon_512x512.png:512"
  "icon_512x512@2x.png:1024"
)

for spec in "${icon_specs[@]}"; do
  name="${spec%%:*}"
  px="${spec##*:}"
  sips -s format png -z "$px" "$px" "$ICON" --out "$ICONSET_DIR/$name" >/dev/null
done

iconutil -c icns "$ICONSET_DIR" -o "$APP_BUNDLE/Contents/Resources/AppIcon.icns"

python3 - "$PLIST_TEMPLATE" "$APP_BUNDLE/Contents/Info.plist" "$VERSION" "$BUNDLE_VERSION" "$MIN_MACOS" <<'PY'
import html, sys
tpl_path, out_path, app_ver, bundle_ver, min_macos = sys.argv[1:6]
content = open(tpl_path, encoding="utf-8").read()
content = (
    content.replace("@APP_VERSION@", html.escape(app_ver, quote=False))
    .replace("@BUNDLE_VERSION@", html.escape(bundle_ver, quote=False))
    .replace("@MIN_MACOS_VERSION@", html.escape(min_macos, quote=False))
)
with open(out_path, "w", encoding="utf-8") as f:
    f.write(content)
PY

plutil -lint "$APP_BUNDLE/Contents/Info.plist"

codesign --force --deep --sign - "$APP_BUNDLE"
codesign --verify --deep --strict --verbose=2 "$APP_BUNDLE"

rm -rf "$OUTPUT_DIR/Todo.txt.app"
ditto "$APP_BUNDLE" "$OUTPUT_DIR/Todo.txt.app"

DMG_STAGE="$WORK_DIR/dmg-stage"
mkdir -p "$DMG_STAGE"
ditto "$APP_BUNDLE" "$DMG_STAGE/Todo.txt.app"
ln -s /Applications "$DMG_STAGE/Applications"

DMG_PATH="$OUTPUT_DIR/$DMG_NAME"
rm -f "$DMG_PATH" "${DMG_PATH}.sha256"

dmg_created=false
for attempt in 1 2 3; do
  if hdiutil create -volname "Todo.txt" -srcfolder "$DMG_STAGE" -ov -format UDZO "$DMG_PATH"; then
    dmg_created=true
    break
  fi
  echo "hdiutil create attempt $attempt failed; retrying in 2s..." >&2
  sleep 2
done

if [[ "$dmg_created" != "true" ]]; then
  echo "hdiutil create failed after 3 attempts" >&2
  exit 1
fi

hdiutil verify "$DMG_PATH"

SHA256="$(shasum -a 256 "$DMG_PATH" | awk '{print tolower($1)}')"
printf '%s  %s\n' "$SHA256" "$DMG_NAME" > "${DMG_PATH}.sha256"

BINARY_BYTES="$(wc -c < "$BINARY" | tr -d ' ')"
DMG_BYTES="$(wc -c < "$DMG_PATH" | tr -d ' ')"
python3 - "$BINARY" "$BINARY_BYTES" "$DMG_NAME" "$DMG_BYTES" "$SHA256" <<'PY'
import os, sys
bin_path, bin_bytes, dmg_name, dmg_bytes, sha = sys.argv[1:6]
bin_bytes = int(bin_bytes)
dmg_bytes = int(dmg_bytes)
print(f"{os.path.basename(bin_path)}: {bin_bytes / (1024 * 1024):.2f} MB ({bin_bytes} bytes)")
print(f"{dmg_name}: {dmg_bytes / (1024 * 1024):.2f} MB ({dmg_bytes} bytes)")
print(f"Generated {dmg_name}.sha256 ({sha})")
PY
