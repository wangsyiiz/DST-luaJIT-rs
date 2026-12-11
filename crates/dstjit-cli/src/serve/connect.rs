//! 连接信息：世界名、最大玩家数、对外 IP/端口与 `c_connect` 命令。

use std::net::Ipv4Addr;
use std::path::Path;

use serde_json::{Value, json};

use crate::serve::error::ApiError;
use crate::serve::ini::IniDoc;
use crate::serve::state::AppState;

const DEFAULT_PORT: u16 = 10998;

pub fn value(state: &AppState) -> Result<Value, ApiError> {
    let cluster = crate::serve::console::console_cluster(state)?;
    let cluster_doc = read_ini(&cluster.root.join("cluster.ini"));
    let master = cluster
        .shards
        .iter()
        .find(|shard| shard.is_master)
        .ok_or_else(|| ApiError::bad_request("master shard not found"))?;
    let shard_doc = read_ini(&master.dir.join("server.ini"));

    let world_name = cluster_doc
        .as_ref()
        .and_then(|doc| doc.raw("NETWORK", "cluster_name"))
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| cluster.name.clone());
    let max_players = cluster_doc
        .as_ref()
        .and_then(|doc| doc.raw("GAMEPLAY", "max_players"))
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(6);
    let port = shard_doc
        .as_ref()
        .and_then(|doc| doc.raw("SHARD", "master_port"))
        .and_then(|value| value.parse::<u16>().ok())
        .or_else(|| {
            cluster_doc
                .as_ref()
                .and_then(|doc| doc.raw("NETWORK", "master_port"))
                .and_then(|value| value.parse::<u16>().ok())
        })
        .unwrap_or(DEFAULT_PORT);
    let ip = state
        .advertise_ip
        .as_deref()
        .map(str::trim)
        .filter(|ip| !ip.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(detect_local_ip);
    Ok(json!({
        "cluster": cluster.name,
        "world_name": world_name,
        "ip": ip,
        "port": port,
        "command": format!("c_connect(\"{ip}\", {port})"),
        "max_players": max_players,
        "shard": master.name,
    }))
}

fn read_ini(path: &Path) -> Option<IniDoc> {
    std::fs::read_to_string(path)
        .ok()
        .map(|text| IniDoc::parse(&text))
}

/// 默认路由出口地址（UDP connect 不发包）；失败退回 127.0.0.1。
fn detect_local_ip() -> String {
    unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0);
        if fd < 0 {
            return "127.0.0.1".into();
        }
        let mut target: libc::sockaddr_in = std::mem::zeroed();
        target.sin_family = libc::AF_INET as libc::sa_family_t;
        target.sin_port = 80u16.to_be();
        target.sin_addr.s_addr = u32::from_ne_bytes([8, 8, 8, 8]);
        let connected = libc::connect(
            fd,
            &target as *const libc::sockaddr_in as *const libc::sockaddr,
            std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
        ) == 0;
        if connected {
            let mut local: libc::sockaddr_in = std::mem::zeroed();
            let mut len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
            if libc::getsockname(
                fd,
                &mut local as *mut libc::sockaddr_in as *mut libc::sockaddr,
                &mut len,
            ) == 0
            {
                let ip = Ipv4Addr::from(local.sin_addr.s_addr.to_ne_bytes());
                libc::close(fd);
                if !ip.is_loopback() {
                    return ip.to_string();
                }
                return "127.0.0.1".into();
            }
        }
        libc::close(fd);
    }
    "127.0.0.1".into()
}
