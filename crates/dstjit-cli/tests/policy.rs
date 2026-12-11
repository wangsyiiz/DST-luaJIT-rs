//! 15c 订正：steamcmd 探测顺序。

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

const REAL_FALLBACK: &str = "/home/jerry/source/steamcmd/steamcmd.sh";

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "dstjit-cli15c-{label}-{}-{stamp}",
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

fn stub(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn doctor(server: &Path, steamcmd_env: Option<&Path>, path_env: &str) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_dstjit"));
    cmd.arg("doctor")
        .arg("--dir")
        .arg(server)
        .env("PATH", path_env);
    match steamcmd_env {
        Some(path) => {
            cmd.env("DSTJIT_STEAMCMD", path);
        }
        None => {
            cmd.env_remove("DSTJIT_STEAMCMD");
        }
    }
    cmd.output().expect("run doctor")
}

fn steamcmd_line(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find(|line| line.starts_with("steamcmd"))
        .unwrap_or("")
        .to_string()
}

#[test]
fn env_beats_path() {
    let temp = TempDir::new("env");
    let server = temp.0.join("server");
    fs::create_dir_all(&server).unwrap();
    let env_stub = temp.0.join("env-steamcmd");
    stub(&env_stub);
    let path_stub = temp.0.join("path/steamcmd");
    stub(&path_stub);

    let out = doctor(
        &server,
        Some(&env_stub),
        temp.0.join("path").to_str().unwrap(),
    );
    let line = steamcmd_line(&out);
    assert!(line.contains("PASS"), "line={line}");
    assert!(line.contains("env-steamcmd"), "line={line}");
}

#[test]
fn path_beats_known_fallback() {
    let temp = TempDir::new("path");
    let server = temp.0.join("server");
    fs::create_dir_all(&server).unwrap();
    let path_stub = temp.0.join("path/steamcmd");
    stub(&path_stub);

    let out = doctor(&server, None, temp.0.join("path").to_str().unwrap());
    let line = steamcmd_line(&out);
    assert!(line.contains("PASS"), "line={line}");
    assert!(line.contains("path/steamcmd"), "line={line}");
}

#[test]
fn known_fallback_used_when_path_is_empty() {
    if !Path::new(REAL_FALLBACK).is_file() {
        return;
    }
    let temp = TempDir::new("fallback");
    let server = temp.0.join("server");
    fs::create_dir_all(&server).unwrap();
    let out = doctor(&server, None, "/nonexistent");
    let line = steamcmd_line(&out);
    assert!(line.contains("PASS"), "line={line}");
    assert!(line.contains(REAL_FALLBACK), "line={line}");
}
