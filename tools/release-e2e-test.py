#!/usr/bin/env python3
"""Local end-to-end verification for package-release.sh, install cache/download,
and dstjit update / update --jit using a local mock GitHub release server.

Prerequisites:
  cargo build --release --workspace
  artifacts/liblua51ref-gcc9.so, artifacts/libluajit-p1a-p4-p6a.so,
  artifacts/signatures_server.json, target/release/libdstjit_host.so,
  target/release/libdstjit_shim.so

The script builds two debug dstjit binaries with different DSTJIT_VERSION
values (old/new) to exercise a real self-update.
"""

import hashlib
import json
import os
import shutil
import stat
import subprocess
import sys
import tempfile
import threading
import zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
REPO = "wangsyiiz/DST-luaJIT-rs"
ENTRY = "dontstarve_dedicated_server_nullrenderer_x64"
JIT_ZIP = "dstjit-jit-linux-x64.zip"
CLI_ZIP = "dstjit-cli-linux-x64.zip"
NEW_COMMIT = "bbbbbbbbbbbb"


def run(cmd, env=None, cwd=None, check=True):
    proc = subprocess.run(
        [str(part) for part in cmd],
        env=env,
        cwd=str(cwd) if cwd else None,
        capture_output=True,
        text=True,
    )
    if check and proc.returncode != 0:
        raise RuntimeError(
            f"command failed ({proc.returncode}): {' '.join(map(str, cmd))}\n"
            f"stdout:\n{proc.stdout}\nstderr:\n{proc.stderr}"
        )
    return proc


def sha256_bytes(data):
    return hashlib.sha256(data).hexdigest()


def sha256_file(path):
    return sha256_bytes(Path(path).read_bytes())


def parse_version(binary):
    out = run([binary, "--version"]).stdout.strip()
    parts = out.split()
    if len(parts) < 2:
        raise RuntimeError(f"unexpected --version output: {out!r}")
    return parts[1], out


class MockState:
    def __init__(self, base, tag, dist):
        self.base = base
        self.tag = tag
        self.dist = dist
        self.requests = []
        self.unauthorized = False
        self.bad_sha = False


class Handler(BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        return

    def send_body(self, status, body):
        self.send_response(status)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        state = self.server.state
        state.requests.append(
            {
                "path": self.path,
                "authorization": self.headers.get("Authorization"),
            }
        )
        if self.path.startswith("/repos/") and state.unauthorized:
            self.send_body(401, b'{"message":"Requires authentication"}')
            return
        if self.path == f"/repos/{REPO}/releases/latest" or self.path == (
            f"/repos/{REPO}/releases/tags/{state.tag}"
        ):
            assets = [
                {
                    "name": name,
                    "browser_download_url": f"{state.base}/assets/{name}",
                }
                for name in (JIT_ZIP, CLI_ZIP, "SHA256SUMS")
            ]
            body = json.dumps({"tag_name": state.tag, "assets": assets}).encode()
            self.send_body(200, body)
            return
        if self.path == "/assets/SHA256SUMS":
            if state.bad_sha:
                body = (
                    f"{'0' * 64}  {JIT_ZIP}\n"
                    f"{'0' * 64}  {CLI_ZIP}\n"
                ).encode()
            else:
                body = (state.dist / "SHA256SUMS").read_bytes()
            self.send_body(200, body)
            return
        if self.path.startswith("/assets/"):
            name = self.path[len("/assets/") :]
            path = state.dist / name
            if path.is_file():
                self.send_body(200, path.read_bytes())
            else:
                self.send_body(404, b'{"message":"Not Found"}')
            return
        self.send_body(404, b'{"message":"Not Found"}')


def start_server(tag, dist):
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    base = f"http://127.0.0.1:{server.server_address[1]}"
    server.state = MockState(base, tag, dist)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    return server


def make_server_fixture(root):
    server = root / "server"
    bin64 = server / "bin64"
    bin64.mkdir(parents=True, exist_ok=True)
    entry = bin64 / ENTRY
    entry.write_bytes(b"ORIGINAL-SERVER-BINARY\x00\x01\x02")
    entry.chmod(0o755)
    return server


def command_env(base, home, token=None):
    env = os.environ.copy()
    for key in ("GITHUB_TOKEN", "GH_TOKEN", "DSTJIT_GITHUB_TOKEN", "DSTJIT_DIR", "DSTJIT_REF_SO"):
        env.pop(key, None)
    env["DSTJIT_GITHUB_API_BASE"] = base
    env["DSTJIT_HOME"] = str(home)
    if token:
        env["GITHUB_TOKEN"] = token
    return env


def main():
    required = [
        ROOT / "target/release/libdstjit_host.so",
        ROOT / "target/release/libdstjit_shim.so",
        ROOT / "artifacts/liblua51ref-gcc9.so",
        ROOT / "artifacts/libluajit-p1a-p4-p6a.so",
        ROOT / "artifacts/signatures_server.json",
    ]
    missing = [str(path) for path in required if not Path(path).is_file()]
    if missing:
        print("missing prerequisites:\n  " + "\n  ".join(missing), file=sys.stderr)
        return 2

    readings = {}
    with tempfile.TemporaryDirectory(prefix="dstjit-release-e2e-") as tmp:
        work = Path(tmp)
        # Build old (default) and new (injected version) debug CLIs.
        run(["cargo", "build", "-p", "dstjit-cli", "--bin", "dstjit", "--offline"], cwd=ROOT)
        old_bin = work / "old-dstjit"
        shutil.copy2(ROOT / "target/debug/dstjit", old_bin)
        old_bin.chmod(0o755)
        old_version, old_version_line = parse_version(old_bin)
        new_version = "0.9.9" if old_version != "0.9.9" else "0.8.8"
        env_new = os.environ.copy()
        env_new["DSTJIT_VERSION"] = new_version
        env_new["DSTJIT_GIT_COMMIT"] = NEW_COMMIT
        run(
            ["cargo", "build", "-p", "dstjit-cli", "--bin", "dstjit", "--offline"],
            env=env_new,
            cwd=ROOT,
        )
        new_bin = work / "new-dstjit"
        shutil.copy2(ROOT / "target/debug/dstjit", new_bin)
        new_bin.chmod(0o755)
        new_ver_check, new_version_line = parse_version(new_bin)
        assert new_ver_check == new_version, new_version_line
        # Restore the default debug build.
        run(["cargo", "build", "-p", "dstjit-cli", "--bin", "dstjit", "--offline"], cwd=ROOT)
        readings["versions"] = {
            "old": old_version_line,
            "new": new_version_line,
        }

        dist = work / "dist-release"
        pkg_env = os.environ.copy()
        pkg_env.update(
            {
                "DSTJIT_CLI_BIN": str(new_bin),
                "DSTJIT_HOST_SO": str(ROOT / "target/release/libdstjit_host.so"),
                "DSTJIT_SHIM_SO": str(ROOT / "target/release/libdstjit_shim.so"),
                "DSTJIT_LUAJIT_SO": str(ROOT / "artifacts/libluajit-p1a-p4-p6a.so"),
                "DSTJIT_REF_SO": str(ROOT / "artifacts/liblua51ref-gcc9.so"),
                "DSTJIT_SIGNATURES": str(ROOT / "artifacts/signatures_server.json"),
                "DSTJIT_VERSION": new_version,
                "DSTJIT_GIT_COMMIT": NEW_COMMIT,
                "DSTJIT_OUT_DIR": str(dist),
            }
        )
        pkg = run(["bash", "tools/package-release.sh"], env=pkg_env, cwd=ROOT)
        readings["package_release"] = pkg.stdout.strip().splitlines()

        # Verify SHA256SUMS and zip contents/permissions.
        sums_ok = run(["sha256sum", "-c", "SHA256SUMS"], cwd=dist)
        sums = {}
        for line in (dist / "SHA256SUMS").read_text().splitlines():
            digest, name = line.split()
            sums[name] = digest
            assert sha256_file(dist / name) == digest, name
        with zipfile.ZipFile(dist / JIT_ZIP) as archive:
            jit_names = archive.namelist()
            assert set(jit_names) == {
                "libInjector.so",
                "libdstjit_host.so",
                "libluajit-p1a-p4-p6a.so",
                "liblua51ref-gcc9.so",
                "signatures_server.json",
                "VERSION",
            }, jit_names
            jit_members = {name: archive.read(name) for name in jit_names}
        with zipfile.ZipFile(dist / CLI_ZIP) as archive:
            cli_names = archive.namelist()
            assert set(cli_names) == {"dstjit", "VERSION"}, cli_names
            cli_info = archive.getinfo("dstjit")
            cli_mode = (cli_info.external_attr >> 16) & 0o777
            assert cli_mode & 0o111, oct(cli_mode)
        readings["zip"] = {
            "sha256": sums,
            "jit_entries": jit_names,
            "cli_entries": cli_names,
            "cli_dstjit_mode": oct(cli_mode),
            "sha256sum_check": sums_ok.stdout.strip(),
            "version_file": jit_members["VERSION"].decode().strip(),
        }

        # Missing build artifacts must fail with an explicit list.
        missing_env = pkg_env.copy()
        missing_env["DSTJIT_CLI_BIN"] = str(work / "missing-dstjit")
        missing_proc = run(["bash", "tools/package-release.sh"], env=missing_env, cwd=ROOT, check=False)
        assert missing_proc.returncode != 0
        assert "missing-dstjit" in missing_proc.stderr
        readings["package_missing_error"] = missing_proc.stderr.strip().splitlines()[:3]

        server_http = start_server(f"v{new_version}", dist)
        state = server_http.state
        base = state.base
        try:
            home = work / "home"
            server = make_server_fixture(work)
            env_base = command_env(base, home)

            # 1) install, cache hit, --refresh, --from, bad sha, 401.
            inst = run([old_bin, "install", "--dir", server], env=env_base)
            assert "source=downloaded" in inst.stdout, inst.stdout
            assert (home / JIT_ZIP).is_file()
            assert stat.S_IMODE(home.stat().st_mode) == 0o700, oct(home.stat().st_mode)
            lib = server / "bin64/lib64/dstjit"
            for name in (
                "libInjector.so",
                "libdstjit_host.so",
                "libluajit-p1a-p4-p6a.so",
                "liblua51ref-gcc9.so",
                "signatures_server.json",
            ):
                assert (lib / name).is_file(), f"missing installed {name}"
            assert (home / "liblua51ref-gcc9.so").is_file()
            assert all(request["authorization"] is None for request in state.requests)
            readings["install_download"] = {
                "requests": len(state.requests),
                "source": "downloaded",
                "cache_mode": oct(stat.S_IMODE(home.stat().st_mode)),
                "artifacts": sorted(path.name for path in lib.iterdir()),
            }

            run([old_bin, "uninstall", "--dir", server], env=env_base)
            before = len(state.requests)
            cached = run([old_bin, "install", "--dir", server], env=env_base)
            assert "source=cache" in cached.stdout, cached.stdout
            assert len(state.requests) == before, "cache install hit network"
            readings["install_cache"] = {
                "new_requests": len(state.requests) - before,
                "source": "cache",
            }

            run([old_bin, "uninstall", "--dir", server], env=env_base)
            before = len(state.requests)
            refreshed = run([old_bin, "install", "--dir", server, "--refresh"], env=env_base)
            assert "source=downloaded" in refreshed.stdout, refreshed.stdout
            assert len(state.requests) > before
            readings["install_refresh"] = {
                "new_requests": len(state.requests) - before,
                "source": "downloaded",
            }

            local_release = work / "release-v1"
            local_release.mkdir()
            with zipfile.ZipFile(dist / JIT_ZIP) as archive:
                archive.extractall(local_release)
            run([old_bin, "uninstall", "--dir", server], env=env_base)
            before = len(state.requests)
            local_inst = run(
                [old_bin, "install", "--dir", server, "--from", local_release],
                env=env_base,
            )
            assert "source=local" in local_inst.stdout
            assert len(state.requests) == before
            readings["install_from_local"] = {"new_requests": 0, "source": "local"}

            # bad sha -> no cache
            state.bad_sha = True
            bad_home = work / "bad-home"
            bad_server = make_server_fixture(work / "bad")
            bad = run(
                [old_bin, "install", "--dir", bad_server],
                env=command_env(base, bad_home),
                check=False,
            )
            state.bad_sha = False
            assert bad.returncode != 0 and "sha256" in bad.stderr, bad.stderr
            assert not (bad_home / JIT_ZIP).exists()
            readings["install_bad_sha"] = {
                "exit": bad.returncode,
                "stderr_has_sha256": "sha256" in bad.stderr,
                "cache_created": (bad_home / JIT_ZIP).exists(),
            }

            # 401 without token
            state.unauthorized = True
            unauth_home = work / "unauth-home"
            unauth = run(
                [old_bin, "install", "--dir", make_server_fixture(work / "unauth")],
                env=command_env(base, unauth_home),
                check=False,
            )
            state.unauthorized = False
            assert unauth.returncode != 0
            assert "401" in unauth.stderr and "token" in unauth.stderr, unauth.stderr
            readings["install_401"] = {
                "exit": unauth.returncode,
                "stderr": unauth.stderr.strip(),
            }

            # Copy old binary to a test location and run update.
            run([old_bin, "uninstall", "--dir", server], env=env_base)
            run([old_bin, "install", "--dir", server], env=env_base)
            copy_dir = work / "bin"
            copy_dir.mkdir()
            copy_bin = copy_dir / "dstjit"
            shutil.copy2(old_bin, copy_bin)
            copy_bin.chmod(0o755)

            before = len(state.requests)
            check = run([copy_bin, "update", "--check", "--json"], env=env_base)
            check_json = json.loads(check.stdout)
            assert check_json["current"] == old_version, check_json
            assert check_json["latest"] == new_version, check_json
            assert check_json["update_available"] is True, check_json
            asset_reqs = [
                r for r in state.requests[before:] if r["path"].startswith("/assets/")
            ]
            assert not asset_reqs, asset_reqs

            before = len(state.requests)
            updated = run([copy_bin, "update", "--json"], env=command_env(base, home, "e2e-token"))
            update_json = json.loads(updated.stdout)
            assert update_json["updated"] is True, update_json
            assert update_json["current"] == old_version, update_json
            assert update_json["latest"] == new_version, update_json
            assert Path(update_json["path"]) == copy_bin
            auth_reqs = state.requests[before:]
            assert auth_reqs and all(
                r["authorization"] == "Bearer e2e-token" for r in auth_reqs
            ), auth_reqs
            assert any(r["path"] == f"/assets/{CLI_ZIP}" for r in auth_reqs)
            new_copy_ver, new_copy_line = parse_version(copy_bin)
            assert new_copy_ver == new_version, new_copy_line
            assert NEW_COMMIT in new_copy_line
            mode = stat.S_IMODE(copy_bin.stat().st_mode)
            assert mode == 0o755, oct(mode)
            readings["update_cli"] = {
                "check": check_json,
                "update": update_json,
                "version_after": new_copy_line,
                "mode_after": oct(mode),
                "auth_header_ok": True,
            }

            before = len(state.requests)
            again = run([copy_bin, "update", "--json"], env=env_base)
            again_json = json.loads(again.stdout)
            assert again_json["updated"] is False, again_json
            assert not [
                r for r in state.requests[before:] if r["path"].startswith("/assets/")
            ]
            readings["update_up_to_date"] = again_json

            # update --jit: fresh home (no cache), server has old libs -> downloads jit zip.
            home_jit = work / "home-jit"
            server_jit = make_server_fixture(work / "jit")
            run(
                [
                    copy_bin,
                    "install",
                    "--dir",
                    server_jit,
                    "--from",
                    local_release,
                ],
                env=command_env(base, home_jit),
            )
            lib_jit = server_jit / "bin64/lib64/dstjit"
            (lib_jit / "libInjector.so").write_bytes(b"old-injector")
            before_hash = sha256_file(lib_jit / "libInjector.so")
            before = len(state.requests)
            jit_update = run(
                [copy_bin, "update", "--jit", "--dir", server_jit, "--json"],
                env=command_env(base, home_jit, "jit-token"),
            )
            jit_json = json.loads(jit_update.stdout)
            assert jit_json["updated"] is False, jit_json
            assert jit_json["jit"]["updated"] is True, jit_json
            assert jit_json["jit"]["installed"] is True, jit_json
            assert jit_json["jit"]["version"] == new_version, jit_json
            assert Path(jit_json["jit"]["dir"]) == server_jit
            assert (home_jit / JIT_ZIP).is_file()
            after_bytes = (lib_jit / "libInjector.so").read_bytes()
            assert after_bytes == jit_members["libInjector.so"]
            assert sha256_file(lib_jit / "libInjector.so") != before_hash
            jit_reqs = state.requests[before:]
            assert any(r["path"] == f"/assets/{JIT_ZIP}" for r in jit_reqs), jit_reqs
            assert all(
                r["authorization"] == "Bearer jit-token" for r in jit_reqs
            ), jit_reqs
            jit_check = run(
                [copy_bin, "update", "--check", "--jit", "--json"],
                env=command_env(base, home_jit),
            )
            jit_check_json = json.loads(jit_check.stdout)
            assert jit_check_json["jit"]["cached"] is True, jit_check_json
            assert jit_check_json["jit"]["differs"] is False, jit_check_json
            assert jit_check_json["jit"]["version"] == new_version, jit_check_json
            readings["update_jit"] = {
                "update": jit_json,
                "check": jit_check_json,
                "libInjector_hash_changed": before_hash != sha256_file(lib_jit / "libInjector.so"),
                "new_requests": len(jit_reqs),
            }

            # mod info resolves liblua51ref from server lib and ~/.dstjit without repo artifacts.
            repo_ref = ROOT / "artifacts/liblua51ref-gcc9.so"
            backup_ref = work / "liblua51ref-gcc9.so.bak"
            other_dir = work / "other-server"
            (other_dir / "mods/1001").mkdir(parents=True, exist_ok=True)
            (other_dir / "mods/1001/modinfo.lua").write_text(
                'name = "E2E Mod"\napi_version = 10\ndst_compatible = true\n'
            )
            (server / "mods/1001").mkdir(parents=True, exist_ok=True)
            (server / "mods/1001/modinfo.lua").write_text(
                'name = "E2E Mod"\napi_version = 10\ndst_compatible = true\n'
            )
            shutil.move(str(repo_ref), str(backup_ref))
            try:
                # Remove home copy: must resolve server lib.
                home_ref = home / "liblua51ref-gcc9.so"
                saved_home_ref = work / "home-liblua51ref-gcc9.so"
                if home_ref.exists():
                    shutil.move(str(home_ref), str(saved_home_ref))
                mod_env = command_env(base, home)
                mod_proc = run(
                    [copy_bin, "mod", "info", "1001", "--dir", server, "--json"],
                    env=mod_env,
                    cwd=work,
                )
                mod_json = json.loads(mod_proc.stdout)
                assert mod_json["ok"] is True and mod_json["name"] == "E2E Mod", mod_json
                # Restore home copy, remove server lib: must resolve ~/.dstjit.
                shutil.move(str(saved_home_ref), str(home_ref))
                (lib / "liblua51ref-gcc9.so").unlink()
                mod_home = run(
                    [copy_bin, "mod", "info", "1001", "--dir", other_dir, "--json"],
                    env=mod_env,
                    cwd=work,
                )
                mod_home_json = json.loads(mod_home.stdout)
                assert mod_home_json["ok"] is True, mod_home_json
                readings["lua51ref_resolution"] = {
                    "server_lib": mod_json["ok"],
                    "home_cache": mod_home_json["ok"],
                }
            finally:
                shutil.move(str(backup_ref), str(repo_ref))

        finally:
            server_http.shutdown()
            server_http.server_close()

    print(json.dumps(readings, indent=2, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    sys.exit(main())
