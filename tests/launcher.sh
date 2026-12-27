#!/bin/sh
# The skill as `npx skills` installs it has no program: check that its launcher
# downloads one, once, and refuses one whose checksum is wrong. Then check
# that `huddle update` replaces an old install with the latest release.
# Usage: tests/launcher.sh <huddle for this machine> <the same, built with HUDDLE_VERSION=0.0.1>
set -eu

BIN=$1
OLD=$2
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
WORK=$(mktemp -d "${TMPDIR:-/tmp}/huddle-launcher.XXXXXX")
trap 'rm -rf "$WORK"' EXIT

case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) PLATFORM=darwin-arm64 SLUG=macos-arm64 ;;
  Linux-x86_64) PLATFORM=linux-amd64 SLUG=linux-x64 ;;
  Linux-aarch64) PLATFORM=linux-arm64 SLUG=linux-arm64 ;;
  *) echo "unsupported platform" >&2; exit 1 ;;
esac
WANT=$("$BIN" version)
[ "$("$OLD" version)" = 0.0.1 ]

# $1: folder. The skill in the repository, without a program.
skill() {
  mkdir -p "$1"
  cp -R "$ROOT/skills/huddle/." "$1"
  rm -rf "$1/bin/$PLATFORM"
}

# $1: folder, $2: program, $3: version. The skill as a release zip has it.
package() {
  skill "$1"
  rm "$1/bin/checksums.txt"
  sed "s/^version = .*/version = \"$3\"/" "$1/herdr-plugin.toml" > "$1/toml" && mv "$1/toml" "$1/herdr-plugin.toml"
  mkdir "$1/bin/$PLATFORM"
  cp "$2" "$1/bin/$PLATFORM/huddle"
}

ZIP="huddle-$WANT-$SLUG.zip"
RELEASE="$WORK/releases/download/v$WANT"
mkdir -p "$RELEASE" "$WORK/releases/latest/download"
package "$WORK/new/huddle" "$BIN" "$WANT"
(cd "$WORK/new" && python3 -m zipfile -c "$RELEASE/$ZIP" huddle)
SUM=$(openssl dgst -sha256 -r "$RELEASE/$ZIP" | cut -d' ' -f1)
BADSUM=$(echo "$SUM" | tr 0-9a-f 1-9a-f0)
export HUDDLE_DOWNLOAD_BASE="file://$WORK/releases/download"

# $1: file, $2: checksum
checksums() {
  printf '%s  %s\n' 0000 "huddle-$WANT-other.zip" "$2" "$ZIP" > "$1"
}

skill "$WORK/good"
checksums "$WORK/good/bin/checksums.txt" "$SUM"
ln -s "$WORK/good/bin/huddle" "$WORK/link"
for i in 1 2 3 4 5; do "$WORK/link" version > "$WORK/out.$i" 2> "$WORK/err.$i" & done
wait
for i in 1 2 3 4 5; do [ "$(cat "$WORK/out.$i")" = "$WANT" ] || { cat "$WORK/err.$i"; exit 1; }; done
[ "$(ls -A "$WORK/good/bin/$PLATFORM")" = huddle ]
HUDDLE_DOWNLOAD_BASE=file:///nowhere "$WORK/link" version > "$WORK/out" 2>&1
[ "$(cat "$WORK/out")" = "$WANT" ]
echo "ok: downloaded once, also by five commands at the same time"

skill "$WORK/bad"
checksums "$WORK/bad/bin/checksums.txt" "$BADSUM"
if "$WORK/bad/bin/huddle" version > "$WORK/out" 2>&1; then echo "ran a program with a wrong checksum"; exit 1; fi
grep -q "does not match its checksum" "$WORK/out"
[ -z "$(ls -A "$WORK/bad/bin/$PLATFORM")" ]
echo "ok: a wrong checksum is refused"

skill "$WORK/gone"
checksums "$WORK/gone/bin/checksums.txt" "$SUM"
if HUDDLE_DOWNLOAD_BASE=file:///nowhere "$WORK/gone/bin/huddle" version > "$WORK/out" 2>&1; then exit 1; fi
grep -q "could not download" "$WORK/out"
grep -q "releases, unzip it" "$WORK/out"
echo "ok: a failed download says what to do"

# An installed 0.0.1, in a home of its own.
mkdir -p "$WORK/home" "$WORK/commands" "$WORK/tmp"
for c in hc codex; do printf '#!/bin/sh\nexit 1\n' > "$WORK/commands/$c"; chmod +x "$WORK/commands/$c"; done
unset HERDR_ENV HERDR_PANE_ID HC_TERMINAL_ID CODEX_HOME CODEX_THREAD_ID XDG_RUNTIME_DIR HUDDLE_ID HUDDLE_SKILL_DIR 2>/dev/null || true
export HOME="$WORK/home" XDG_CONFIG_HOME="$WORK/home/.config" TMPDIR="$WORK/tmp" HUDDLE_CONFIG="$WORK/cfg" \
  HUDDLE_RUNTIME="$WORK/run" HUDDLE_RELAY="$WORK/relay" HUDDLE_SERVICE=none HUDDLE_MCP_PORT=48917 \
  PATH="$WORK/home/.local/bin:$WORK/commands:/usr/bin:/bin:/usr/sbin:/sbin"
package "$WORK/old/huddle" "$OLD" 0.0.1
"$WORK/old/huddle/bin/huddle" install --yes > "$WORK/out" 2>&1 || { cat "$WORK/out"; exit 1; }
[ "$(huddle version)" = 0.0.1 ]
INSTALLED="$HOME/.agents/skills/huddle"

checksums "$WORK/releases/latest/download/checksums.txt" "$BADSUM"
if huddle update > "$WORK/out" 2>&1; then echo "updated to a zip with a wrong checksum"; exit 1; fi
grep -q "does not match its checksum" "$WORK/out"
if HUDDLE_DOWNLOAD_BASE=file:///nowhere huddle update > "$WORK/out" 2>&1; then exit 1; fi
grep -q "could not download" "$WORK/out"
[ "$(huddle version)" = 0.0.1 ]
echo "ok: a failed update leaves the installed version alone"

checksums "$WORK/releases/latest/download/checksums.txt" "$SUM"
huddle update > "$WORK/out" 2>&1 || { cat "$WORK/out"; exit 1; }
[ "$(huddle version)" = "$WANT" ] || { cat "$WORK/out"; exit 1; }
grep -q "^version = \"$WANT\"" "$INSTALLED/herdr-plugin.toml"
cmp "$INSTALLED/bin/checksums.txt" "$WORK/releases/latest/download/checksums.txt"
huddle update > "$WORK/out" 2>&1
grep -q "is up to date" "$WORK/out"
[ "$(wc -l < "$WORK/out")" -eq 1 ] || { cat "$WORK/out"; exit 1; }
[ -z "$(ls -A "$WORK/tmp")" ] || { ls -A "$WORK/tmp"; exit 1; }
# `npx skills update` deletes the program; the installed launcher can still get it.
rm -rf "$INSTALLED/bin/$PLATFORM"
[ "$(huddle version 2>/dev/null)" = "$WANT" ]
echo "ok: huddle update installs the latest release"
