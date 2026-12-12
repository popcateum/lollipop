"""Sign Sparkle's nested helpers and notarize a Developer ID build for release."""
import argparse
import json
from pathlib import Path
import plistlib
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("app", type=Path)
parser.add_argument("output", type=Path, help="destination ZIP")
parser.add_argument("--identity", required=True)
parser.add_argument("--profile", required=True, help="notarytool Keychain profile")
args = parser.parse_args()
app = args.app.resolve(strict=True)
info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
if not info.get("SURequireSignedFeed") or not info.get("SUPublicEDKey"):
    raise ValueError("Missing Sparkle release settings")
payload = app / "Contents/Resources/payload/packaged-releases.json"
target = {"arm64": "aarch64-apple-darwin", "x86_64": "x86_64-apple-darwin"}[
    subprocess.check_output(["lipo", "-archs", app / "Contents/MacOS/lollipop"], text=True).strip()]
if not all("upstreamBinarySha256" in entry for entry in json.loads(payload.read_text())["targets"][target].values()):
    raise ValueError("Use a build with Developer ID signed node and deposit binaries")
args.output.parent.mkdir(parents=True, exist_ok=True)
framework = app / "Contents/Frameworks/Sparkle.framework"
current = framework / "Versions/Current"
for item in [current / "Autoupdate", current / "Updater.app", *sorted((current / "XPCServices").glob("*.xpc")), framework, app]:
    subprocess.run(["codesign", "--force", "--options", "runtime", "--timestamp", "--sign", args.identity, item], check=True)
subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)
with tempfile.TemporaryDirectory() as scratch:
    upload = Path(scratch) / (args.output.stem + ".zip")
    subprocess.run(["ditto", "-c", "-k", "--keepParent", app, upload], check=True)
    result = subprocess.run(["xcrun", "notarytool", "submit", upload, "--keychain-profile", args.profile,
                             "--wait", "--output-format", "json"], capture_output=True, text=True)
    print(result.stdout, result.stderr, flush=True)
    result.check_returncode()
    receipt = json.loads(result.stdout)
    if receipt["status"] != "Accepted":
        subprocess.run(["xcrun", "notarytool", "log", receipt["id"], "--keychain-profile", args.profile], check=True)
        raise ValueError("Apple rejected this archive")
    subprocess.run(["xcrun", "stapler", "staple", app], check=True)
    subprocess.run(["xcrun", "stapler", "validate", app], check=True)
    subprocess.run(["spctl", "--assess", "--type", "execute", app], check=True)
    subprocess.run(["ditto", "-c", "-k", "--keepParent", app, args.output], check=True)
