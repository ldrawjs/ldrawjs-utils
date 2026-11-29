#!/bin/sh
# Downloads the LDCad Shadow Library into ../data/shadow/
# (the data folder is shared by the projects and lives next to this one).
# The library is licensed CC BY-SA 4.0 (see LICENSE.md inside it).
#
# It is fetched with git, not as an archive, so that the commit it was at can
# be written down: data/shadow/COMMIT, which part-connectors puts in its
# report. Only the newest commit is fetched.
#
# Safe to run again: the existing library is replaced only after the new one
# has arrived completely.
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DATA="$ROOT/../data"
URL="https://github.com/RolandMelkert/LDCadShadowLibrary.git"

mkdir -p "$DATA"
rm -rf "$DATA/shadow.new"
echo "Fetching $URL"
git clone --quiet --depth 1 "$URL" "$DATA/shadow.new"
if [ ! -d "$DATA/shadow.new/parts" ] || [ ! -d "$DATA/shadow.new/p" ]; then
  echo "error: the repository does not contain parts/ and p/; keeping the existing library" >&2
  rm -rf "$DATA/shadow.new"
  exit 1
fi
git -C "$DATA/shadow.new" rev-parse HEAD > "$DATA/shadow.new/COMMIT"
# What is kept is the files as they are at that commit, not a repository.
rm -rf "$DATA/shadow.new/.git"

rm -rf "$DATA/shadow"
mv "$DATA/shadow.new" "$DATA/shadow"
echo "Fetched to $DATA/shadow at $(cut -c 1-12 "$DATA/shadow/COMMIT") ($(find "$DATA/shadow/parts" "$DATA/shadow/p" -name '*.dat' | wc -l | tr -d ' ') files)"
