#!/usr/bin/env bash
# Opens the disk image, starts the app that is in it, and takes a picture of the screen.
#
#   scripts/try-macos.sh <folder with the package> <picture.png>

set -euo pipefail

fail() {
    echo "try: $1" >&2
    exit 1
}

[ $# -eq 2 ] || fail 'give the folder with the package and the name of the picture'
shopt -s nullglob
images=("$1"/cairn-*-macos-universal.dmg)
[ ${#images[@]} -eq 1 ] || fail "expected one .dmg in $1"
picture=$2

work=$(mktemp -d)
volume=$work/volume
hdiutil attach -nobrowse -readonly -mountpoint "$volume" "${images[0]}" >/dev/null
cp -R "$volume/Cairn.app" "$work/"
hdiutil detach "$volume" >/dev/null

app=$work/Cairn.app
codesign --verify --strict "$app"
lipo "$app/Contents/MacOS/cairn" -verify_arch arm64 x86_64
[ -s "$app/Contents/Resources/Cairn.icns" ] || fail 'the app has no icon'
[ -s "$app/Contents/Resources/licenses/libraries.txt" ] || fail 'the license texts are missing'

config=$work/config
mkdir "$config"
printf 'schema = 1\ntheme = "light"\n' >"$config/settings.toml"
# The way Finder starts it, so that Info.plist is used.
open -n --env "CAIRN_CONFIG_DIR=$config" --stderr "$work/cairn.log" "$app"
sleep 10
screencapture -x "$picture" || echo 'try: no picture of the screen' >&2

cat "$work/cairn.log"
# A Mac without a graphics card may have no OpenGL. Then Cairn has to say so.
if grep -q 'no usable graphics driver' "$work/cairn.log"; then
    pkill -f "$app/Contents/MacOS/cairn" || true
    echo 'Started. No window without OpenGL, and Cairn says so.'
    exit 0
fi
pkill -f "$app/Contents/MacOS/cairn" || fail 'Cairn does not run'
echo 'Started, and still running after ten seconds.'
