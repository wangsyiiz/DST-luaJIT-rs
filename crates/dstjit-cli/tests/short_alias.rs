//! 17：短别名与长选项的 argv 等价性。

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

const ENTRY: &str = "dontstarve_dedicated_server_nullrenderer_x64";

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "dstjit-alias-{label}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn dstjit(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dstjit"))
        .args(args)
        .env_remove("STEAM_API_KEY")
        .output()
        .expect("run dstjit")
}

fn assert_equivalent(short: &[&str], long: &[&str]) {
    let short_out = dstjit(short);
    let long_out = dstjit(long);
    assert_eq!(
        short_out.status.code(),
        long_out.status.code(),
        "short={short:?} long={long:?}\nshort stderr={}\nlong stderr={}",
        String::from_utf8_lossy(&short_out.stderr),
        String::from_utf8_lossy(&long_out.stderr)
    );
    assert_eq!(
        short_out.stdout,
        long_out.stdout,
        "short={short:?} long={long:?}\nshort stdout={}\nlong stdout={}",
        String::from_utf8_lossy(&short_out.stdout),
        String::from_utf8_lossy(&long_out.stdout)
    );
}

fn server(temp: &TempDir) -> PathBuf {
    let server = temp.0.join("server");
    fs::create_dir_all(&server).unwrap();
    server
}

fn cluster_fixture(server: &Path) {
    let cluster = server.join("DoNotStarveTogether/C");
    fs::create_dir_all(&cluster).unwrap();
    fs::write(cluster.join("cluster.ini"), "[SHARD]\n").unwrap();
    for (name, master) in [("Master", true), ("Caves", false), ("CustomWorld", false)] {
        let dir = cluster.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("server.ini"),
            format!(
                "[SHARD]\nis_master = {}\n",
                if master { "true" } else { "false" }
            ),
        )
        .unwrap();
    }
}

fn fake_entry(server: &Path, script: &str) {
    let bin64 = server.join("bin64");
    fs::create_dir_all(&bin64).unwrap();
    let path = bin64.join(ENTRY);
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn cached_mod(server: &Path) {
    let dir = server.join("steamapps/workshop/content/322330/123456");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("modinfo.lua"), "name = \"Alias Mod\"\n").unwrap();
}

#[test]
fn every_subcommand_alias_matches_long_form() {
    let temp = TempDir::new("matrix");
    let s = server(&temp);
    let s_str = s.to_str().unwrap();
    let out = temp.0.join("out.tmp");
    let out_str = out.to_str().unwrap();
    let report = temp.0.join("report.tmp");
    let report_str = report.to_str().unwrap();
    let missing = temp.0.join("missing");
    let missing_str = missing.to_str().unwrap();
    let sentinel = temp.0.join("nosentinel");
    let sentinel_str = sentinel.to_str().unwrap();
    let clean = temp.0.join("clean");
    fs::create_dir_all(&clean).unwrap();
    let clean_str = clean.to_str().unwrap();

    // 失败路径大多 stdout 为空，仍能校验退出码；成功路径选幂等命令。
    let cases: Vec<(Vec<&str>, Vec<&str>)> = vec![
        (
            vec![
                "sign",
                "-b",
                missing_str,
                "-o",
                out_str,
                "-c",
                missing_str,
                "-j",
                missing_str,
                "-s",
                missing_str,
                "-t",
                "-r",
                report_str,
            ],
            vec![
                "sign",
                "--bin",
                missing_str,
                "--out",
                out_str,
                "--clues",
                missing_str,
                "--ref-json",
                missing_str,
                "--ref-so",
                missing_str,
                "--strict",
                "--report",
                report_str,
            ],
        ),
        (
            vec!["verify", "-d", missing_str, "-b", missing_str],
            vec!["verify", "--db", missing_str, "--bin", missing_str],
        ),
        (
            vec!["check", "-b", missing_str, "-d", missing_str],
            vec!["check", "--bin", missing_str, "--db", missing_str],
        ),
        (
            vec![
                "engine",
                "-b",
                missing_str,
                "-j",
                missing_str,
                "-s",
                missing_str,
                "-c",
                missing_str,
                "-o",
                out_str,
            ],
            vec![
                "engine",
                "--bin",
                missing_str,
                "--ref-json",
                missing_str,
                "--ref-so",
                missing_str,
                "--clues",
                missing_str,
                "--out",
                out_str,
            ],
        ),
        (
            vec!["exports", "-b", missing_str],
            vec!["exports", "--bin", missing_str],
        ),
        (
            vec!["reset-sentinel", "-d", sentinel_str, "-c", missing_str],
            vec![
                "reset-sentinel",
                "--dir",
                sentinel_str,
                "--config",
                missing_str,
            ],
        ),
        (
            vec!["plan", "-d", missing_str, "-b", "0"],
            vec!["plan", "--db", missing_str, "--base", "0"],
        ),
        (
            vec![
                "steam",
                "install",
                "-d",
                s_str,
                "-a",
                "343050",
                "-b",
                "public",
                "-v",
                "-s",
                missing_str,
                "-u",
                "anonymous",
                "-y",
            ],
            vec![
                "steam",
                "install",
                "--dir",
                s_str,
                "--app",
                "343050",
                "--branch",
                "public",
                "--validate",
                "--steamcmd",
                missing_str,
                "--user",
                "anonymous",
                "--yes",
            ],
        ),
        (
            vec!["install", "-d", s_str, "-f", missing_str, "-v", "jit", "-y"],
            vec![
                "install",
                "--dir",
                s_str,
                "--from",
                missing_str,
                "--vm",
                "jit",
                "--yes",
            ],
        ),
        (
            vec!["uninstall", "-d", clean_str],
            vec!["uninstall", "--dir", clean_str],
        ),
        (
            vec!["status", "-d", s_str, "-j"],
            vec!["status", "--dir", s_str, "--json"],
        ),
        (
            vec!["doctor", "-d", "/nonexistent", "-s", missing_str],
            vec!["doctor", "--dir", "/nonexistent", "--steamcmd", missing_str],
        ),
        (
            vec!["run", "-d", s_str, "-v", "jit", "-s", "all", "-k", "-n"],
            vec![
                "run",
                "--dir",
                s_str,
                "--vm",
                "jit",
                "--shard",
                "all",
                "--skip-sign",
                "--no-console",
            ],
        ),
        (
            vec![
                "cmd", "hi", "-d", s_str, "-c", "C", "-s", "master", "-w", "-t", "100ms", "-r",
                "-j",
            ],
            vec![
                "cmd",
                "hi",
                "--dir",
                s_str,
                "--cluster",
                "C",
                "--shard",
                "master",
                "--wait",
                "--timeout",
                "100ms",
                "--strict",
                "--json",
            ],
        ),
    ];
    for (short, long) in cases {
        assert_equivalent(&short, &long);
    }
}

#[test]
fn mod_aliases_match_long_form() {
    let temp = TempDir::new("mod");
    let s = server(&temp);
    cluster_fixture(&s);
    cached_mod(&s);
    let s_str = s.to_str().unwrap();
    let missing = temp.0.join("missing");
    let missing_str = missing.to_str().unwrap();

    assert_equivalent(
        &[
            "mod",
            "add",
            "123456",
            "-d",
            s_str,
            "-c",
            "C",
            "-e",
            "-s",
            "Caves",
            "-t",
            missing_str,
        ],
        &[
            "mod",
            "add",
            "123456",
            "--dir",
            s_str,
            "--cluster",
            "C",
            "--enable",
            "--shard",
            "Caves",
            "--steamcmd",
            missing_str,
        ],
    );
    assert_equivalent(
        &["mod", "list", "-d", s_str, "-c", "C", "-j"],
        &["mod", "list", "--dir", s_str, "--cluster", "C", "--json"],
    );
    assert_equivalent(
        &[
            "mod", "remove", "999999", "-d", s_str, "-p", "-s", "all", "-j",
        ],
        &[
            "mod",
            "remove",
            "999999",
            "--dir",
            s_str,
            "--purge-overrides",
            "--shard",
            "all",
            "--json",
        ],
    );
    assert_equivalent(
        &["mod", "search", "alias", "-l", "-a", "unused", "-j"],
        &[
            "mod",
            "search",
            "alias",
            "--local-only",
            "--api-key",
            "unused",
            "--json",
        ],
    );
}

#[test]
fn equals_form_and_unknown_and_double_dash() {
    let temp = TempDir::new("forms");
    let s = server(&temp);
    cluster_fixture(&s);
    fake_entry(
        &s,
        "#!/bin/sh\necho \"ARGS:$*\"\necho \"VM:$DSTJIT_LUA_VM\"\nexit 0\n",
    );
    let eq = format!("-d={}", s.display());
    let long_eq = format!("--dir={}", s.display());
    assert_equivalent(&["uninstall", &eq], &["uninstall", &long_eq]);

    let out = dstjit(&["status", "-d", s.to_str().unwrap(), "-z"]);
    assert_eq!(
        out.status.code(),
        Some(2),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("-z"),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );

    let out = dstjit(&[
        "run",
        "-d",
        s.to_str().unwrap(),
        "-v",
        "jit",
        "-k",
        "-n",
        "--",
        "-s",
        "foo",
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("ARGS:-shard Master -conf_dir"), "text={text}");
    assert!(text.contains("-s foo"), "text={text}");
    assert!(!text.contains("--shard foo"), "text={text}");
}
