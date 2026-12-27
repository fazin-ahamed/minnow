#!/bin/bash
set -euo pipefail
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
export HOME="$tmp/Installer Test"
export XDG_DATA_HOME="$HOME/.local/share" XDG_CONFIG_HOME="$HOME/.config" XDG_CACHE_HOME="$HOME/.cache"
export GSK_RENDERER=cairo GTK_A11Y=none G_DEBUG=fatal-criticals GSETTINGS_BACKEND=memory
setup=(target/installers/*.run)
app="$HOME/.local/opt/minnow/minnow"
desktop="$XDG_DATA_HOME/applications/io.github.minnow.Torrents.desktop"
mkdir -p "$XDG_DATA_HOME/minnow"
touch "$XDG_DATA_HOME/minnow/keep"
for attempt in 1 2; do
    bash "${setup[0]}"
    grep -Fx "Exec=\"$app\" %U" "$desktop"
    "$app" --check-install
done
head -c -100 "${setup[0]}" > "$tmp/truncated.run"
if bash "$tmp/truncated.run"; then exit 1; fi
test -x "$app"
bash "${setup[0]}" --uninstall
[[ ! -e "$app" && ! -e "$desktop" && -f "$XDG_DATA_HOME/minnow/keep" ]]
mkdir -p "$(dirname "$app")"
touch "$app"
if bash "${setup[0]}" --uninstall; then exit 1; fi
test -f "$app"
