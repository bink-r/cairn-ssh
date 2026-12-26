#!/usr/bin/env bash
# Makes the disk image for macOS in target/packages. One app for Apple and Intel
# processors.
#
#   scripts/package-macos.sh
#
# Runs on macOS with the Xcode command line tools. The license texts have to be there
# already: see scripts/licenses.ps1.

set -euo pipefail
cd "$(dirname "$0")/.."

fail() {
    echo "package: $1" >&2
    exit 1
}

[ "$(uname -s)" = Darwin ] || fail 'this needs macOS'
[ -f target/licenses/libraries.txt ] || fail 'run scripts/licenses.ps1 first'

# The oldest macOS that Rust supports on both processors.
export MACOSX_DEPLOYMENT_TARGET=11.0

targets=(aarch64-apple-darwin x86_64-apple-darwin)
rustup target add "${targets[@]}"
programs=()
for target in "${targets[@]}"; do
    cargo build --release --locked -p cairn-app --target "$target"
    programs+=("target/$target/release/cairn")
done
version=$(cargo pkgid --locked -p cairn-app | sed 's/.*[#@]//')
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "unexpected version '$version'"

packages=target/packages
work=$packages/macos
rm -rf "$work"
contents=$work/image/Cairn.app/Contents
mkdir -p "$contents/MacOS" "$contents/Resources"

lipo -create -output "$contents/MacOS/cairn" "${programs[@]}"
strip -x "$contents/MacOS/cairn"
sed -e "s/@VERSION@/$version/g" -e "s/@MINIMUM_SYSTEM@/$MACOSX_DEPLOYMENT_TARGET/g" \
    packaging/macos/Info.plist >"$contents/Info.plist"
plutil -lint "$contents/Info.plist"
cp -R target/licenses "$contents/Resources/licenses"

# The names and sizes that iconutil wants. The picture is 500 pixels, so 512 is the end.
icons=$work/Cairn.iconset
mkdir -p "$icons"
for size in 16 32 128 256; do
    sips -z "$size" "$size" assets/logo/icon.png --out "$icons/icon_${size}x$size.png" >/dev/null
    double=$((size * 2))
    sips -z "$double" "$double" assets/logo/icon.png \
        --out "$icons/icon_${size}x$size@2x.png" >/dev/null
done
iconutil -c icns -o "$contents/Resources/Cairn.icns" "$icons"

# Without the name of a developer, but macOS does not start an app for Apple processors
# that has no signature at all.
codesign --force --sign - "$work/image/Cairn.app"
codesign --verify --strict "$work/image/Cairn.app"

# To drag the app to.
ln -s /Applications "$work/image/Applications"
image=$packages/cairn-$version-macos-universal.dmg
rm -f "$image"
hdiutil create -volname Cairn -srcfolder "$work/image" -format UDZO "$image" >/dev/null

ls -lh "$image"
