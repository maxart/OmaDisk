#!/bin/sh
# Install, upgrade and remove the archive in a disposable home.
set -eu

tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
export HOME="$tmp/test home"
export XDG_DATA_HOME="$HOME/data"
unset PREFIX BINDIR DATADIR DESTDIR
tar -xzf "$1" -C "$tmp"
cd "$tmp/$(basename "$1" .tar.gz)"
test -s LICENSE
test -s THIRD-PARTY-LICENSES
./install.sh
./install.sh
exe="$HOME/.local/bin/omadisk"
icon="$XDG_DATA_HOME/icons/hicolor/scalable/apps/omadisk.svg"
launcher="$XDG_DATA_HOME/applications/omadisk.desktop"
cmp omadisk "$exe"
cmp share/omadisk.svg "$icon"
desktop-file-validate "$launcher"
"$exe" --version
"$exe" scan share --apparent --json > "$tmp/report.json"
python3 - "$tmp/report.json" <<'PY'
from pathlib import Path
import json
import sys

report = json.loads(Path(sys.argv[1]).read_text())
expected = {p.name: p.stat().st_size for p in Path("share").iterdir()}
assert report["issues"] == 0 and report["files"] == 2
assert report["bytes"] == sum(expected.values())
assert {item["name"]: item["bytes"] for item in report["children"]} == expected
PY

./install.sh --uninstall
test ! -e "$exe"
test ! -e "$launcher"
test ! -e "$icon"
