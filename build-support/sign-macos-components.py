"""Prepare signed component bytes and a matching compile-time manifest."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("target", choices=["aarch64-apple-darwin", "x86_64-apple-darwin"])
parser.add_argument("directory", type=Path)
parser.add_argument("--identity", required=True)
args = parser.parse_args()
args.directory.mkdir(parents=True, exist_ok=True)
manifest = json.loads((ROOT / "resources/releases.json").read_text())
subprocess.run(["python3", ROOT / "scripts/prepare-sidecars.py", "--target", args.target], check=True)
for name, entry in manifest["targets"][args.target].items():
    original = ROOT / "src-tauri/binaries" / f"{name}-{args.target}"
    if hashlib.sha256(original.read_bytes()).hexdigest() != entry["binarySha256"]:
        raise ValueError(f"Unrecognized upstream {name}")
    dest = args.directory / name
    shutil.copy2(original, dest)
    command = ["codesign", "--force", "--options", "runtime", "--timestamp", "--sign", args.identity]
    if name == "ethstaker-deposit":
        # The upstream PyInstaller executable loads its embedded Python runtime.
        command += ["--entitlements", str(ROOT / "src-tauri/macos/deposit-entitlements.plist")]
    subprocess.run([*command, dest], check=True)
    subprocess.run(["codesign", "--verify", "--strict", dest], check=True)
    entry["upstreamBinarySha256"] = entry["binarySha256"]
    entry["binarySha256"] = hashlib.sha256(dest.read_bytes()).hexdigest()
(args.directory / "packaged-releases.json").write_text(json.dumps(manifest, indent=2) + "\n")
