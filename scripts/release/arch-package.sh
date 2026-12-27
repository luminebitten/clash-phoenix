#!/usr/bin/env bash
# Collect the Arch Linux archive with a matching PKGBUILD and .SRCINFO, then
# check that the package builds and installs. Needs a finished
# `cargo xtask package`.
#
# usage: arch-package.sh <source-checkout> <output-directory>
#
# This adds a user and installs the package, so run it as root in a disposable
# Arch container and not on a personal machine.
set -euo pipefail

source="$(cd "$1" && pwd)"
mkdir -p "$2"
output="$(cd "$2" && pwd)"
root="$(cd "$(dirname "$0")/../.." && pwd)"
version="$(bash "$source/scripts/release/version.sh" current)"
archive="Clash.Phoenix-$version-archlinux-x86_64.tar.gz"

cp "$source/target/release/dist/Clash.Phoenix_${version}_x64.tar.gz" "$output/$archive"
read -r checksum _ < <(sha256sum "$output/$archive")
sed -e "s/^pkgver=.*/pkgver=$version/" -e "s/^sha256sums=.*/sha256sums=('$checksum')/" \
  "$root/desktop/packages/linux/PKGBUILD" > "$output/PKGBUILD"

cp "$root/desktop/packages/linux/pre-remove.sh" "$output/"

# makepkg refuses to run as root. It uses the archive beside the PKGBUILD
# instead of downloading it, so this works before the release is published.
work="$(mktemp -d)"
cp "$output/$archive" "$output/PKGBUILD" "$output/pre-remove.sh" "$work/"
useradd --system builder
chown -R builder "$work"
cd "$work"
runuser -u builder -- makepkg --nodeps
runuser -u builder -- makepkg --printsrcinfo > "$output/.SRCINFO"

packages=("$work"/*.pkg.tar.zst)
pacman -U --noconfirm "${packages[@]}"
report="$(namcap "${packages[@]}")"
printf '%s\n' "$report"
if grep -q 'detected and not included' <<< "$report"; then
  echo '::error::The PKGBUILD is missing a dependency listed above.' >&2
  exit 1
fi
