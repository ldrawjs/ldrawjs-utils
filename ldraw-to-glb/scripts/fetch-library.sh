#!/bin/sh
# Downloads the official LDraw parts library into ../data/ldraw/
# (the data folder is shared by the projects and lives next to this one).
# The library is licensed CC BY 4.0 (see CAlicense4.txt inside it after extraction).
#
# Safe to run again: the existing library is replaced only after the new one
# has downloaded and extracted completely.
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DATA="$ROOT/../data"
URL="https://library.ldraw.org/library/updates/complete.zip"

mkdir -p "$DATA"
echo "Downloading $URL"
curl --fail --location --silent --show-error --output "$DATA/complete.zip.part" "$URL"
mv "$DATA/complete.zip.part" "$DATA/complete.zip"

rm -rf "$DATA/ldraw.new"
mkdir "$DATA/ldraw.new"
unzip -q "$DATA/complete.zip" -d "$DATA/ldraw.new"
if [ ! -d "$DATA/ldraw.new/ldraw/parts" ]; then
  echo "error: the archive does not contain ldraw/parts; keeping the existing library" >&2
  rm -rf "$DATA/ldraw.new"
  exit 1
fi

rm -rf "$DATA/ldraw"
mv "$DATA/ldraw.new/ldraw" "$DATA/ldraw"
rmdir "$DATA/ldraw.new"
echo "Extracted to $DATA/ldraw ($(ls "$DATA/ldraw/parts" | wc -l | tr -d ' ') entries in parts/)"
