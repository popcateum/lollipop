"""Verify the installed layout and launch only identity/help commands in a temporary home."""
import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def unique(paths, label):
    paths = list(paths)
    if len(paths) != 1:
        raise ValueError(f"Expected exactly one {label}, found {paths}")
    return paths[0]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("directory", type=Path, help="macOS app, unpacked deb or NSIS installation")
    parser.add_argument("target")
    parser.add_argument("--inspect-only", action="store_true",
                        help="verify layout and payload hashes on a host that cannot run the installed CPU/OS")
    parser.add_argument("--signed-manifest", type=Path, help="manifest produced from verified upstream macOS clients")
    args = parser.parse_args()
    installed = args.directory.resolve()
    manifest = json.loads((ROOT / "resources/releases.json").read_text())
    packaged_manifest = unique(installed.rglob("releases.json"), "release manifest")
    if json.loads(packaged_manifest.read_text()) != manifest:
        raise ValueError("Packaged release manifest differs from the source lock")
    payload = packaged_manifest.parent / "payload"
    expected = json.loads(args.signed_manifest.read_text()) if args.signed_manifest else manifest
    if json.loads((payload / "packaged-releases.json").read_text()) != expected:
        raise ValueError("Packaged client hashes do not match this build")
    if args.signed_manifest:
        for name, entry in expected["targets"][args.target].items():
            if entry["upstreamBinarySha256"] != manifest["targets"][args.target][name]["binarySha256"]:
                raise ValueError(f"{name}: unrecognized upstream binary")
    suffix = ".exe" if "windows" in args.target else ""
    manager = unique(installed.rglob("lollipop-node-manager" + suffix), "manager")
    gui = unique(installed.rglob("lollipop" + suffix), "desktop executable")
    if gui.parent != manager.parent:
        raise ValueError("The desktop app expects the supervisor next to its executable")
    with tempfile.TemporaryDirectory(prefix="lollipop-package-test-") as temp:
        env = {**os.environ, "HOME": temp, "USERPROFILE": temp, "XDG_CONFIG_HOME": temp}
        if not args.inspect_only:
            subprocess.run([manager, "--version"], cwd=temp, env=env, check=True, timeout=30)
        release_target = "x86_64-pc-windows-msvc" if args.target == "x86_64-pc-windows-gnu" else args.target
        for name, release in expected["targets"][release_target].items():
            binary = Path(temp) / (name + suffix)
            with gzip.open(payload / (name + ".gz"), "rb") as src, binary.open("wb") as dst:
                shutil.copyfileobj(src, dst)
            with binary.open("rb") as src:
                digest = hashlib.sha256()
                for chunk in iter(lambda: src.read(1024 * 1024), b""):
                    digest.update(chunk)
                if digest.hexdigest() != release["binarySha256"]:
                    raise ValueError(f"{name}: packaged binary SHA-256 mismatch")
            binary.chmod(0o700)
            arg = {"gpop": "version", "poprysm": "--version", "ethstaker-deposit": "--help"}[name]
            if not args.inspect_only:
                subprocess.run([binary, arg], cwd=temp, env=env, check=True, timeout=90,
                               stdout=subprocess.DEVNULL)
            result = "verified" if args.inspect_only else "verified and executable"
            print(f"{name}: {manifest['projects'][name]['tag']} · {result}")


if __name__ == "__main__":
    main()
