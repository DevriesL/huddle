#!/bin/sh
# The skill as `npx skills` installs it has no program: check that its launcher
# downloads one, once, and refuses one whose checksum is wrong.
# Usage: tests/launcher.sh <huddle binary for this machine>
set -eu

BIN=$1
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
WORK=$(mktemp -d "${TMPDIR:-/tmp}/huddle-launcher.XXXXXX")
trap 'rm -rf "$WORK"' EXIT

case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) PLATFORM=darwin-arm64 SLUG=macos-arm64 ;;
  Linux-x86_64) PLATFORM=linux-amd64 SLUG=linux-x64 ;;
  Linux-aarch64) PLATFORM=linux-arm64 SLUG=linux-arm64 ;;
  *) echo "unsupported platform" >&2; exit 1 ;;
esac
ZIP="huddle-9.9.9-$SLUG.zip"
mkdir -p "$WORK/huddle/bin/$PLATFORM" "$WORK/releases/v9.9.9"
cp "$BIN" "$WORK/huddle/bin/$PLATFORM/huddle"
(cd "$WORK" && python3 -m zipfile -c "releases/v9.9.9/$ZIP" huddle)
SUM=$(openssl dgst -sha256 -r "$WORK/releases/v9.9.9/$ZIP" | cut -d' ' -f1)
WANT=$("$BIN" version)
export HUDDLE_DOWNLOAD_BASE="file://$WORK/releases"

# $1: folder name, $2: checksum
skill() {
  cp -R "$ROOT/skills/huddle" "$WORK/$1"
  rm -rf "$WORK/$1/bin/$PLATFORM"
  printf '%s  %s\n' 0000 huddle-9.9.9-other.zip "$2" "$ZIP" > "$WORK/$1/bin/checksums.txt"
}

skill good "$SUM"
ln -s "$WORK/good/bin/huddle" "$WORK/link"
for i in 1 2 3 4 5; do "$WORK/link" version > "$WORK/out.$i" 2> "$WORK/err.$i" & done
wait
for i in 1 2 3 4 5; do [ "$(cat "$WORK/out.$i")" = "$WANT" ] || { cat "$WORK/err.$i"; exit 1; }; done
[ "$(ls -A "$WORK/good/bin/$PLATFORM")" = huddle ]
HUDDLE_DOWNLOAD_BASE=file:///nowhere "$WORK/link" version > "$WORK/out" 2>&1
[ "$(cat "$WORK/out")" = "$WANT" ]
echo "ok: downloaded once, also by five commands at the same time"

skill bad "$(echo "$SUM" | tr 0-9a-f 1-9a-f0)"
if "$WORK/bad/bin/huddle" version > "$WORK/out" 2>&1; then echo "ran a program with a wrong checksum"; exit 1; fi
grep -q "does not match its checksum" "$WORK/out"
[ -z "$(ls -A "$WORK/bad/bin/$PLATFORM")" ]
echo "ok: a wrong checksum is refused"

skill gone "$SUM"
if HUDDLE_DOWNLOAD_BASE=file:///nowhere "$WORK/gone/bin/huddle" version > "$WORK/out" 2>&1; then exit 1; fi
grep -q "could not download" "$WORK/out"
grep -q "releases, unzip it" "$WORK/out"
echo "ok: a failed download says what to do"
