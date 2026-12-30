#!/usr/bin/env bash
# Assemble an Apple Silicon Studio bundle from prebuilt release binaries.
# Usage: package-macos.sh FIGCRAFT CLI RESUME_STUDIO OUTPUT_DIR STUDIO_UPDATE
set -euo pipefail
umask 022
export LC_ALL=C TZ=UTC
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
VERSION="${FIGCRAFT_STUDIO_VERSION:-0.22.0}"
if [[ $# -ne 5 || ! "$VERSION" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-beta\.(0|[1-9][0-9]*))?$ ]]; then
  echo "Usage: FIGCRAFT_STUDIO_VERSION=X.Y.Z[-beta.N] $0 FIGCRAFT CLI RESUME_STUDIO OUTPUT_DIR STUDIO_UPDATE" >&2
  exit 2
fi
for input in "$1" "$2" "$3" "$5"; do
  [[ -f "$input" && -x "$input" && "$(lipo -archs "$input")" == arm64 ]] || {
    echo "Expected an executable ARM64 Mach-O: $input" >&2
    exit 1
  }
done
if [[ "$("$1" --version)" != "FigCraft $VERSION" || "$("$2" --version)" != "figcraft-cli $VERSION" ]]; then
  echo "The GUI executable version must be FigCraft $VERSION" >&2
  exit 1
fi
mkdir -p "$4"
OUT="$(cd "$4" && pwd)"
APP_NAME="FigCraft Studio.app"
ZIP_NAME=FigCraft-Studio-macos-arm64.zip
for name in "$APP_NAME" "$ZIP_NAME" "$ZIP_NAME.sha256"; do
  if [[ -e "$OUT/$name" || -L "$OUT/$name" ]]; then
    echo "Output already exists: $OUT/$name" >&2
    exit 1
  fi
done
WORK="$(mktemp -d "$OUT/.studio-package.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
APP="$WORK/$APP_NAME"
BIN="$APP/Contents/MacOS"
RES="$APP/Contents/Resources"
PREVIEW="$RES/preview"
mkdir -p "$BIN" "$PREVIEW/design-deps" "$PREVIEW/design-fonts" "$RES/Licenses"
install -m 755 "$1" "$BIN/FigCraftStudio"
install -m 755 "$2" "$BIN/figcraft-cli"
install -m 755 "$3" "$BIN/resume_studio"
install -m 755 "$5" "$BIN/studio-update"
cp "$ROOT"/{LICENSE-MIT,LICENSE-APACHE,NOTICE,ATTRIBUTION.md} "$RES/"
FONTS="${CRAFT_FONTS_DIR:-$ROOT/../craft-fonts}"
for licence in "$FONTS"/fonts/*/OFL.txt; do
  [[ -f "$licence" ]] || continue
  cp "$licence" "$RES/Licenses/OFL-$(basename "$(dirname "$licence")").txt"
done
rsync -r --exclude /studio17/local --exclude __pycache__ --exclude .DS_Store --exclude '*.pyc' --exclude 'test_*' \
  --exclude node_modules --exclude design-deps --exclude design-fonts \
  "$ROOT/apps/figcraft/preview/" "$PREVIEW/"
if [[ -n "${FIGCRAFT_ICON_ARCHIVES:-}" ]]; then
  python3 -IB "$ROOT/packaging/studio/pack-icons.py" "$FIGCRAFT_ICON_ARCHIVES" "$RES/icons"
fi
if [[ -n "${FIGCRAFT_STYLE_SOURCE:-}" ]]; then
  python3 -IB "$PREVIEW/studio_packs.py" "$FIGCRAFT_STYLE_SOURCE" "$PREVIEW/studio18"
  python3 -IB "$PREVIEW/studio_visual.py" "$PREVIEW/studio18"
fi
# Local skill snapshots belong to the owner of the private build only.
if [[ "${FIGCRAFT_PERSONAL_SKILLS:-0}" == 1 ]]; then
  python3 -B "$ROOT/packaging/studio/pack-skills.py" "$PREVIEW"
fi
cp "$ROOT/packaging/studio/design-deps/"{package.json,package-lock.json} "$PREVIEW/design-deps/"
(
  cd "$PREVIEW/design-deps"
  npm ci --no-audit --no-fund --no-bin-links --ignore-scripts --include=optional --include=dev
  # Portable npm launchers allow generated projects to run without bundle symlinks.
  mkdir -p node_modules/.bin
  for entry in vite:../vite/bin/vite.js tsc:../typescript/bin/tsc tsserver:../typescript/bin/tsserver; do
    name="${entry%%:*}"; target="${entry#*:}"
    printf '#!/bin/sh\nexec node "$(dirname "$0")/%s" "$@"\n' "$target" >"node_modules/.bin/$name"
    chmod 755 "node_modules/.bin/$name"
  done
  node node_modules/vite/bin/vite.js --version
  node node_modules/typescript/bin/tsc --version
  node_modules/esbuild/bin/esbuild --version
)
cp "$PREVIEW/design-deps/node_modules/typescript/lib/typescript.js" "$PREVIEW/typescript.js"
cp "$PREVIEW/design-deps/node_modules/typescript/LICENSE.txt" "$RES/Licenses/TypeScript.txt"
cp "$PREVIEW/design-deps/node_modules/typescript/ThirdPartyNoticeText.txt" "$RES/Licenses/TypeScript-ThirdPartyNoticeText.txt"
# IBM Plex Sans Thai (OFL-1.1), matching the previous Studio distribution byte-for-byte.
FONT_BASE=https://raw.githubusercontent.com/google/fonts/ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9/ofl/ibmplexsansthai
while read -r checksum filename; do
  remote="IBMPlexSansThai-$filename"
  [[ "$filename" == OFL.txt ]] && remote="$filename"
  curl --fail --silent --show-error --location --retry 3 "$FONT_BASE/$remote" -o "$PREVIEW/design-fonts/$filename"
  (cd "$PREVIEW/design-fonts" && printf '%s  %s\n' "$checksum" "$filename" | shasum -a 256 -c)
done < "$ROOT/packaging/studio/design-fonts.sha256"
ICONSET="$WORK/FigCraft.iconset"
mkdir "$ICONSET"
for size in 16 32 128 256 512; do
  cp "$ROOT/assets/app-icon/figcraft-$size.png" "$ICONSET/icon_${size}x${size}.png"
  cp "$ROOT/assets/app-icon/figcraft-$((size*2)).png" "$ICONSET/icon_${size}x${size}@2x.png"
done
iconutil -c icns -o "$RES/FigCraft.icns" "$ICONSET"
python3 - "$APP/Contents/Info.plist" "$VERSION" "$(git -C "$ROOT" rev-parse HEAD)" <<'PY'
import plistlib
import sys
path, version, commit = sys.argv[1:]
base = version.split("-")[0]
with open(path, "wb") as stream:
    plistlib.dump({
        "CFBundleDevelopmentRegion": "en", "CFBundleDisplayName": "FigCraft Studio",
        "CFBundleExecutable": "FigCraftStudio", "CFBundleIconFile": "FigCraft",
        "CFBundleIdentifier": "local.figcraft.studio", "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleName": "FigCraft Studio", "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": base, "CFBundleVersion": base,
        "FigCraftVersion": version, "FigCraftBuildCommit": commit,
        "LSApplicationCategoryType": "public.app-category.graphics-design",
        "NSBonjourServices": ["_figcraft._tcp"],
        "NSLocalNetworkUsageDescription": "Find and connect to offline teams on your local network.",
        "LSMinimumSystemVersion": "11.0", "NSHighResolutionCapable": True,
        "NSRequiresAquaSystemAppearance": False, "NSSupportsAutomaticGraphicsSwitching": True,
    }, stream)
PY
plutil -lint "$APP/Contents/Info.plist"
printf 'APPL????' > "$APP/Contents/PkgInfo"
if [[ -n "$(find "$APP" -type l -print -quit)" ]]; then
  echo "Unexpected symlink in Studio bundle" >&2
  exit 1
fi
# Sign all executable Mach-O files, including npm native modules, before sealing the app.
while IFS= read -r -d '' binary; do
  if file -b "$binary" | grep -q Mach-O; then
    codesign --force --sign - --timestamp=none "$binary"
  fi
done < <(find "$APP" -type f -perm -111 -print0)
codesign --force --sign - --timestamp=none "$APP"
codesign --verify --deep --strict "$APP"
# Normalize archive timestamps to the commit time (or SOURCE_DATE_EPOCH).
epoch="${SOURCE_DATE_EPOCH:-$(git -C "$ROOT" show -s --format=%ct HEAD)}"
python3 - "$APP" "$epoch" <<'PY'
from pathlib import Path
import os
import sys
root = Path(sys.argv[1])
when = int(sys.argv[2])
for path in sorted(root.rglob("*"), reverse=True):
    os.utime(path, (when, when))
os.utime(root, (when, when))
PY
ditto -c -k --keepParent --norsrc "$APP" "$WORK/$ZIP_NAME"
(cd "$WORK" && shasum -a 256 "$ZIP_NAME" > "$ZIP_NAME.sha256" && shasum -a 256 -c "$ZIP_NAME.sha256")
for name in "$APP_NAME" "$ZIP_NAME" "$ZIP_NAME.sha256"; do
  mv "$WORK/$name" "$OUT/$name"
done
printf 'Packaged %s at %s\n' "$VERSION" "$OUT"
