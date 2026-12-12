"""Stage the pinned universal Sparkle framework and compile our native user driver."""
import hashlib
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
VERSION = "2.10.1"
DIGEST = "1a856d2a9edb8e628de88121d7be04cf0e2167f8641650b78fca00b14244cf27"
target = sys.argv[1]
arch = {"aarch64-apple-darwin": "arm64", "x86_64-apple-darwin": "x86_64"}[target]
staging = ROOT / "src-tauri/binaries"
cache = Path.home() / ".cache/lollipop/archives"
cache.mkdir(parents=True, exist_ok=True)
archive = cache / f"Sparkle-{VERSION}.tar.xz"
if not archive.exists() or hashlib.sha256(archive.read_bytes()).hexdigest() != DIGEST:
    with tempfile.NamedTemporaryFile(dir=cache) as temp:
        subprocess.run(["curl", "-fLsS", "--retry", "3", "-o", temp.name,
                        f"https://github.com/sparkle-project/Sparkle/releases/download/{VERSION}/{archive.name}"], check=True)
        if hashlib.sha256(Path(temp.name).read_bytes()).hexdigest() != DIGEST:
            raise ValueError("Sparkle archive SHA-256 mismatch")
        # Copy via a second name to keep NamedTemporaryFile's cleanup valid.
        pending = Path(temp.name + ".verified")
        os.link(temp.name, pending)
        os.replace(pending, archive)
with tempfile.TemporaryDirectory(dir=staging) as temp:
    subprocess.run(["tar", "-xf", archive, "-C", temp], check=True)
    framework = staging / "Sparkle.framework"
    if framework.exists():
        shutil.rmtree(framework)
    os.rename(Path(temp) / framework.name, framework)
subprocess.run(["xcrun", "clang", "-arch", arch, "-mmacosx-version-min=12.0", "-fobjc-arc",
                "-F", staging, "-framework", "Foundation", "-framework", "Sparkle",
                "-Wl,-rpath,@executable_path/../Frameworks", ROOT / "src-tauri/macos/update.m",
                "-o", staging / f"lollipop-update-{target}"], check=True)
feed = f"https://github.com/popcateum/lollipop/releases/latest/download/appcast-macos-{arch}.xml"
(staging / "Sparkle.plist").write_bytes(plistlib.dumps({
    "SUFeedURL": feed, "SUPublicEDKey": (ROOT / "resources/updates/sparkle.pub").read_text().strip(),
    "SUEnableAutomaticChecks": False, "SUAllowsAutomaticUpdates": False,
    "SUVerifyUpdateBeforeExtraction": True, "SURequireSignedFeed": True,
}))
