#!/bin/sh
set -eu

cd "$(dirname "$0")"
prefix=${PREFIX:-"$HOME/.local"}
bindir=${DESTDIR:-}${BINDIR:-"$prefix/bin"}
data=${DATADIR:-"$prefix/share"}
if [ -z "${PREFIX:-}${DATADIR:-}" ]; then
    data=${XDG_DATA_HOME:-"$data"}
fi
launcher="${DESTDIR:-}$data/applications/omadisk.desktop"
icon="${DESTDIR:-}$data/icons/hicolor/scalable/apps/omadisk.svg"

case "${1:-}" in
    --uninstall)
        rm -f -- "$bindir/omadisk" "$launcher" "$icon"
        exit 0
        ;;
    "") ;;
    *) echo "Usage: $0 [--uninstall]" >&2; exit 2 ;;
esac

binary=./omadisk
if [ -f Cargo.toml ]; then
    cargo build --locked --release --target-dir target
    binary=target/release/omadisk
fi

install -Dm755 "$binary" "$bindir/omadisk"
install -Dm644 share/omadisk.svg "$icon"
install -Dm644 share/omadisk.desktop "$launcher"
printf 'Installed OmaDisk in %s\n' "$bindir"
