#!/usr/bin/env python3
"""Mechanical acceptance for host tick probe -> serve tail -> /api/tick.

Starts a fake `dstjit serve`, a fake shard executable and a fake shard log,
then verifies:
  * tick_probe=true: the API window equals the last DSTJIT_TICK log line,
    the ring honours --tick-history, and TOTAL is exposed separately;
  * tick_probe=false: no DSTJIT_TICK is produced, and /api/tick is
    {"enabled": false, "shards": []}; /api/state reports false.
  * tick_active follows the current run: false before start, true while
    a probe-enabled run is alive, false again after stop.
"""

import json
import os
import shutil
import socket
import stat
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
ENTRY = "dontstarve_dedicated_server_nullrenderer_x64"
CLUSTER = "Cluster_TickCheck"


def free_port() -> int:
    sock = socket.socket()
    sock.bind(("127.0.0.1", 0))
    port = sock.getsockname()[1]
    sock.close()
    return port


def http(port: int, method: str, path: str, body=None):
    data = None
    headers = {}
    if body is not None:
        data = json.dumps(body).encode()
        headers["Content-Type"] = "application/json"
    request = urllib.request.Request(
        f"http://127.0.0.1:{port}{path}", data=data, method=method, headers=headers
    )
    try:
        with urllib.request.urlopen(request, timeout=10) as response:
            return response.status, response.read().decode()
    except urllib.error.HTTPError as error:
        return error.code, error.read().decode()


def wait_until(description: str, timeout: float, predicate):
    deadline = time.time() + timeout
    last = None
    while time.time() < deadline:
        try:
            value = predicate()
        except Exception as error:  # noqa: BLE001 - report the last failure
            last = repr(error)
            time.sleep(0.05)
            continue
        if value:
            return value
        last = value
        time.sleep(0.05)
    raise AssertionError(f"timeout waiting for {description}; last={last!r}")


def build_fixture(root: Path):
    server = root / "server"
    saves = root / "saves"
    cluster = saves / CLUSTER
    bin64 = server / "bin64"
    lib = bin64 / "lib64" / "dstjit"
    lib.mkdir(parents=True)
    (cluster / "Master").mkdir(parents=True)
    (cluster / "cluster.ini").write_text("[SHARD]\nshard_enabled = false\n", encoding="utf-8")
    (cluster / "Master" / "server.ini").write_text(
        "[SHARD]\nis_master = true\n", encoding="utf-8"
    )
    entry = bin64 / ENTRY
    entry.write_text(
        "#!/bin/sh\n"
        'if [ "$DSTJIT_TICK_PROBE" = "1" ]; then\n'
        '  {\n'
        '    echo "DSTJIT_TICK shard=Master n=601 avg=0.101 p50=0.102 p95=0.103 p99=0.104 max=0.105"\n'
        '    echo "DSTJIT_TICK shard=Master n=602 avg=0.201 p50=0.202 p95=0.203 p99=0.204 max=0.205"\n'
        '    echo "DSTJIT_TICK shard=Master n=603 avg=0.301 p50=0.302 p95=0.303 p99=0.304 max=0.305"\n'
        '    echo "DSTJIT_TICK shard=Master n=604 avg=0.401 p50=0.402 p95=0.403 p99=0.404 max=0.405"\n'
        '    echo "DSTJIT_TICK shard=Master n=605 avg=0.501 p50=0.502 p95=0.503 p99=0.504 max=0.505"\n'
        '  } >> "$DSTJIT_LOG_PATH"\n'
        "fi\n"
        "while :; do sleep 1; done\n",
        encoding="utf-8",
    )
    entry.chmod(entry.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    return server, saves, lib / f"DSTJIT_{CLUSTER}_Master.log"


def start_serve(dstjit: Path, server: Path, saves: Path, tick_probe: bool):
    port = free_port()
    command = [
        str(dstjit),
        "serve",
        "--dir",
        str(server),
        "--bind",
        f"127.0.0.1:{port}",
        "--saves-root",
        str(saves),
        "--tick-history",
        "2",
    ]
    # 默认开启，因此显式传值覆盖（false 也必须能在本次 serve 内关闭）。
    command.append("--tick-probe=" + ("true" if tick_probe else "false"))
    env = os.environ.copy()
    # Deliberately leak the env var: serve must remove it when tick_probe=false.
    env["DSTJIT_TICK_PROBE"] = "1"
    proc = subprocess.Popen(
        command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env
    )
    try:
        wait_until(
            "serve /api/health",
            10,
            lambda: http(port, "GET", "/api/health")[0] == 200,
        )
    except Exception:
        proc.kill()
        out, err = proc.communicate(timeout=5)
        raise AssertionError(f"serve did not start\nstdout={out}\nstderr={err}")
    return proc, port


def start_master(port: int):
    status, body = http(port, "POST", f"/api/saves/{CLUSTER}/apply", {})
    assert status == 200, f"apply save: {status} {body}"
    status, body = http(
        port,
        "POST",
        "/api/server/start",
        {"vm": "puc", "shard": "Master", "skip_sign": True},
    )
    assert status == 200, f"start: {status} {body}"


def stop_master(port: int):
    http(
        port,
        "POST",
        "/api/server/stop",
        {"graceful": False, "timeout_s": 3},
    )


def stop_serve(proc: subprocess.Popen):
    proc.terminate()
    try:
        proc.wait(timeout=5)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait(timeout=5)


def append(path: Path, text: str):
    with path.open("a", encoding="utf-8") as handle:
        handle.write(text)


def assert_sample(sample, n, avg, p50, p95, p99, maximum):
    wanted = {
        "n": n,
        "avg": avg,
        "p50": p50,
        "p95": p95,
        "p99": p99,
        "max": maximum,
    }
    for key, want in wanted.items():
        assert sample.get(key) == want, f"{key}: got {sample.get(key)!r}, want {want!r} in {sample}"


def check_enabled(dstjit: Path, root: Path):
    server, saves, log = build_fixture(root)
    proc, port = start_serve(dstjit, server, saves, tick_probe=True)
    try:
        state = json.loads(http(port, "GET", "/api/state")[1])
        assert state["tick_probe"] is True, state
        assert state["tick_active"] is False, state
        start_master(port)
        state = json.loads(http(port, "GET", "/api/state")[1])
        assert state["tick_active"] is True, state

        def tick_value():
            return json.loads(http(port, "GET", "/api/tick?shard=Master")[1])

        def wait_tick(description, predicate, timeout=5):
            def check():
                value = tick_value()
                return value if predicate(value) else None

            return wait_until(description, timeout, check)

        tick = wait_tick(
            "startup tick windows",
            lambda value: bool(value.get("shards"))
            and len(value["shards"][0]["series"]) >= 2,
            timeout=10,
        )
        first = tick["shards"][0]
        assert first["shard"] == "Master", first
        assert [entry["n"] for entry in first["series"]] == [604, 605], first
        assert_sample(first["window"], 605, 0.501, 0.502, 0.503, 0.504, 0.505)
        assert first["total"] is None, first

        # The last DSTJIT_TICK line must be reflected field-for-field.
        append(
            log,
            "DSTJIT_TICK shard=Master n=606 avg=0.601 p50=0.602 p95=0.603 p99=0.604 max=0.605\n",
        )
        tick = wait_tick(
            "last tick window",
            lambda value: bool(value.get("shards"))
            and value["shards"][0]["window"]["n"] == 606,
        )
        assert_sample(
            tick["shards"][0]["window"], 606, 0.601, 0.602, 0.603, 0.604, 0.605
        )
        assert [entry["n"] for entry in tick["shards"][0]["series"]] == [605, 606], tick

        append(
            log,
            "DSTJIT_TICK_TOTAL shard=Master n=9999 avg=0.701 p50=0.702 p95=0.703 p99=0.704 max=0.705\n",
        )
        tick = wait_tick(
            "tick total",
            lambda value: bool(value.get("shards"))
            and value["shards"][0]["total"] is not None,
        )
        assert_sample(
            tick["shards"][0]["total"], 9999, 0.701, 0.702, 0.703, 0.704, 0.705
        )
        stop_master(port)
        state = wait_until(
            "tick_active false after stop",
            5,
            lambda: (
                lambda value: value
                if value["running"] is False and value["tick_active"] is False
                else None
            )(json.loads(http(port, "GET", "/api/state")[1])),
        )
        assert state["tick_probe"] is True, state
    finally:
        stop_serve(proc)
    print("PASS enabled: log -> tail -> /api/tick window/series/total")


def check_disabled(dstjit: Path, root: Path):
    server, saves, log = build_fixture(root)
    proc, port = start_serve(dstjit, server, saves, tick_probe=False)
    try:
        state = json.loads(http(port, "GET", "/api/state")[1])
        assert state["tick_probe"] is False, state
        assert state["tick_active"] is False, state
        start_master(port)
        state = json.loads(http(port, "GET", "/api/state")[1])
        assert state["tick_active"] is False, state
        time.sleep(0.5)
        text = log.read_text(encoding="utf-8", errors="replace") if log.exists() else ""
        assert "DSTJIT_TICK" not in text, text
        status, body = http(port, "GET", "/api/tick")
        assert status == 200, f"{status} {body}"
        assert json.loads(body) == {"enabled": False, "shards": []}, body
        stop_master(port)
    finally:
        stop_serve(proc)
    print("PASS disabled: no tick env/log and enabled:false shape")


def main() -> int:
    dstjit = Path(os.environ.get("DSTJIT_BIN", REPO / "target/debug/dstjit"))
    if not dstjit.is_file():
        print(f"check-tick-probe: missing {dstjit}", file=sys.stderr)
        return 1
    root = Path(tempfile.mkdtemp(prefix="dstjit-tick-check-"))
    try:
        check_enabled(dstjit, root / "enabled")
        check_disabled(dstjit, root / "disabled")
    finally:
        shutil.rmtree(root, ignore_errors=True)
    print("check-tick-probe: OK")
    return 0


if __name__ == "__main__":
    sys.exit(main())
