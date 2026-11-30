#!/bin/sh
# The daily build: a double-clickable Riddle.app for your own Mac, signed
# with your local identity so the keychain's "Always Allow" for the Gmail
# token survives rebuilds (the same identity rule as run-signed.sh). No CI,
# no notarisation, no updater: those are for distribution; this is for the
# person who runs Riddle eight hours a day from the Dock.
#
#   scripts/daily-build.sh            build and sign; prints the .app path
#   scripts/daily-build.sh --install  also copy it to /Applications
#   RIDDLE_PROFILE=prod ...           a release-profile binary (own data dir)
#
# `tauri dev` runs a bare binary with a generic Dock icon; this writes the
# bundle with the real icon under target/release/bundle/macos (or
# target/debug/bundle/macos with --debug), then signs the whole bundle.
set -e
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root/apps/desktop"
install=0
debug=0
for a in "$@"; do
  case "$a" in
    --install) install=1 ;;
    --debug) debug=1 ;;
    *) echo "unknown argument: $a" >&2; exit 2 ;;
  esac
done
if [ -f "$root/.env" ]; then
  set -a
  . "$root/.env"
  set +a
fi
if [ "$debug" = 1 ]; then
  pnpm tauri build --debug --bundles app
  app="$root/target/debug/bundle/macos/Riddle.app"
else
  pnpm tauri build --bundles app
  app="$root/target/release/bundle/macos/Riddle.app"
fi
[ -d "$app" ] || { echo "no bundle at $app" >&2; exit 1; }
identity="${RIDDLE_CODESIGN_IDENTITY:-}"
if [ -z "$identity" ]; then
  identity="$(security find-identity -v -p codesigning 2>/dev/null \
    | grep -E 'Developer ID Application|Apple Development' | head -1 \
    | sed -E 's/.*"(.*)".*/\1/')"
fi
if [ -n "$identity" ]; then
  codesign --force --deep --sign "$identity" --timestamp=none "$app"
  echo "signed with: $identity"
else
  echo "no signing identity found; the app runs ad-hoc signed and the keychain asks after each rebuild" >&2
fi
echo "$app"
if [ "$install" = 1 ]; then
  rm -rf /Applications/Riddle.app
  cp -R "$app" /Applications/Riddle.app
  echo "installed to /Applications/Riddle.app"
fi
