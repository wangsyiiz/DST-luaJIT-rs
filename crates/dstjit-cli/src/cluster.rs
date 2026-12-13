//! cluster / shard 发现与选择（A4）。

use std::path::{Path, PathBuf};

use crate::util::CliError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shard {
    pub name: String,
    pub dir: PathBuf,
    pub is_master: bool,
    pub master_port: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cluster {
    pub name: String,
    pub root: PathBuf,
    pub shards: Vec<Shard>,
    pub cluster_name: Option<String>,
    pub max_players: Option<i64>,
}

pub const MAX_PLAYERS_KEY: &str = "max_players";

impl Cluster {
    pub fn candidates(&self) -> String {
        self.shards
            .iter()
            .map(|shard| {
                if shard.is_master {
                    format!("{}(is_master=true)", shard.name)
                } else {
                    shard.name.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// 解析 cluster 根目录并发现 shard。
pub fn resolve(server_dir: &Path, explicit: Option<&str>) -> Result<Cluster, CliError> {
    let base = server_dir.join("DoNotStarveTogether");
    let candidates = cluster_dirs(&base);
    let root = match explicit {
        Some(name) => {
            let direct = PathBuf::from(name);
            let direct = if direct.is_absolute() {
                direct
            } else {
                base.join(&direct)
            };
            if direct.join("cluster.ini").is_file() {
                direct
            } else if let Some(found) = candidates.iter().find(|path| {
                path.file_name()
                    .is_some_and(|n| n.to_string_lossy() == name)
            }) {
                found.clone()
            } else {
                return Err(CliError::usage(format!(
                    "找不到 cluster `{name}`；候选: {}",
                    candidate_names(&candidates)
                )));
            }
        }
        None => match candidates.as_slice() {
            [only] => only.clone(),
            [] => {
                return Err(CliError::usage(format!(
                    "{} 下没有含 cluster.ini 的 cluster",
                    base.display()
                )));
            }
            _ => {
                return Err(CliError::usage(format!(
                    "存在多个 cluster，请用 --cluster 指定；候选: {}",
                    candidate_names(&candidates)
                )));
            }
        },
    };
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "cluster".into());
    let (cluster_name, max_players) = read_cluster_meta(&root);
    let shards = discover_shards(&root)?;
    Ok(Cluster {
        name,
        root,
        shards,
        cluster_name,
        max_players,
    })
}

/// 直接以已知 cluster 根目录（如 `--saves-root/Cluster_A`）构建 Cluster。
pub(crate) fn resolve_root(root: &Path) -> Result<Cluster, CliError> {
    if !root.is_dir() {
        return Err(CliError::usage(format!(
            "cluster 目录不存在: {}",
            root.display()
        )));
    }
    let name = root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "cluster".into());
    let (cluster_name, max_players) = read_cluster_meta(root);
    let shards = discover_shards(root)?;
    Ok(Cluster {
        name,
        root: root.to_path_buf(),
        shards,
        cluster_name,
        max_players,
    })
}

fn read_cluster_meta(root: &Path) -> (Option<String>, Option<i64>) {
    let ini = root.join("cluster.ini");
    let cluster_name = ini_get(&ini, "NETWORK", "cluster_name")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let max_players = ini_get(&ini, "GAMEPLAY", MAX_PLAYERS_KEY)
        .and_then(|value| value.trim().parse::<i64>().ok());
    (cluster_name, max_players)
}

/// `cluster.ini` 的 `[NETWORK] cluster_language`；缺省 `en`。
pub(crate) fn language(root: &Path) -> String {
    ini_get(&root.join("cluster.ini"), "NETWORK", "cluster_language")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "en".to_string())
}

fn candidate_names(candidates: &[PathBuf]) -> String {
    if candidates.is_empty() {
        return "n/a".into();
    }
    candidates
        .iter()
        .filter_map(|path| path.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect::<Vec<_>>()
        .join(", ")
}

fn cluster_dirs(base: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(base) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && path.join("cluster.ini").is_file() {
            found.push(path);
        }
    }
    found.sort();
    found
}

/// 枚举 `<cluster>/` 下每个含 `server.ini` 的子目录。
pub fn discover_shards(cluster_root: &Path) -> Result<Vec<Shard>, CliError> {
    let network_port = ini_get(&cluster_root.join("cluster.ini"), "NETWORK", "master_port")
        .and_then(|value| value.trim().parse::<u16>().ok());
    let entries = std::fs::read_dir(cluster_root).map_err(|e| {
        CliError::usage(format!(
            "无法读取 cluster 目录 {}: {e}",
            cluster_root.display()
        ))
    })?;
    let mut shards = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        let server_ini = dir.join("server.ini");
        if !dir.is_dir() || !server_ini.is_file() {
            continue;
        }
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let is_master = ini_get(&server_ini, "SHARD", "is_master")
            .map(|value| value.trim().eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let master_port = ini_get(&server_ini, "SHARD", "master_port")
            .and_then(|value| value.trim().parse::<u16>().ok())
            .or(network_port);
        shards.push(Shard {
            name,
            dir,
            is_master,
            master_port,
        });
    }
    shards.sort_by(|a, b| a.name.cmp(&b.name));
    if shards.is_empty() {
        return Err(CliError::usage(format!(
            "{} 下没有含 server.ini 的 shard",
            cluster_root.display()
        )));
    }
    Ok(shards)
}

/// 选择 shard：缺省/all 全部；精确名；master 解析 is_master=true。
pub fn select_shards<'a>(
    cluster: &'a Cluster,
    selector: Option<&str>,
) -> Result<Vec<&'a Shard>, CliError> {
    match selector.unwrap_or("all") {
        "all" => Ok(cluster.shards.iter().collect()),
        "master" => {
            let masters: Vec<&Shard> = cluster
                .shards
                .iter()
                .filter(|shard| shard.is_master)
                .collect();
            match masters.as_slice() {
                [only] => Ok(vec![*only]),
                _ => Err(CliError::usage(format!(
                    "无法唯一定位 master（命中 {} 个）；候选: {}",
                    masters.len(),
                    cluster.candidates()
                ))),
            }
        }
        selector if selector.contains(',') => {
            let mut selected = Vec::new();
            for name in selector
                .split(',')
                .map(str::trim)
                .filter(|name| !name.is_empty())
            {
                let Some(shard) = cluster.shards.iter().find(|shard| shard.name == name) else {
                    return Err(CliError::usage(format!(
                        "找不到 shard `{name}`；候选: {}",
                        cluster.candidates()
                    )));
                };
                if !selected
                    .iter()
                    .any(|existing: &&Shard| existing.name == name)
                {
                    selected.push(shard);
                }
            }
            if selected.is_empty() {
                return Err(CliError::usage(format!(
                    "shard 列表为空；候选: {}",
                    cluster.candidates()
                )));
            }
            Ok(selected)
        }
        name => match cluster.shards.iter().find(|shard| shard.name == name) {
            Some(shard) => Ok(vec![shard]),
            None => Err(CliError::usage(format!(
                "找不到 shard `{name}`；候选: {}",
                cluster.candidates()
            ))),
        },
    }
}

fn ini_get(path: &Path, section: &str, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut current = String::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            current = line[1..line.len() - 1].trim().to_string();
            continue;
        }
        if !current.eq_ignore_ascii_case(section) {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        if k.trim().eq_ignore_ascii_case(key) {
            return Some(v.trim().to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn temp() -> Temp {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path =
            std::env::temp_dir().join(format!("dstjit-cluster-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Temp(path)
    }

    fn cluster_fixture(root: &Path) {
        let cluster = root.join("DoNotStarveTogether/MyCluster");
        fs::create_dir_all(&cluster).unwrap();
        fs::write(
            cluster.join("cluster.ini"),
            "[SHARD]\nshard_enabled = true\n",
        )
        .unwrap();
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

    #[test]
    fn discovers_three_shards_and_selects() {
        let temp = temp();
        cluster_fixture(&temp.0);
        let cluster = resolve(&temp.0, None).unwrap();
        assert_eq!(cluster.name, "MyCluster");
        assert_eq!(cluster.shards.len(), 3);
        assert_eq!(select_shards(&cluster, None).unwrap().len(), 3);
        assert_eq!(select_shards(&cluster, Some("all")).unwrap().len(), 3);

        let master = select_shards(&cluster, Some("master")).unwrap();
        assert_eq!(master.len(), 1);
        assert_eq!(master[0].name, "Master");
        assert!(master[0].is_master);

        let custom = select_shards(&cluster, Some("CustomWorld")).unwrap();
        assert_eq!(custom.len(), 1);
        assert_eq!(custom[0].name, "CustomWorld");

        let listed = select_shards(&cluster, Some("Master, Caves")).unwrap();
        assert_eq!(
            listed
                .iter()
                .map(|shard| shard.name.as_str())
                .collect::<Vec<_>>(),
            ["Master", "Caves"]
        );
        let err = select_shards(&cluster, Some("Master,Nope")).unwrap_err();
        assert!(err.message.contains("Nope"), "{}", err.message);
    }

    #[test]
    fn unknown_shard_lists_candidates() {
        let temp = temp();
        cluster_fixture(&temp.0);
        let cluster = resolve(&temp.0, Some("MyCluster")).unwrap();
        let err = select_shards(&cluster, Some("nope")).unwrap_err();
        assert_eq!(err.code, 2);
        for name in ["Master", "Caves", "CustomWorld"] {
            assert!(err.message.contains(name), "{}", err.message);
        }
    }

    #[test]
    fn ambiguous_cluster_requires_explicit_name() {
        let temp = temp();
        cluster_fixture(&temp.0);
        let second = temp.0.join("DoNotStarveTogether/Second");
        fs::create_dir_all(&second).unwrap();
        fs::write(second.join("cluster.ini"), "[SHARD]\n").unwrap();
        let err = resolve(&temp.0, None).unwrap_err();
        assert_eq!(err.code, 2);
        assert!(err.message.contains("MyCluster"));
        assert!(err.message.contains("Second"));
    }

    #[test]
    fn cluster_meta_and_master_port_are_parsed() {
        let temp = temp();
        let root = temp.0.join("DoNotStarveTogether/WithMeta");
        fs::create_dir_all(root.join("Master")).unwrap();
        fs::create_dir_all(root.join("Caves")).unwrap();
        fs::write(
            root.join("cluster.ini"),
            "[GAMEPLAY]\nmax_players = 8\n[NETWORK]\ncluster_name = World\nmaster_port = 11000\n",
        )
        .unwrap();
        fs::write(
            root.join("Master/server.ini"),
            "[SHARD]\nis_master = true\nmaster_port = 11001\n",
        )
        .unwrap();
        fs::write(
            root.join("Caves/server.ini"),
            "[SHARD]\nis_master = false\n",
        )
        .unwrap();
        let cluster = resolve_root(&root).unwrap();
        assert_eq!(cluster.cluster_name.as_deref(), Some("World"));
        assert_eq!(cluster.max_players, Some(8));
        assert_eq!(
            cluster
                .shards
                .iter()
                .find(|shard| shard.name == "Master")
                .and_then(|shard| shard.master_port),
            Some(11001)
        );
        assert_eq!(
            cluster
                .shards
                .iter()
                .find(|shard| shard.name == "Caves")
                .and_then(|shard| shard.master_port),
            Some(11000)
        );
    }

    #[test]
    fn missing_cluster_meta_and_ports_are_none() {
        let temp = temp();
        let root = temp.0.join("DoNotStarveTogether/NoMeta");
        fs::create_dir_all(root.join("Master")).unwrap();
        fs::write(root.join("cluster.ini"), "[SHARD]\n").unwrap();
        fs::write(
            root.join("Master/server.ini"),
            "[SHARD]\nis_master = true\n",
        )
        .unwrap();
        let cluster = resolve_root(&root).unwrap();
        assert_eq!(cluster.cluster_name, None);
        assert_eq!(cluster.max_players, None);
        assert_eq!(cluster.shards[0].master_port, None);
    }
}
