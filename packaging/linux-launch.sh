#!/bin/sh
set -eu
root=$(dirname "$(readlink -f "$0")")
export GSETTINGS_SCHEMA_DIR="$root/share/glib-2.0/schemas"
export XDG_DATA_DIRS="$root/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
# Do not leak bundled libraries into programs launched by Minnow.
exec "$root/lib/ld-linux-x86-64.so.2" --library-path "$root/lib" --argv0 "$0" "$root/bin/minnow" "$@"
