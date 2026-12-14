//! `dstjit mod check-updates`：对比本地 `appworkshop_322330.acf` 与 Steam 最新版本。
//!
//! 本地版本来源：`<dir>/ugc_mods/<cluster>/<shard>/appworkshop_322330.acf` 与
//! `<dir>/steamapps/workshop/appworkshop_322330.acf`；同一个 mod 取 `timeupdated`
//! 最新的一条，并列时取文件 mtime 更新的一份（再并列优先 cluster acf）。
//! 远端通过 Steam `ISteamRemoteStorage/GetPublishedFileDetails/v1/` 查询，无需 API key。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::acf;
use crate::cluster;
use crate::log::CliLog;
use crate::util::{CliError, ServerPaths, default_dir, home_klei_base};

const STEAM_DETAILS_URL: &str =
    "https://api.steampowered.com/ISteamRemoteStorage/GetPublishedFileDetails/v1/";
const STEAM_BATCH: usize = 100;
const DEFAULT_TIMEOUT_MS: u64 = 5_000;

pub struct CheckUpdatesOptions {
    pub dir: Option<PathBuf>,
    pub cluster: Option<String>,
    pub json: bool,
}

#[derive(Clone, Debug)]
struct ClusterTarget {
    name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LocalVersion {
    manifest: Option<String>,
    timeupdated: Option<u64>,
    from_cluster: bool,
    /// 文件 mtime（纳秒）；只在 timeupdated 等并列时用于打破平局。
    mtime: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RemoteDetail {
    id: String,
    hcontent_file: Option<String>,
    time_updated: Option<u64>,
}

pub fn run(opts: CheckUpdatesOptions) -> Result<(), CliError> {
    let dir = default_dir(opts.dir);
    if !dir.is_dir() {
        return Err(CliError::install(format!(
            "服务器目录不存在: {}",
            dir.display()
        )));
    }
    let log = open_log(&dir)?;
    let target = resolve_cluster_target(&dir, opts.cluster.as_deref())?;
    let local = load_local_versions(&dir, target.as_ref())?;
    let ids: Vec<String> = local.keys().cloned().collect();
    let remote = if ids.is_empty() {
        BTreeMap::new()
    } else {
        fetch_remote_details(&ids)?
    };

    let mut records = Vec::new();
    for (id, local_version) in &local {
        let Some(remote_detail) = remote.get(id) else {
            continue;
        };
        records.push(json!({
            "id": id,
            "installed_manifest": local_version.manifest,
            "latest_manifest": remote_detail.hcontent_file,
            "latest_time_updated": remote_detail.time_updated,
            "update_available": update_available(local_version, remote_detail),
        }));
    }
    let checked_at = unix_now_secs();
    let updates = records
        .iter()
        .filter(|record| record.get("update_available") == Some(&json!(true)))
        .count();

    if opts.json {
        println!(
            "{}",
            json!({
                "mods": records,
                "checked_at": checked_at,
            })
        );
    } else {
        for record in &records {
            let id = record.get("id").and_then(Value::as_str).unwrap_or("");
            let installed = record
                .get("installed_manifest")
                .and_then(Value::as_str)
                .unwrap_or("null");
            let latest = record
                .get("latest_manifest")
                .and_then(Value::as_str)
                .unwrap_or("null");
            let latest_time = record
                .get("latest_time_updated")
                .map(Value::to_string)
                .unwrap_or_else(|| "null".to_string());
            let available = record
                .get("update_available")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            println!(
                "modid={id} update_available={available} installed_manifest={installed} latest_manifest={latest} latest_time_updated={latest_time}"
            );
        }
        println!(
            "checked_at={checked_at} mods={} updates={updates}",
            records.len()
        );
    }
    log.line(
        "INFO",
        "mod",
        "MOD_CHECK_UPDATES",
        &format!(
            "dir={} cluster={} mods={} updates={} checked_at={checked_at}",
            dir.display(),
            target.as_ref().map(|target| target.name.as_str()).unwrap_or("-"),
            records.len(),
            updates,
        ),
    );
    Ok(())
}

fn open_log(dir: &Path) -> Result<CliLog, CliError> {
    let lib = ServerPaths::new(dir).lib;
    CliLog::open(&lib)
        .map_err(|error| CliError::install(format!("无法创建日志目录 {}: {error}", lib.display())))
}

fn resolve_cluster_target(
    dir: &Path,
    explicit: Option<&str>,
) -> Result<Option<ClusterTarget>, CliError> {
    let Some(raw) = explicit else {
        return Ok(None);
    };
    match cluster::resolve(dir, Some(raw)) {
        Ok(resolved) => Ok(Some(ClusterTarget {
            name: resolved.name,
        })),
        Err(original) => {
            let name = raw.trim();
            if let Some(klei) = home_klei_base() {
                let candidate = klei.join("DoNotStarveTogether").join(name);
                if candidate.join("cluster.ini").is_file()
                    && let Ok(resolved) = cluster::resolve_root(&candidate)
                {
                    return Ok(Some(ClusterTarget {
                        name: resolved.name,
                    }));
                }
            }
            if is_single_name(name) && dir.join("ugc_mods").join(name).is_dir() {
                return Ok(Some(ClusterTarget {
                    name: name.to_string(),
                }));
            }
            Err(original)
        }
    }
}

fn is_single_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\\')
}

fn central_acf_path(dir: &Path) -> PathBuf {
    dir.join("steamapps/workshop/appworkshop_322330.acf")
}

fn cluster_acf_paths(dir: &Path, cluster_name: &str) -> Vec<PathBuf> {
    let root = dir.join("ugc_mods").join(cluster_name);
    let Ok(entries) = fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path().join("appworkshop_322330.acf"))
        .filter(|path| path.is_file())
        .collect();
    paths.sort();
    paths
}

fn all_ugc_acf_paths(dir: &Path) -> Vec<PathBuf> {
    let root = dir.join("ugc_mods");
    let Ok(clusters) = fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    for cluster_entry in clusters.flatten() {
        let Ok(shards) = fs::read_dir(cluster_entry.path()) else {
            continue;
        };
        for shard_entry in shards.flatten() {
            let path = shard_entry.path().join("appworkshop_322330.acf");
            if path.is_file() {
                paths.push(path);
            }
        }
    }
    paths.sort();
    paths
}

fn read_acf_entries(path: &Path) -> Result<Vec<(String, acf::WorkshopItem)>, CliError> {
    acf::read_workshop_items(path)
        .map_err(|error| CliError::install(format!("读取本地版本清单失败: {error}")))
}

fn file_mtime(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

fn valid_manifest(value: Option<&str>) -> Option<&str> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != "-1")
}

fn merge_local(
    map: &mut BTreeMap<String, LocalVersion>,
    id: String,
    item: acf::WorkshopItem,
    from_cluster: bool,
    mtime: u64,
) {
    let candidate = LocalVersion {
        manifest: item.manifest,
        timeupdated: item.timeupdated,
        from_cluster,
        mtime,
    };
    match map.get(&id) {
        None => {
            map.insert(id, candidate);
        }
        Some(current) => {
            let candidate_key = (
                candidate.timeupdated.unwrap_or(0),
                candidate.mtime,
                candidate.from_cluster,
                valid_manifest(candidate.manifest.as_deref()).is_some(),
            );
            let current_key = (
                current.timeupdated.unwrap_or(0),
                current.mtime,
                current.from_cluster,
                valid_manifest(current.manifest.as_deref()).is_some(),
            );
            if candidate_key > current_key {
                map.insert(id, candidate);
            }
        }
    }
}

fn load_local_versions(
    dir: &Path,
    target: Option<&ClusterTarget>,
) -> Result<BTreeMap<String, LocalVersion>, CliError> {
    let mut map = BTreeMap::new();
    if let Some(target) = target {
        let mut cluster_ids: BTreeSet<String> = BTreeSet::new();
        for path in cluster_acf_paths(dir, &target.name) {
            let mtime = file_mtime(&path);
            for (id, item) in read_acf_entries(&path)? {
                cluster_ids.insert(id.clone());
                merge_local(&mut map, id, item, true, mtime);
            }
        }
        let central = central_acf_path(dir);
        if central.is_file() {
            let mtime = file_mtime(&central);
            for (id, item) in read_acf_entries(&central)? {
                let installed_in_mods = dir.join("mods").join(&id).is_dir();
                if !cluster_ids.is_empty()
                    && !cluster_ids.contains(&id)
                    && !installed_in_mods
                {
                    continue;
                }
                merge_local(&mut map, id, item, false, mtime);
            }
        }
    } else {
        for path in all_ugc_acf_paths(dir) {
            let mtime = file_mtime(&path);
            for (id, item) in read_acf_entries(&path)? {
                merge_local(&mut map, id, item, true, mtime);
            }
        }
        let central = central_acf_path(dir);
        if central.is_file() {
            let mtime = file_mtime(&central);
            for (id, item) in read_acf_entries(&central)? {
                merge_local(&mut map, id, item, false, mtime);
            }
        }
    }
    Ok(map)
}

fn steam_details_url() -> String {
    std::env::var("DSTJIT_STEAM_DETAILS_URL")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| STEAM_DETAILS_URL.to_string())
}

fn steam_timeout() -> Duration {
    let millis = std::env::var("DSTJIT_STEAM_TIMEOUT_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(DEFAULT_TIMEOUT_MS);
    Duration::from_millis(millis)
}

fn fetch_remote_details(ids: &[String]) -> Result<BTreeMap<String, RemoteDetail>, CliError> {
    let url = steam_details_url();
    let timeout = steam_timeout();
    let timeout_arg = format!("{:.3}", timeout.as_secs_f64());
    let mut resolved = BTreeMap::new();
    for batch in ids.chunks(STEAM_BATCH) {
        let mut command = Command::new("curl");
        command
            .arg("-fsS")
            .arg("--max-time")
            .arg(&timeout_arg)
            .arg("-X")
            .arg("POST")
            .arg("--data-urlencode")
            .arg(format!("itemcount={}", batch.len()));
        for (index, id) in batch.iter().enumerate() {
            command
                .arg("--data-urlencode")
                .arg(format!("publishedfileids[{index}]={id}"));
        }
        command.arg(&url);
        let output = command.output().map_err(|error| {
            CliError::steam(format!("无法启动 curl 查询 Steam API: {error}"))
        })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let code = output.status.code().unwrap_or(-1);
            let detail = if stderr.is_empty() {
                format!("exit={code}")
            } else {
                format!("exit={code}: {stderr}")
            };
            return Err(CliError::steam(format!(
                "Steam API 请求失败（{detail}）"
            )));
        }
        for detail in parse_steam_details(&output.stdout)? {
            resolved.insert(detail.id.clone(), detail);
        }
    }
    if !ids.is_empty() && resolved.is_empty() {
        return Err(CliError::steam(
            "Steam API 未返回任何有效的 mod 详情",
        ));
    }
    Ok(resolved)
}

fn parse_steam_details(body: &[u8]) -> Result<Vec<RemoteDetail>, CliError> {
    let value: Value = serde_json::from_slice(body)
        .map_err(|error| CliError::steam(format!("Steam API 返回非法 JSON: {error}")))?;
    let details = value
        .pointer("/response/publishedfiledetails")
        .and_then(Value::as_array)
        .ok_or_else(|| CliError::steam("Steam API 响应缺少 response.publishedfiledetails"))?;
    let mut out = Vec::new();
    for item in details {
        let result = item.get("result").and_then(Value::as_u64).unwrap_or(0);
        if result != 1 {
            continue;
        }
        let id = match item.get("publishedfileid") {
            Some(Value::String(id)) => id.trim().to_string(),
            Some(Value::Number(id)) => id.to_string(),
            _ => continue,
        };
        if id.is_empty() {
            continue;
        }
        let hcontent_file = item
            .get("hcontent_file")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let time_updated = item.get("time_updated").and_then(Value::as_u64);
        out.push(RemoteDetail {
            id,
            hcontent_file,
            time_updated,
        });
    }
    Ok(out)
}

fn update_available(local: &LocalVersion, remote: &RemoteDetail) -> bool {
    let local_manifest = valid_manifest(local.manifest.as_deref());
    let remote_manifest = valid_manifest(remote.hcontent_file.as_deref());
    if let (Some(local_manifest), Some(remote_manifest)) = (local_manifest, remote_manifest) {
        return local_manifest != remote_manifest;
    }
    match (local.timeupdated, remote.time_updated) {
        (Some(local_time), Some(remote_time)) => remote_time > local_time,
        _ => false,
    }
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(manifest: Option<&str>, timeupdated: Option<u64>) -> LocalVersion {
        LocalVersion {
            manifest: manifest.map(str::to_string),
            timeupdated,
            from_cluster: true,
            mtime: 0,
        }
    }

    fn remote(id: &str, manifest: Option<&str>, time_updated: Option<u64>) -> RemoteDetail {
        RemoteDetail {
            id: id.to_string(),
            hcontent_file: manifest.map(str::to_string),
            time_updated,
        }
    }

    #[test]
    fn parses_steam_published_file_details() {
        let body = br#"{
            "response": {
                "result": 1,
                "resultcount": 3,
                "publishedfiledetails": [
                    {"publishedfileid": "1909182187", "result": 1, "hcontent_file": "1115500832211399497", "time_updated": 1789750252},
                    {"publishedfileid": "379114180", "result": 1, "hcontent_file": "", "time_updated": 1421877817},
                    {"publishedfileid": "999", "result": 9, "hcontent_file": "x", "time_updated": 1}
                ]
            }
        }"#;
        let details = parse_steam_details(body).unwrap();
        assert_eq!(details.len(), 2);
        assert_eq!(details[0].id, "1909182187");
        assert_eq!(
            details[0].hcontent_file.as_deref(),
            Some("1115500832211399497")
        );
        assert_eq!(details[0].time_updated, Some(1789750252));
        assert_eq!(details[1].id, "379114180");
        assert_eq!(details[1].hcontent_file, None);
    }

    #[test]
    fn rejects_invalid_steam_json() {
        assert!(parse_steam_details(b"not json").is_err());
        assert!(parse_steam_details(br#"{"response":{}}"#).is_err());
    }

    #[test]
    fn compares_manifest_then_timestamp_fallback() {
        assert!(!update_available(
            &local(Some("111"), Some(100)),
            &remote("1", Some("111"), Some(100))
        ));
        assert!(update_available(
            &local(Some("111"), Some(100)),
            &remote("1", Some("222"), Some(200))
        ));
        // 远端没有 hcontent_file（legacy）→ 退回 time_updated > timeupdated。
        assert!(!update_available(
            &local(Some("-1"), Some(1421877817)),
            &remote("1", None, Some(1421877817))
        ));
        assert!(update_available(
            &local(Some("-1"), Some(100)),
            &remote("1", None, Some(200))
        ));
    }

    #[test]
    fn picks_newest_manifest_across_shards() {
        let mut map = BTreeMap::new();
        merge_local(
            &mut map,
            "42".to_string(),
            acf::WorkshopItem {
                manifest: Some("old".to_string()),
                timeupdated: Some(100),
            },
            true,
            1,
        );
        merge_local(
            &mut map,
            "42".to_string(),
            acf::WorkshopItem {
                manifest: Some("new".to_string()),
                timeupdated: Some(200),
            },
            true,
            2,
        );
        assert_eq!(map["42"].manifest.as_deref(), Some("new"));
        // 同时间戳时文件 mtime 更新的那份胜出（编辑任一份 acf 都能被识别）。
        merge_local(
            &mut map,
            "42".to_string(),
            acf::WorkshopItem {
                manifest: Some("central".to_string()),
                timeupdated: Some(200),
            },
            false,
            1,
        );
        assert_eq!(map["42"].manifest.as_deref(), Some("new"));
        merge_local(
            &mut map,
            "42".to_string(),
            acf::WorkshopItem {
                manifest: Some("tampered".to_string()),
                timeupdated: Some(200),
            },
            false,
            50,
        );
        assert_eq!(map["42"].manifest.as_deref(), Some("tampered"));
        // mtime 并列时才优先 cluster acf。
        merge_local(
            &mut map,
            "43".to_string(),
            acf::WorkshopItem {
                manifest: Some("central".to_string()),
                timeupdated: Some(10),
            },
            false,
            5,
        );
        merge_local(
            &mut map,
            "43".to_string(),
            acf::WorkshopItem {
                manifest: Some("cluster".to_string()),
                timeupdated: Some(10),
            },
            true,
            5,
        );
        assert_eq!(map["43"].manifest.as_deref(), Some("cluster"));
    }
}
