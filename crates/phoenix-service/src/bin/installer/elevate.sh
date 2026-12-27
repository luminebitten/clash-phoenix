#!/bin/sh
# Passed inline to the elevated shell so no user-writable script is executed.
set -eu
export PATH=/usr/sbin:/usr/bin:/sbin:/bin
work=$(mktemp -d /tmp/clash-phoenix-install.XXXXXXXXXX)
trap 'rm -rf "$work"' EXIT

copy_verified() {
    cat "$1/$2" > "$work/$2"
    if command -v sha256sum >/dev/null; then
        hash=$(sha256sum < "$work/$2")
    else
        hash=$(/usr/bin/shasum -a 256 < "$work/$2")
    fi
    if [ "${hash%% *}" != "$3" ]; then
        echo "Staged executable changed: $2" >&2
        exit 1
    fi
    chmod 500 "$work/$2"
}

copy_verified "$1" clash-phoenix-service-install "$2"
if [ -n "$3" ]; then
    copy_verified "$1" clash-phoenix-service "$3"
fi
shift 3
"$work/clash-phoenix-service-install" "$@"
