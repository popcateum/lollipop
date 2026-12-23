#!/usr/bin/env python3
"""Observe an actual managed validator's attestation in an isolated beacon block."""
import argparse
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import signal
import subprocess
import sys
import tempfile
import time
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
CHAIN_ID = 49991
FORK = "0x100004bd"
EXIT_FORK = "0x120004bd"
FEE = "0x" + "33" * 20
DEPOSIT = "0x" + "22" * 20
PORTS = dict(executionRpc=19506, engine=19551, beaconRest=13500, beaconGrpc=14000,
             executionP2p=16060, beaconTcp=13000, beaconUdp=12000, beaconMetrics=18080,
             validatorMetrics=18081)
# Upstream release checksum files for the test-only Phase0 SSZ compiler.
PRYSMCTL = {
    "aarch64": "676c3f2688503f422981bcaa2926213f7052aaeb7004ff7f6546156e6085b68d",
    "x86_64": "8ee62e5052332b6e7f87b6cc787b63fcf4b3b7d426ff0257b2a3c86107895312",
}


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def check_environment(bins, compiler):
    if sys.platform != "linux" or not Path("/.dockerenv").is_file():
        raise ValueError("Run inside a disposable Docker container with --network none")
    for iface in Path("/sys/class/net").iterdir():
        if iface.is_dir() and iface.name != "lo" and int((iface / "flags").read_text(), 16) & 1:
            raise ValueError("Refusing to run with an active non-loopback interface")
    arch = platform.machine()
    if digest(compiler) != PRYSMCTL[arch]:
        raise ValueError("Unexpected prysmctl executable; use the documented v3.1.2 fixture compiler")
    release = json.loads((ROOT / "resources/releases.json").read_text())
    entries = release["targets"][arch + "-unknown-linux-gnu"]
    for name in ("gpop", "poprysm", "ethstaker-deposit"):
        if digest(bins / name) != entries[name]["binarySha256"]:
            raise ValueError(f"Unexpected {name} executable")


def run(*args, stdin=None, timeout=180, private=False):
    result = subprocess.run(list(map(str, args)), input=stdin, capture_output=True,
                            encoding="utf-8", timeout=timeout)
    if result.returncode:
        # The key tool can print interactive secret prompts and values.
        detail = "" if private else result.stderr[-1500:]
        raise RuntimeError(f"{Path(args[0]).name} exited with {result.returncode}. {detail}")
    return result.stdout


def stop(process):
    if process.poll() is None:
        process.send_signal(signal.SIGINT)
        try:
            process.wait(timeout=35)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=5)


def launch(stack, log, *args):
    with log.open("w") as output:
        p = subprocess.Popen(list(map(str, args)), stdout=output, stderr=subprocess.STDOUT)
    stack.callback(stop, p)
    return p


def beacon(path):
    with urllib.request.urlopen(f"http://127.0.0.1:{PORTS['beaconRest']}{path}", timeout=2) as response:
        return json.load(response)["data"]


def wait(label, read, timeout):
    deadline = time.monotonic() + timeout
    error = None
    while time.monotonic() < deadline:
        try:
            value = read()
            if value:
                return value
        except (OSError, ValueError, KeyError) as exc:
            error = exc
        time.sleep(0.5)
    raise RuntimeError(f"Timed out waiting for {label}. {error or ''}")


def make_wallets(work, profile, bins):
    password = work / "password"
    password.write_text("disposable-isolated-test-password")
    phrase = work / "words"
    cli = [bins / "ethstaker-deposit", "--language", "English", "--non_interactive"]
    run(*cli, "generate-mnemonic", "--mnemonic_language", "English", "--output_file", phrase, private=True)
    domain = dict(network_name="rehearsal", genesis_fork_version=FORK, exit_fork_version=EXIT_FORK,
                  multiplier=1, min_activation_amount=32, min_deposit_amount=1)
    # The recovery phrase enters only through stdin. The password protects only this disposable fixture.
    answers = "\n".join([phrase.read_text().strip(), "0", FEE, FEE, ""])
    try:
        run(*cli, "existing-mnemonic", "--mnemonic_language", "English", "--validator_start_index", "0",
            "--num_validators", "8", "--folder", work, "--keystore_password", password.read_text(),
            "--devnet_chain_setting", json.dumps(domain), "--eth1_withdrawal_address", FEE, "--pbkdf2",
            stdin=answers, private=True)
    finally:
        phrase.unlink(missing_ok=True)
    keys = work / "validator_keys"
    files = sorted(keys.glob("keystore*.json"))
    pubkeys = [json.loads(f.read_text())["pubkey"].lower() for f in files]
    if len(files) != 8 or len(set(pubkeys)) != 8:
        raise RuntimeError("Expected eight distinct freshly generated validator keys")
    for name, entries, wallet in (("managed", files[:4], profile / "wallet"),
                                  ("producer", files[4:], work / "producer-wallet")):
        selected = work / name
        selected.mkdir()
        for item in entries:
            (selected / item.name).write_bytes(item.read_bytes())
        run(bins / "poprysm", "validator", "accounts", "import", "--accept-terms-of-use",
            "--keys-dir", selected, "--wallet-dir", wallet, "--wallet-password-file", password,
            "--account-password-file", password, private=True)
    return password, next(keys.glob("deposit_data*.json")), set(pubkeys[:4])


def set_genesis_execution_anchor(state_file, block_hash):
    # Prysmctl v3.1.2 sets a dummy ETH1 block hash when generating Phase0 SSZ from
    # deposit data. Bind exactly the ETH1Data.block_hash and RANDAO mixes to our
    # real EL genesis. These fixed field offsets apply to the mainnet SSZ preset.
    data = bytearray(state_file.read_bytes())
    eth1_block = 8 + 32 + 8 + 16 + 112 + (2 * 8192 * 32) + 4 + 32 + 8
    randao = eth1_block + 32 + 4 + 8 + 4 + 4
    for start, count in ((eth1_block, 1), (randao, 65536)):
        end = start + count * 32
        if data[start:end] != bytes([66]) * (count * 32):
            raise ValueError("Unexpected Prysmctl Phase0 genesis layout")
        data[start:end] = bytes.fromhex(block_hash[2:]) * count
    state_file.write_bytes(data)


def make_network(work, profile, bins, compiler, deposits):
    network = profile / "network"
    network.mkdir()
    cfg = {fork: 0 for fork in ("homesteadBlock", "eip150Block", "eip155Block", "eip158Block",
                                "byzantiumBlock", "constantinopleBlock", "petersburgBlock",
                                "istanbulBlock", "muirGlacierBlock", "berlinBlock", "londonBlock",
                                "popsongBlock", "popcornBlock")}
    cfg.update(chainId=CHAIN_ID, terminalTotalDifficulty=0, shanghaiTime=0, ethash={})
    el = network / "el.json"
    # Poprysm polls get_deposit_count() even with a preloaded genesis. The test
    # contract returns the eight genesis deposits as ABI-encoded little-endian bytes.
    deposit = dict(balance="0x0", code="0x60206000526008602052600860f81b60405260606000f3")
    el.write_text(json.dumps(dict(config=cfg, difficulty="0x0", timestamp=hex(int(time.time())),
                                  gasLimit="0x1c9c380", alloc={DEPOSIT: deposit})))
    anchor_db = work / "anchor"
    run(bins / "gpop", "--datadir", anchor_db, "init", el)
    # A genesis-only gpop reports an unfinished transaction index. Produce real
    # blocks before starting the manager so its normal sync checks can pass.
    result = run(bins / "gpop", "--verbosity", "0", "--datadir", anchor_db, "--networkid", CHAIN_ID,
                 "--dev", "--dev.period", "1", "--authrpc.port", "0",
                 "--exec", "admin.sleepBlocks(2, 15); if (eth.blockNumber > 0) eth.getBlock(0).hash", "console")
    match = re.search(r"0x[0-9a-f]{64}", result)
    if not match:
        raise RuntimeError("gpop failed to produce the initial rehearsal blocks")
    block_hash = match[0]
    execution = profile / "execution"
    execution.mkdir()
    (anchor_db / "gpop").rename(execution / "gpop")
    (execution / ".lollipop-genesis").write_text(digest(el))
    consensus = network / "consensus.yaml"
    config = dict(CONFIG_NAME="lollipop-isolated-attestation", PRESET_BASE="mainnet",
                  MIN_GENESIS_ACTIVE_VALIDATOR_COUNT=8, MIN_GENESIS_TIME=0, GENESIS_DELAY=1,
                  GENESIS_FORK_VERSION=FORK, ALTAIR_FORK_VERSION="0x110004bd", ALTAIR_FORK_EPOCH=100,
                  BELLATRIX_FORK_VERSION=EXIT_FORK, BELLATRIX_FORK_EPOCH=110,
                  SECONDS_PER_SLOT=3,
                  SECONDS_PER_ETH1_BLOCK=2, ETH1_FOLLOW_DISTANCE=4, DEPOSIT_CHAIN_ID=CHAIN_ID,
                  DEPOSIT_NETWORK_ID=CHAIN_ID, DEPOSIT_CONTRACT_ADDRESS=DEPOSIT,
                  TERMINAL_TOTAL_DIFFICULTY="0")
    # Use distinct versions and finite epochs so Poprysm can compute future fork slots.
    for index, fork in enumerate(("CAPELLA", "DENEB", "ELECTRA", "FULU", "GLOAS", "HEZE")):
        config[f"{fork}_FORK_VERSION"] = f"0x{0x13 + index:02x}0004bd"
        config[f"{fork}_FORK_EPOCH"] = 120 + 10 * index
    # Prysm's YAML loader accepts fork fields as an unquoted 0x-prefixed byte sequence.
    consensus.write_text("".join(f"{key}: {v if key.endswith('_FORK_VERSION') else json.dumps(v)}\n"
                                 for key, v in config.items()))
    state = network / "genesis.ssz"
    run(compiler, "testnet", "generate-genesis", "--chain-config-file", consensus, "--num-validators", "8",
        "--deposit-json-file", deposits, "--genesis-time", int(time.time()) + 45, "--output-ssz", state)
    set_genesis_execution_anchor(state, block_hash)

    def asset(path):
        return {"file": path.name, "sha256": digest(path)}
    manifest = dict(name="Isolated signing rehearsal", chainId=CHAIN_ID, forkVersion=FORK,
                    exitForkVersion=EXIT_FORK, checkpointBlock=0, checkpointHash=block_hash,
                    depositAddress=DEPOSIT, depositBlock=0, ports=PORTS, elGenesis=asset(el),
                    beaconConfig=asset(consensus), beaconGenesis=asset(state))
    (network / "network.json").write_text(json.dumps(manifest))
    # This network has a single beacon. Publishing must not wait for a remote peer.
    options = dict(
        execution=dict(httpIp="127.0.0.1", rpcPort=PORTS["executionRpc"], enginePort=PORTS["engine"],
                       p2pPort=PORTS["executionP2p"], discoveryPort=PORTS["executionP2p"],
                       maxPeers=0, noDiscovery=True, jsonLogs=False),
        beacon=dict(httpIp="127.0.0.1", restPort=PORTS["beaconRest"], grpcPort=PORTS["beaconGrpc"],
                    metricsPort=PORTS["beaconMetrics"], tcpPort=PORTS["beaconTcp"], udpPort=PORTS["beaconUdp"],
                    quicPort=PORTS["beaconTcp"], maxPeers=100, noDiscovery=True,
                    subscribeAllSubnets=False, advanced={"min-sync-peers": 0}))
    (profile / "client-options.json").write_text(json.dumps(options))
    return consensus, block_hash


def find_attestation(done, indexes):
    current = int(beacon("/eth/v1/beacon/headers/head")["header"]["message"]["slot"])
    for slot in range(max(1, current - 10), current + 1):
        if slot in done:
            continue
        try:
            attestations = beacon(f"/eth/v2/beacon/blocks/{slot}/attestations")
        except OSError:
            continue  # Skipped slot, or its block has not arrived yet.
        for attestation in attestations:
            duty = attestation["data"]
            committees = beacon(f"/eth/v1/beacon/states/head/committees?slot={duty['slot']}&index={duty['index']}")
            bits = bytes.fromhex(attestation["aggregation_bits"][2:])
            for committee in committees:
                if committee["slot"] != duty["slot"] or committee["index"] != duty["index"]:
                    continue
                for pos, index in enumerate(committee["validators"]):
                    voted = pos // 8 < len(bits) and bits[pos // 8] & (1 << (pos % 8))
                    if voted and int(index) in indexes and any(bytes.fromhex(attestation["signature"][2:])):
                        return dict(validatorIndex=index, attestedSlot=duty["slot"], includedInBlock=slot)
        done.add(slot)
    return None


def exercise(work, bins, manager, compiler):
    profile = work / "profile"
    profile.mkdir()
    password, deposits, keys = make_wallets(work, profile, bins)
    consensus, checkpoint = make_network(work, profile, bins, compiler, deposits)
    run(manager, "autostart", "--data-dir", profile, "--roles", "execution,beacon,validator",
        "--fee-recipient", FEE, "--wallet-password-file", password)
    with ExitStack() as stack:
        launch(stack, work / "manager.log", manager, "serve", "--data-dir", profile, "--bin-dir", bins)
        wait("beacon API", lambda: beacon("/eth/v1/node/version"), 100)
        launch(stack, work / "producer.log", bins / "poprysm", "validator", "--accept-terms-of-use",
               "--datadir", work / "producer-data", "--wallet-dir", work / "producer-wallet",
               "--wallet-password-file", password, "--suggested-fee-recipient", FEE,
               "--chain-config-file", consensus, "--beacon-rpc-provider", f"127.0.0.1:{PORTS['beaconGrpc']}",
               "--beacon-rest-api-provider", f"http://127.0.0.1:{PORTS['beaconRest']}", "--monitoring-port", "18082")
        validators = wait("active genesis validators",
                          lambda: beacon("/eth/v1/beacon/states/head/validators?status=active_ongoing"), 100)
        indexes = {int(v["index"]) for v in validators if v["validator"]["pubkey"][2:].lower() in keys}
        if len(validators) != 8 or len(indexes) != len(keys):
            raise ValueError("Genesis does not contain all eight active validators and four managed keys")
        done = set()
        proof = wait("managed validator attestation in canonical beacon block",
                     lambda: find_attestation(done, indexes), 200)
        print(json.dumps(dict(chainId=CHAIN_ID, checkpoint=checkpoint, **proof)), flush=True)
    # Subprocesses stop before TemporaryDirectory removes the synthetic history.


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("bin-dir", "manager", "prysmctl"):
        parser.add_argument("--" + flag, required=True, type=Path)
    args = parser.parse_args()
    os.umask(0o077)
    bins, manager, compiler = (p.resolve(strict=True) for p in (args.bin_dir, args.manager, args.prysmctl))
    check_environment(bins, compiler)
    with tempfile.TemporaryDirectory(prefix="lollipop-attestation-") as temp:
        exercise(Path(temp), bins, manager, compiler)


if __name__ == "__main__":
    main()
