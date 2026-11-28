#!/bin/sh
# Rebuilds every generated data file from the LDraw parts library.
# Run it whenever the library has a new release.
#
#   1. downloads the library                     -> data/ldraw/
#   2. converts every part                       -> out/parts/*.glb
#      and writes the editor's data files        -> out/catalog.json, out/colors.json, out/manifest.json
#   3. renders a thumbnail for every part        -> out/thumbnails/*.png
#
# Files of parts that are no longer in the library are deleted from out/.
#
# Usage: scripts/update-data.sh [--skip-download] [--validate]
#
#   --skip-download   use the library already in data/ldraw
#   --validate        also check every GLB with the Khronos glTF validator
#                     (needs Node.js; takes a few minutes)
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DOWNLOAD=1
VALIDATE=0

for arg in "$@"; do
  case "$arg" in
    --skip-download) DOWNLOAD=0 ;;
    --validate) VALIDATE=1 ;;
    -h | --help)
      sed -n '2,/^set -eu/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      echo "error: unknown argument '$arg' (try --help)" >&2
      exit 2
      ;;
  esac
done

step() {
  printf '\n==> %s\n' "$1"
}

if [ "$DOWNLOAD" -eq 1 ]; then
  step "Downloading the LDraw parts library"
  "$ROOT/ldraw-to-glb/scripts/fetch-library.sh"
elif [ ! -d "$ROOT/data/ldraw/parts" ]; then
  echo "error: no library in $ROOT/data/ldraw; run without --skip-download" >&2
  exit 1
fi

step "Converting parts and writing catalog.json, colors.json, manifest.json"
(cd "$ROOT/ldraw-to-glb" && cargo run --release --quiet -p ldraw-pipeline)

if [ "$VALIDATE" -eq 1 ]; then
  step "Validating every GLB"
  (cd "$ROOT/ldraw-to-glb/validate" && npm install --silent --no-audit --no-fund && node validate.mjs "$ROOT/out/parts")
fi

step "Rendering thumbnails"
(cd "$ROOT/part-thumbnails" && cargo run --release --quiet)

step "Done"
du -sh "$ROOT/out/parts" "$ROOT/out/thumbnails" "$ROOT/out/catalog.json" "$ROOT/out/colors.json" "$ROOT/out/manifest.json"
