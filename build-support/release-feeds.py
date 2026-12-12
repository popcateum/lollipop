"""Sign five completed packages and produce the feeds for one GitHub release."""
import argparse
import base64
from datetime import datetime, timezone
from email.utils import format_datetime
import hashlib
import json
from pathlib import Path
import subprocess
import xml.etree.ElementTree as XML

ROOT = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("directory", type=Path)
parser.add_argument("--sparkle-bin", type=Path, required=True, help="bin directory from the pinned Sparkle archive")
parser.add_argument("--tauri-key", type=Path, required=True)
args = parser.parse_args()
assets = args.directory.resolve(strict=True)
tools = args.sparkle_bin.resolve(strict=True)
account = "org.popcateum.lollipop"
config = json.loads((ROOT / "src-tauri/tauri.conf.json").read_text())
version = config["version"]
tag_url = "https://github.com/popcateum/lollipop/releases/download/v" + version + "/"
now = datetime.now(timezone.utc)
sparkle = "http://www.andymatuschak.org/xml-namespaces/sparkle"
XML.register_namespace("sparkle", sparkle)

def run(*args):
    return subprocess.check_output(args, text=True).strip()

if run(tools / "generate_keys", "--account", account, "-p") != (ROOT / "resources/updates/sparkle.pub").read_text().strip():
    raise ValueError("Sparkle signing key differs from the embedded key")
pub = config["plugins"]["updater"]["pubkey"]
if Path(str(args.tauri_key) + ".pub").read_text().strip() != pub:
    raise ValueError("Tauri signing key differs from the embedded key")
platforms = {}
outputs = []
for platform, suffix in [("windows-x86_64", "x64-setup.exe"), ("linux-x86_64", "amd64.deb"), ("linux-aarch64", "arm64.deb")]:
    package = assets / f"Lollipop_{version}_{suffix}"
    run(ROOT / "node_modules/.bin/tauri", "signer", "sign", "--private-key-path", args.tauri_key,
        "--app-version", version, package)
    signature = Path(str(package) + ".sig")
    encoded = signature.read_text().strip()
    if f"version:{version}" not in base64.b64decode(encoded).decode().splitlines()[2].split("\t"):
        raise ValueError("Tauri signature is missing the release version")
    platforms[platform] = {"signature": encoded, "url": tag_url + package.name}
    outputs.extend([package, signature])
latest = assets / "latest.json"
latest.write_text(json.dumps({"version": version, "pub_date": now.isoformat(), "platforms": platforms}, indent=2) + "\n")
outputs.append(latest)
for arch in ["arm64", "x86_64"]:
    package = assets / f"Lollipop_{version}_macos_{arch}.zip"
    signer = [tools / "sign_update", "--account", account]
    signature = run(*signer, "-p", package)
    run(*signer, "--verify", package, signature)
    root = XML.Element("rss", version="2.0")
    channel = XML.SubElement(root, "channel")
    XML.SubElement(channel, "title").text = f"Lollipop for macOS ({arch})"
    item = XML.SubElement(channel, "item")
    XML.SubElement(item, "title").text = f"Lollipop {version}"
    XML.SubElement(item, "pubDate").text = format_datetime(now)
    for key, value in [("version", version), ("shortVersionString", version), ("minimumSystemVersion", "12.0")]:
        XML.SubElement(item, f"{{{sparkle}}}{key}").text = value
    XML.SubElement(item, "enclosure", {"url": tag_url + package.name, "length": str(package.stat().st_size),
                                      "type": "application/octet-stream", f"{{{sparkle}}}edSignature": signature})
    feed = assets / f"appcast-macos-{arch}.xml"
    XML.indent(root)
    XML.ElementTree(root).write(feed, encoding="utf-8", xml_declaration=True)
    run(*signer, feed)
    run(*signer, "--verify", feed)
    outputs.extend([package, feed])
with (assets / "SHA256SUMS.txt").open("w") as out:
    for file in sorted(outputs):
        out.write(hashlib.sha256(file.read_bytes()).hexdigest() + "  " + file.name + "\n")
