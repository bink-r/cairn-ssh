#!/usr/bin/env bash
# Installs the .deb, starts Cairn, takes a picture of it, and removes it again. Only for a
# container or a machine that is thrown away afterwards: it installs packages, as root.
#
#   scripts/try-linux.sh <folder with the packages> <picture.png>

set -euo pipefail

fail() {
    echo "try: $1" >&2
    exit 1
}

[ $# -eq 2 ] || fail 'give the folder with the packages and the name of the picture'
[ "$(id -u)" = 0 ] || fail 'this needs root, in a container'
shopt -s nullglob
debs=("$1"/cairn-*-linux-x64.deb)
tarballs=("$1"/cairn-*-linux-x64.tar.gz)
[ ${#debs[@]} -eq 1 ] && [ ${#tarballs[@]} -eq 1 ] || fail "expected one .deb and one .tar.gz in $1"
deb=$(realpath "${debs[0]}")
tarball=$(realpath "${tarballs[0]}")
picture=$2

export DEBIAN_FRONTEND=noninteractive
work=$(mktemp -d)
apt-get update -q >/dev/null
# Alone, so that it shows whether the package names everything that Cairn needs.
apt-get install -yq --no-install-recommends "$deb" >"$work/apt.log" 2>&1 || {
    tail -n 30 "$work/apt.log"
    fail 'the package cannot be installed'
}
apt-get install -yq --no-install-recommends \
    desktop-file-utils imagemagick libgl1-mesa-dri xdotool xvfb >"$work/apt.log" 2>&1

desktop-file-validate /usr/share/applications/cairn.desktop
tar -xzf "$tarball" -C "$work"
cmp /usr/bin/cairn "$work"/cairn-*/bin/cairn || fail 'the .tar.gz has another program'

export CAIRN_CONFIG_DIR=$work/config DISPLAY=:9 LIBGL_ALWAYS_SOFTWARE=1
mkdir "$CAIRN_CONFIG_DIR"
printf 'schema = 1\ntheme = "light"\n' >"$CAIRN_CONFIG_DIR/settings.toml"
Xvfb "$DISPLAY" -screen 0 1100x720x24 >/dev/null 2>&1 &
screen=$!
sleep 2
cairn 2>"$work/cairn.log" &
cairn=$!
trap 'kill "$cairn" "$screen" 2>/dev/null || true' EXIT

for _ in $(seq 40); do
    if xdotool search --name '^Cairn$' >/dev/null 2>&1; then
        window=yes
        break
    fi
    sleep 0.5
done
if [ -z "${window:-}" ] || ! kill -0 "$cairn" 2>/dev/null; then
    cat "$work/cairn.log"
    fail 'Cairn shows no window'
fi
# For the first frames.
sleep 2
import -window root "$picture"
kill "$cairn"

apt-get remove -yq cairn >/dev/null 2>&1
[ ! -e /usr/bin/cairn ] || fail 'the program is still there after removing'
[ -f "$CAIRN_CONFIG_DIR/settings.toml" ] || fail 'the settings are gone after removing'
echo 'Installed, started, and removed. The window opened.'
