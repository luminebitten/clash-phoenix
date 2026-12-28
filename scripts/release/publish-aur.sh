#!/usr/bin/env bash
# Push the generated package files to the AUR. The first push creates the
# package.
#
# usage: AUR_PACKAGE=... AUR_SSH_KEY=... publish-aur.sh <directory>
#
# AUR_SSH_KEY is a private key without a passphrase, registered with the AUR
# account that maintains the package.
set -euo pipefail

: "${AUR_PACKAGE:?}" "${AUR_SSH_KEY:?}"
source="$(cd "$1" && pwd)"
version="$(sed -n 's/^\tpkgver = //p' "$source/.SRCINFO")"
[[ -n "$version" ]] || { echo "No pkgver in $source/.SRCINFO" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
(umask 077 && printf '%s\n' "$AUR_SSH_KEY" > "$work/key")
# Matches the Ed25519 fingerprint published on https://aur.archlinux.org.
echo 'aur.archlinux.org ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEuBKrPzbawxA/k2g6NcyV5jmqwJ2s+zpgZGZ7tpLIcN' \
  > "$work/known_hosts"
export GIT_SSH_COMMAND="ssh -i '$work/key' -o IdentitiesOnly=yes -o StrictHostKeyChecking=yes -o UserKnownHostsFile='$work/known_hosts'"

git clone "ssh://aur@aur.archlinux.org/$AUR_PACKAGE.git" "$work/package"
cp "$source/PKGBUILD" "$source/.SRCINFO" "$source/pre-remove.sh" "$work/package/"
cd "$work/package"
git add PKGBUILD .SRCINFO pre-remove.sh
if git diff --cached --quiet; then
  echo "$AUR_PACKAGE $version is already published."
  exit 0
fi
git -c user.name='github-actions[bot]' \
  -c user.email='41898282+github-actions[bot]@users.noreply.github.com' \
  commit --message "Update to $version"
git push origin HEAD:master
