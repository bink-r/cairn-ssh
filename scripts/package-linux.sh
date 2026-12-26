#!/usr/bin/env bash
# Makes the packages for Linux in target/packages: a .deb and a .tar.gz.
#
#   scripts/package-linux.sh
#
# Run it on Ubuntu 22.04: the program needs at least the C library of the system that it
# is built on. The license texts have to be there already: see scripts/licenses.ps1.

set -euo pipefail
cd "$(dirname "$0")/.."

fail() {
    echo "package: $1" >&2
    exit 1
}

[ "$(uname -m)" = x86_64 ] || fail 'only x86_64 is supported'
[ -f target/licenses/libraries.txt ] || fail 'run scripts/licenses.ps1 first'

target=x86_64-unknown-linux-gnu
cargo build --release --locked -p cairn-app --target "$target"
version=$(cargo pkgid --locked -p cairn-app | sed 's/.*[#@]//')
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "unexpected version '$version'"

packages=target/packages
work=$packages/linux
rm -rf "$work"
mkdir -p "$work"

# The same tree for both: /usr in the .deb, and any folder for the .tar.gz.
fill() {
    local usr=$1
    install -D -m 755 "target/$target/release/cairn" "$usr/bin/cairn"
    strip "$usr/bin/cairn"
    install -D -m 644 packaging/linux/cairn.desktop "$usr/share/applications/cairn.desktop"
    local size
    for size in 48 128 256; do
        install -D -m 644 "assets/logo/icon-$size.png" \
            "$usr/share/icons/hicolor/${size}x$size/apps/cairn.png"
    done
    install -d "$usr/share/doc/cairn/licenses"
    install -m 644 target/licenses/* "$usr/share/doc/cairn/licenses/"
}

root=$work/deb
fill "$root/usr"

# The newest version of the C library that the program asks for.
libc=$(objdump -T "$root/usr/bin/cairn" | grep -oE 'GLIBC_[0-9.]+' | sort -Vu | tail -n 1)
libc=${libc#GLIBC_}
[ -n "$libc" ] || fail 'cannot tell which C library the program needs'

# What winit and glutin open while Cairn runs, so no tool finds it in the program.
depends="libc6 (>= $libc), libgcc-s1, libegl1, libgl1, libxkbcommon0, libxkbcommon-x11-0"
depends+=", libwayland-client0, libwayland-egl1, libx11-6, libx11-xcb1, libxcursor1, libxi6"
depends+=", libxrender1, libfontconfig1, libdbus-1-3"

install -d "$root/DEBIAN"
cat >"$root/DEBIAN/control" <<CONTROL
Package: cairn
Version: $version
Architecture: amd64
Maintainer: Cairn <https://github.com/bink-r/cairn-ssh>
Installed-Size: $(du -sk "$root/usr" | cut -f 1)
Depends: $depends
Recommends: xdg-desktop-portal, gnome-keyring | kwalletmanager
Section: net
Priority: optional
Homepage: https://github.com/bink-r/cairn-ssh
Description: SSH client with tabs, saved hosts, and file transfer
 Cairn opens shells on servers, each in its own tab, and copies files to and
 from them. Passwords are kept in the keyring of the desktop.
CONTROL
deb=$packages/cairn-$version-linux-x64.deb
dpkg-deb --root-owner-group --build "$root" "$deb" >/dev/null

folder=cairn-$version
fill "$work/$folder"
tarball=$packages/cairn-$version-linux-x64.tar.gz
tar --owner=0 --group=0 --numeric-owner -C "$work" -czf "$tarball" "$folder"

ls -lh "$deb" "$tarball"
