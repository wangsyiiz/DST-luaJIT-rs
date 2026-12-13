//! serve 侧通过 `dstjit mod info --json` 子进程读取 mod 元数据。
//!
//! serve 不直接解析 `modinfo.lua`；`mod info` 用沙箱执行脚本后返回 name /
//! configuration_options / locale。这里只做 JSON 包装与 locale 解析。

use std::path::Path;
use std::process::Command;

use serde_json::Value;

use crate::cluster::Cluster;
use crate::serve::error::ApiError;
use crate::serve::ini::IniDoc;
use crate::serve::mods::dstjit_bin;
use crate::serve::state::AppState;

#[derive(Debug, Clone)]
pub(crate) struct ModMetadata {
    pub ok: bool,
    pub name: String,
    pub configuration_options: Value,
    pub error: Option<String>,
}

pub(crate) fn query(install_dir: &Path, id: &str, locale: &str) -> Result<ModMetadata, ApiError> {
    let bin = dstjit_bin();
    let output = Command::new(&bin)
        .arg("mod")
        .arg("info")
        .arg(id)
        .arg("--dir")
        .arg(install_dir)
        .arg("--json")
        .arg("--locale")
        .arg(locale)
        .output()
        .map_err(|error| {
            ApiError::internal(format!(
                "无法启动 dstjit mod info（{}）: {error}",
                bin.display()
            ))
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ApiError::internal(format!(
            "dstjit mod info 退出码 {:?}: {}",
            output.status.code(),
            stderr_tail(&stderr)
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let value: Value = serde_json::from_slice(&output.stdout).map_err(|error| {
        ApiError::internal(format!(
            "dstjit mod info --json 输出无法解析: {error}: {}",
            stderr_tail(&stdout)
        ))
    })?;
    let ok = value.get("ok").and_then(Value::as_bool).unwrap_or(false);
    Ok(ModMetadata {
        ok,
        name: value
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        configuration_options: value
            .get("configuration_options")
            .cloned()
            .unwrap_or(Value::Null),
        error: value
            .get("error")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

pub(crate) fn locale_for_state(state: &AppState, cluster: Option<&Cluster>) -> String {
    if let Some(cluster) = cluster {
        return locale_from_cluster_dir(Some(&cluster.root));
    }
    state
        .resolve_cluster(None)
        .ok()
        .map(|cluster| locale_from_cluster_dir(Some(&cluster.root)))
        .unwrap_or_else(|| "en".to_string())
}

pub(crate) fn locale_from_cluster_dir(cluster_dir: Option<&Path>) -> String {
    let Some(dir) = cluster_dir else {
        return "en".to_string();
    };
    let Ok(text) = std::fs::read_to_string(dir.join("cluster.ini")) else {
        return "en".to_string();
    };
    IniDoc::parse(&text)
        .raw("NETWORK", "cluster_language")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "en".to_string())
}

fn stderr_tail(text: &str) -> String {
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    lines
        .iter()
        .rev()
        .take(5)
        .rev()
        .copied()
        .collect::<Vec<_>>()
        .join(" | ")
}
