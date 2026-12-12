#!/usr/bin/env python3
"""Exercise an installed Linux desktop build in a fresh Xvfb and D-Bus session.

Requires WebKitWebDriver (webkit2gtk-driver), xvfb-run, xauth, and dbus-run-session.
Run as a non-root user: python3 build-support/smoke-linux-ui.py [--screenshot out.png]
Pass --exercise-nodes inside a disposable Docker container with only loopback
active to exercise the bundled execution and beacon clients.
"""
import argparse
import base64
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request


def wait_until(read, timeout=15):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        value = read()
        if value:
            return value
        time.sleep(0.15)
    raise RuntimeError("Timed out waiting for the installed Lollipop UI")


def require_isolated_docker():
    if not Path("/.dockerenv").is_file():
        raise RuntimeError("--exercise-nodes requires a disposable Docker container")
    devices = {p.name: int((p / "flags").read_text(), 16) for p in Path("/sys/class/net").iterdir() if p.is_dir()}
    if {name for name, flags in devices.items() if flags & 1} != {"lo"}:
        raise RuntimeError("Use --network none: only loopback may be up")


def exercise_nodes(invoke, click_button, click_css, reopen, http, profile):
    def running_pair():
        snapshot = invoke("get_snapshot")
        nodes = {n["role"]: n for n in snapshot["nodes"]}
        assert not nodes["validator"]["running"] and nodes["validator"]["pid"] is None
        if snapshot["chainId"] is None or snapshot["blockHeight"] is None:
            return False
        assert snapshot["chainId"] == 1213, snapshot
        pair = {}
        for role, name in [("execution", "gpop"), ("beacon", "poprysm")]:
            node = nodes[role]
            if not node["running"] or not node["pid"]:
                return False
            proc = Path("/proc") / str(node["pid"])
            executable = (proc / "exe").resolve(strict=True)
            assert executable.name == name and executable.is_relative_to(Path.home()), executable
            assert os.fsencode(profile / role) in (proc / "cmdline").read_bytes().split(b"\x00")
            assert not node["ownershipUncertain"], node
            pair[role] = node["pid"]
        return pair, snapshot["blockHeight"]

    def beacon_version():
        try:
            with http.open("http://127.0.0.1:33500/eth/v1/node/version", timeout=2) as response:
                return json.load(response)["data"]["version"]
        except (urllib.error.URLError, TimeoutError):
            return False

    require_isolated_docker()
    click_button("실행 설정")
    click_css('dialog[open] input[name="beacon-sync-mode"][value="genesis"]')
    click_button("설정 저장")
    assert all(not n["running"] for n in invoke("get_snapshot")["nodes"])
    click_button("실행·비콘 시작")
    pair, height = wait_until(running_pair, 90)
    version = wait_until(beacon_version, 75)
    assert isinstance(version, str) and version.strip(), version
    logs = {role: invoke("get_logs", {"role": role, "limit": 100}) for role in pair}
    assert all(logs.values()), "Expected logs from both clients"
    print(f"Dashboard started execution and beacon: chain 1213, block {height}, {version}, PIDs {pair}", flush=True)
    reopen()
    assert Path(invoke("get_settings")["dataDir"]) == profile
    reopened, _ = wait_until(running_pair, 30)
    assert pair == reopened, (pair, reopened)
    click_button("전체 중지")

    def stopped():
        return all(not n["running"] and n["pid"] is None and not n["ownershipUncertain"]
                   for n in invoke("get_snapshot")["nodes"])
    wait_until(stopped, 100)
    for role, lines in logs.items():
        retained = invoke("get_logs", {"role": role, "limit": 500})
        assert set(retained).intersection(lines), f"Lost {role} logs"
    print("Reopened desktop retained both PIDs; group stop and retained role logs passed.", flush=True)


def smoke(args):
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        port = probe.getsockname()[1]
    base = f"http://127.0.0.1:{port}"
    http = urllib.request.build_opener(urllib.request.ProxyHandler({}))

    def request(method, path, data=None, timeout=15):
        payload = None if data is None else json.dumps(data).encode()
        req = urllib.request.Request(base + path, data=payload, method=method,
                                     headers={"Content-Type": "application/json"})
        try:
            with http.open(req, timeout=timeout) as response:
                return json.load(response)["value"]
        except urllib.error.HTTPError as error:
            raise RuntimeError(error.read().decode()) from error

    def listening():
        if driver.poll() is not None:
            raise RuntimeError("WebKitWebDriver exited before opening a session")
        try:
            return request("GET", "/status")
        except urllib.error.URLError:
            return False

    session = None
    log = Path.home() / "webdriver.log"
    with log.open("wb") as out:
        driver = subprocess.Popen(["WebKitWebDriver", "--host=local", f"--port={port}"],
                                  stdout=out, stderr=subprocess.STDOUT)
        try:
            wait_until(listening)
            capabilities = {"alwaysMatch": {"webkitgtk:browserOptions": {
                "binary": str(args.binary), "args": [],
            }}}
            def script(js, values=None, asynchronous=False):
                endpoint = "/execute/async" if asynchronous else "/execute/sync"
                return request("POST", session + endpoint, {"script": js, "args": values or []})

            def invoke(name, values=None):
                result = script("""
                    const [name, value, done] = arguments;
                    window.__TAURI_INTERNALS__.invoke(name, value)
                        .then(result => done({result}), e => done({error: String(e)}));
                """, [name, values or {}], True)
                if "error" in result:
                    raise RuntimeError(f"{name}: {result['error']}")
                return result["result"]

            def open_app():
                nonlocal session
                result = request("POST", "/session", {"capabilities": capabilities}, timeout=60)
                session = "/session/" + result["sessionId"]
                wait_until(lambda: script("return !!document.querySelector('main h1') && !!window.__TAURI_INTERNALS__?.invoke"))

            def click(using, selector):
                element = request("POST", session + "/element", {"using": using, "value": selector})
                element_id = element["element-6066-11e4-a52e-4f735466cecf"]
                request("POST", session + "/element/" + element_id + "/click", {})

            def click_button(title):
                wait_until(lambda: script("""return [...document.querySelectorAll('.node-actions button, dialog[open] button')]
                    .some(b => b.textContent.trim() === arguments[0] && !b.disabled)""", [title]), 30)
                click("xpath", f"//button[normalize-space(.)='{title}' and not(@disabled)]")

            def click_css(selector):
                wait_until(lambda: script("return !!document.querySelector(arguments[0])", [selector]))
                click("css selector", selector)

            def reopen():
                nonlocal session
                request("DELETE", session, timeout=15)
                session = None
                open_app()

            open_app()
            # The operator walkthrough below uses Korean button labels.
            script("localStorage.setItem('lollipop.ui.language', 'ko'); location.reload()")
            wait_until(lambda: script("return document.documentElement.lang === 'ko' && !!document.querySelector('.hero')"))
            settings = invoke("get_settings")
            assert Path(settings["dataDir"]).is_relative_to(Path.home()), settings
            snapshot = invoke("get_snapshot")
            assert {r["role"] for r in snapshot["nodes"]} == {"execution", "beacon", "validator"}
            assert all(not r["running"] and r["pid"] is None for r in snapshot["nodes"])
            assert invoke("get_logs", {"role": "beacon", "limit": 10}) == []

            wait_until(lambda: script("return document.querySelector('.hero h1')?.textContent === '노드 중지됨'"))
            script("""
                const done = arguments[0];
                document.fonts.ready.then(() => requestAnimationFrame(() => requestAnimationFrame(() => done(true))));
            """, asynchronous=True)
            print("Installed dashboard and native node-manager IPC passed.", flush=True)
            if args.screenshot:
                # WebKitGTK's compositor can return the first backing frame immediately
                # after layout has settled. Allow the frame to reach the native window.
                time.sleep(0.5)
                args.screenshot.write_bytes(base64.b64decode(request("GET", session + "/screenshot")))
            if args.exercise_nodes:
                exercise_nodes(invoke, click_button, click_css, reopen, http, Path(settings["dataDir"]))

            titles = script("return Array.from(document.querySelectorAll('.app-header nav button[title], .settings-nav[title]'), e => e.title)")
            assert len(titles) >= 5 and "설정" in titles, titles
            for title in titles:
                selector = ".app-header button[title=" + json.dumps(title, ensure_ascii=False) + "]"
                click("css selector", selector)
                wait_until(lambda: script("return document.querySelector('.app-header button[aria-current=page]')?.title", []) == title)
                heading = ".wallet-hero h2" if title == "지갑" else "main h1"
                assert wait_until(lambda: script("return !!document.querySelector(arguments[0])?.textContent.trim()", [heading])), title
                assert script("return document.documentElement.scrollWidth <= innerWidth"), title
            print("Native navigation passed:", ", ".join(titles), flush=True)
        finally:
            if session:
                try:
                    request("DELETE", session, timeout=5)
                except Exception as error:
                    print("Could not close WebDriver session:", error, file=sys.stderr)
            driver.terminate()
            try:
                driver.wait(timeout=5)
            except subprocess.TimeoutExpired:
                driver.kill()
                driver.wait()
            if sys.exc_info()[0]:
                print(log.read_text(errors="replace")[-3000:], file=sys.stderr)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=Path("/usr/bin/lollipop"))
    parser.add_argument("--screenshot", type=Path)
    parser.add_argument("--exercise-nodes", action="store_true", help="start/reconnect/stop real nodes inside an isolated Docker container")
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if sys.platform != "linux" or os.geteuid() == 0:
        parser.error("Run this Linux package test as a non-root user")
    if args.exercise_nodes:
        require_isolated_docker()
    args.binary = args.binary.resolve(strict=True)
    if args.worker:
        smoke(args)
        return
    with tempfile.TemporaryDirectory(prefix="lollipop-ui-") as directory:
        home = Path(directory)
        runtime = home / "runtime"
        runtime.mkdir(mode=0o700)
        env = dict(os.environ, HOME=directory, XDG_RUNTIME_DIR=str(runtime),
                   XDG_CONFIG_HOME=str(home / "config"), XDG_DATA_HOME=str(home / "data"),
                   XDG_CACHE_HOME=str(home / "cache"), TAURI_WEBVIEW_AUTOMATION="true")
        try:
            subprocess.run(["xvfb-run", "-a", "--server-args=-screen 0 1500x1000x24 -nolisten tcp",
                            "dbus-run-session", "--", sys.executable, __file__, *sys.argv[1:], "--worker"],
                           check=True, env=env)
        finally:
            # Closing the desktop deliberately leaves its manager running.
            for lock in (home / "data").rglob(".manager.lock"):
                subprocess.run([str(args.binary.with_name("lollipop-node-manager")), "shutdown",
                                "--data-dir", str(lock.parent)], env=env, timeout=105 if args.exercise_nodes else 10, check=False)


if __name__ == "__main__":
    main()
