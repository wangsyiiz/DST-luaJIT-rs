//! 把版本与 git commit 编进 dstjit：
//!   DSTJIT_VERSION      默认 CARGO_PKG_VERSION
//!   DSTJIT_GIT_COMMIT   默认 `git rev-parse --short=12 HEAD`（失败时为 unknown）

use std::process::Command;

fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn git_commit() -> String {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".to_string());
    let output = Command::new("git")
        .arg("-C")
        .arg(&manifest_dir)
        .args(["rev-parse", "--short=12", "HEAD"])
        .output();
    match output {
        Ok(output) if output.status.success() => {
            let commit = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if commit.is_empty() {
                "unknown".to_string()
            } else {
                commit
            }
        }
        _ => "unknown".to_string(),
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=DSTJIT_VERSION");
    println!("cargo:rerun-if-env-changed=DSTJIT_GIT_COMMIT");

    let version = non_empty_env("DSTJIT_VERSION")
        .or_else(|| non_empty_env("CARGO_PKG_VERSION"))
        .unwrap_or_else(|| "0.0.0".to_string());
    let commit = non_empty_env("DSTJIT_GIT_COMMIT").unwrap_or_else(git_commit);

    println!("cargo:rustc-env=DSTJIT_VERSION={version}");
    println!("cargo:rustc-env=DSTJIT_GIT_COMMIT={commit}");
    println!("cargo:rustc-env=DSTJIT_VERSION_DISPLAY={version} ({commit})");
}
