#!/usr/bin/env python3
"""Stage upstream binaries for Tauri using the reviewed, checked-in release lock."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
import zipfile

ROOT = Path(__file__).resolve().parents[1]
RELEASES = json.loads((ROOT / "resources/releases.json").read_text())
TARGET_ALIASES = {"x86_64-pc-windows-gnu": "x86_64-pc-windows-msvc"}


def digest(path):
    with path.open("rb") as stream:
        result = hashlib.sha256()
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            result.update(chunk)
        return result.hexdigest()


def verify(path, expected):
    if digest(path) != expected:
        raise ValueError(f"SHA-256 mismatch for {path.name}")


def stage(name, target, entry, output, cache):
    project = RELEASES["projects"][name]
    asset = entry["archive"]
    suffix = ".exe" if "windows" in target else ""
    dest = output / f"{name}-{target}{suffix}"
    if dest.is_file() and digest(dest) == entry["binarySha256"]:
        return
    archive = cache / asset
    if not archive.exists() or digest(archive) != entry["sha256"]:
        url = f"https://github.com/{project['repository']}/releases/download/{project['tag']}/{asset}"
        with tempfile.TemporaryDirectory(dir=cache) as scratch:
            pending = Path(scratch) / asset
            with urllib.request.urlopen(url, timeout=90) as response, pending.open("wb") as file:
                shutil.copyfileobj(response, file)
            verify(pending, entry["sha256"])
            os.replace(pending, archive)
    # Only open the pinned, regular executable. Never extract an archive-provided path.
    with tempfile.TemporaryDirectory(dir=output) as scratch:
        pending = Path(scratch) / dest.name
        if archive.suffix == ".zip":
            with zipfile.ZipFile(archive) as package:
                with package.open(entry["member"]) as member, pending.open("wb") as file:
                    shutil.copyfileobj(member, file)
        else:
            with tarfile.open(archive, "r:gz") as package:
                info = package.getmember(entry["member"])
                if not info.isfile():
                    raise ValueError(f"{asset}: expected a regular binary")
                with package.extractfile(info) as member, pending.open("wb") as file:
                    shutil.copyfileobj(member, file)
        verify(pending, entry["binarySha256"])
        pending.chmod(0o755)
        os.replace(pending, dest)


def host():
    details = subprocess.check_output(["rustc", "-vV"], text=True).splitlines()
    return next(line.split()[1] for line in details if line.startswith("host:"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", choices=[*RELEASES["targets"], *TARGET_ALIASES])
    parser.add_argument("--output", type=Path, default=ROOT / "src-tauri/binaries")
    parser.add_argument("--cache", type=Path, default=Path.home() / ".cache/lollipop/archives")
    args = parser.parse_args()
    target = args.target or host()
    # Both Windows toolchains run the same three upstream x64 PE executables.
    release_target = TARGET_ALIASES.get(target, target)
    if release_target not in RELEASES["targets"]:
        parser.error(f"unsupported target: {target}")
    args.output.mkdir(parents=True, exist_ok=True)
    args.cache.mkdir(parents=True, exist_ok=True)
    for name, entry in RELEASES["targets"][release_target].items():
        stage(name, target, entry, args.output, args.cache)
        print(f"{target}  {name}  {RELEASES['projects'][name]['tag']}  verified")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, tarfile.TarError, zipfile.BadZipFile) as error:
        sys.exit(str(error))
