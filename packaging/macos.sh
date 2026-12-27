#!/bin/bash
# Verify the actual package on a disposable macOS runner.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ! -e /Applications/Minnow.app ]]
pkg=(target/installers/*.pkg)
sudo -n installer -pkg "${pkg[0]}" -target /
app=/Applications/Minnow.app
codesign --verify --strict --deep "$app"
# Start from outside the build tree, with no Homebrew search paths.
cd /tmp
env -i HOME="$HOME" PATH=/usr/bin:/bin TMPDIR="$TMPDIR" GSK_RENDERER=cairo G_DEBUG=fatal-criticals \
    "$app/Contents/MacOS/minnow" --check-install
