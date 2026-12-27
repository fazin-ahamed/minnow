#!/bin/bash
set -euo pipefail
base="${HOME:?}/.local/opt"
app="$base/minnow"
menu="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
desktop="$menu/io.github.minnow.Torrents.desktop"

refresh_menu() {
    if [[ -d "$menu" ]] && command -v update-desktop-database >/dev/null; then
        update-desktop-database "$menu" || echo "Could not refresh desktop associations." >&2
    fi
}

if [[ -L "$app" || ( -e "$app" && ! -f "$app/.minnow-install" ) ]]; then
    echo "Refusing to replace an unmanaged installation at $app" >&2
    exit 1
fi
if [[ -L "$desktop" ]] || { [[ -e "$desktop" ]] && ! grep -qx 'X-Minnow-Managed=true' "$desktop"; }; then
    echo "Refusing to replace an unmanaged desktop entry at $desktop" >&2
    exit 1
fi
case "${1:-}" in
    --uninstall)
        rm -f -- "$desktop"
        rm -rf -- "$app"
        refresh_menu
        echo "Removed Minnow. Downloads and settings were kept."
        exit 0 ;;
    "") ;;
    *) echo "Usage: bash $0 [--uninstall]" >&2; exit 2 ;;
esac
[[ $(uname -sm) == 'Linux x86_64' ]] || { echo "Requires Linux x86-64." >&2; exit 1; }
mkdir -p "$base" "$menu"
work=$(mktemp -d "$base/.minnow-XXXXXXXX")
cleanup() {
    if [[ -d "$work/previous" && ! -e "$app" ]]; then
        mv "$work/previous" "$app" || return
    fi
    rm -rf -- "$work"
}
trap cleanup EXIT
line=$(LC_ALL=C awk '/^__MINNOW_PAYLOAD__$/ {print NR+1; exit}' "$0")
tail -n +"$line" "$0" > "$work/archive"
digest=$(sha256sum < "$work/archive")
if [[ ${digest%% *} != "@PAYLOAD_SHA256@" ]]; then
    echo "Damaged installer. Download Minnow again." >&2
    exit 1
fi
mkdir "$work/new"
tar --no-same-owner -xzf "$work/archive" -C "$work/new"
touch "$work/new/.minnow-install"
# Shell and desktop-entry quoting are different. Escape reserved Exec characters.
exec_path=$(printf '%s' "$app/minnow" | sed 's/[\\"$`]/\\\\&/g; s/%/%%/g')
cat > "$work/desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Minnow
Comment=Download and share torrents
Exec="$exec_path" %U
Icon=$app/minnow.png
Terminal=false
Categories=Network;FileTransfer;P2P;
MimeType=application/x-bittorrent;x-scheme-handler/magnet;
X-Minnow-Managed=true
DESKTOP
if [[ -d "$app" ]]; then mv "$app" "$work/previous"; fi
mv "$work/new" "$app"
if ! mv -f "$work/desktop" "$desktop"; then
    mv "$app" "$work/new"
    exit 1
fi
refresh_menu
echo "Installed Minnow. Open it in the applications menu or run \"$app/minnow\"."
echo "To remove it, run bash \"$0\" --uninstall."
exit 0
__MINNOW_PAYLOAD__
