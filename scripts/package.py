"""Build the release archive from an explicit file list and the locked Cargo graph."""

import gzip
import io
import json
import subprocess
import sys
import tarfile
from pathlib import Path

ARCH = {
    "x86_64-unknown-linux-gnu": "amd64",
    "i686-unknown-linux-gnu": "x86",
    "aarch64-unknown-linux-gnu": "arm64",
}


def cargo(*args):
    return subprocess.check_output(["cargo", *args, "--locked"], text=True)


def notices(target):
    metadata = json.loads(cargo("metadata", "--filter-platform", target, "--format-version", "1"))
    crates = {
        f"{p['name']} v{p['version']}": Path(p["manifest_path"]).parent
        for p in metadata["packages"]
        if p["source"]
    }
    tree = cargo(
        "tree", "--target", target, "--prefix", "none",
        "--edges", "normal,no-proc-macro", "--no-dedupe",
    )
    texts = {}
    # The first line names OmaDisk itself. Its license is packaged separately.
    for name in sorted(set(tree.splitlines()[1:])):
        root = crates[name]
        license_file = root / "LICENSE-MIT"
        if not license_file.exists():
            license_file = root / "LICENSE"
        copyright_file = root / "COPYRIGHT"
        text = license_file.read_text().strip()
        if copyright_file.is_file():
            text = copyright_file.read_text().strip() + "\n\n" + text
        texts.setdefault(text, []).append(name)
    return "\n\n".join(f"{', '.join(names)}\n\n{text}" for text, names in texts.items()) + "\n"


def package(target):
    name = f"omadisk-linux-{ARCH[target]}"
    binary = Path("target") / target / "release/omadisk"
    output = Path("dist") / f"{name}.tar.gz"
    output.parent.mkdir(exist_ok=True)
    files = {
        "omadisk": binary.read_bytes(),
        "install.sh": Path("install.sh").read_bytes(),
        "share/omadisk.desktop": Path("share/omadisk.desktop").read_bytes(),
        "share/omadisk.svg": Path("share/omadisk.svg").read_bytes(),
        "LICENSE": Path("LICENSE").read_bytes(),
        "THIRD-PARTY-LICENSES": notices(target).encode(),
    }
    # Explicit entries keep host paths, timestamps and ownership out of releases.
    with gzip.GzipFile(output, "wb", mtime=0) as compressed:
        with tarfile.open(fileobj=compressed, mode="w") as archive:
            for path, data in files.items():
                entry = tarfile.TarInfo(f"{name}/{path}")
                entry.size = len(data)
                entry.mode = 0o755 if path in ("install.sh", "omadisk") else 0o644
                archive.addfile(entry, io.BytesIO(data))
    print(output)


if __name__ == "__main__":
    package(sys.argv[1])
