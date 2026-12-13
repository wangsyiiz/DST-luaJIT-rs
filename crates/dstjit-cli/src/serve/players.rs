//! 玩家列表 / 发物品 / 踢人。Lua 单行来自分析师笔记，逐字照抄。

use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::cluster::{self, Cluster};
use crate::serve::cli;
use crate::serve::error::ApiError;
use crate::serve::state::AppState;

const TIMEOUT: Duration = Duration::from_secs(3);
const PLAYERS_MARKER: &str = "DSTJIT_PLAYERS ";
const GIVE_MARKER: &str = "DSTJIT_GIVE ";
const KICK_MARKER: &str = "DSTJIT_KICK ";

pub const PLAYERS_LINE: &str = r#"print("DSTJIT_PLAYERS " .. (function() local t={} for _,v in ipairs(TheNet:GetClientTable() or {}) do if v.performance==nil then table.insert(t,{userid=v.userid,name=v.name,prefab=v.prefab,admin=v.admin and true or false,onworld=(UserToPlayer(v.userid)~=nil)}) end end return json.encode(t) end)())"#;

#[derive(Debug, Clone)]
enum ReplyError {
    NoChannel,
    Timeout,
    Io(String),
    BadJson(String),
}

impl ReplyError {
    fn message(&self) -> String {
        match self {
            Self::NoChannel => "console channel not found".into(),
            Self::Timeout => "no response from console".into(),
            Self::Io(err) => format!("console send failed: {err}"),
            Self::BadJson(err) => format!("invalid players JSON: {err}"),
        }
    }
}

pub fn players_value(state: &AppState, shard: Option<&str>) -> Result<Value, ApiError> {
    let selector = shard.unwrap_or("all");
    if selector != "all" {
        let cluster = running_cluster(state)?;
        let selected = cluster::select_shards(&cluster, Some(selector))?;
        let shard = selected
            .first()
            .ok_or_else(|| ApiError::bad_request(format!("未知 shard: {selector}")))?;
        let players = match query_marker(
            state,
            &cluster.root,
            &shard.name,
            PLAYERS_LINE,
            PLAYERS_MARKER,
        ) {
            Ok(reply) => parse_players(&reply, &shard.name)
                .map_err(|err| ApiError::internal(err.message()))?,
            Err(ReplyError::NoChannel) => {
                return Err(ApiError::conflict("console channel not found")
                    .with_detail("shard", json!(shard.name)));
            }
            Err(ReplyError::Timeout) => return Err(no_response(PLAYERS_MARKER)),
            Err(err) => return Err(ApiError::internal(err.message())),
        };
        return Ok(json!({
            "shard": shard.name,
            "shards": [shard.name],
            "players": players,
            "errors": [],
        }));
    }

    let shards = running_shards(state);
    if shards.is_empty() {
        return Ok(json!({ "shards": [], "players": [], "errors": [] }));
    }
    let cluster = running_cluster(state)?;
    let mut players = Vec::new();
    let mut errors = Vec::new();
    let mut succeeded = 0usize;
    for shard in &shards {
        match query_marker(state, &cluster.root, shard, PLAYERS_LINE, PLAYERS_MARKER) {
            Ok(reply) => match parse_players(&reply, shard) {
                Ok(mut list) => {
                    succeeded += 1;
                    players.append(&mut list);
                }
                Err(err) => errors.push(json!({ "shard": shard, "error": err.message() })),
            },
            Err(err) => errors.push(json!({ "shard": shard, "error": err.message() })),
        }
    }
    if succeeded == 0 && !errors.is_empty() {
        return Err(ApiError::conflict("all shards failed")
            .with_detail("shards", json!(shards))
            .with_detail("errors", Value::Array(errors)));
    }
    Ok(json!({ "shards": shards, "players": players, "errors": errors }))
}

pub fn give_value(state: &AppState, body: &Value) -> Result<Value, ApiError> {
    let userid = required_str(body, "userid")?;
    if userid.is_empty() {
        return Err(ApiError::bad_request("userid is required"));
    }
    let prefab = required_str(body, "prefab")?;
    let count = count_field(body)?;
    let hint = optional_str(body, "shard")?;
    let shard = resolve_player_shard(state, &userid, hint.as_deref())?;
    let line = give_line(&userid, &prefab, count);
    let reply = query_marker(state, &shard.0, &shard.1, &line, GIVE_MARKER)
        .map_err(|err| reply_error(err, GIVE_MARKER, &shard.1))?;
    let result = reply.trim().to_string();
    if !valid_give_result(&result) {
        return Err(ApiError::internal(format!(
            "unexpected give result: {result}"
        )));
    }
    Ok(json!({
        "result": result,
        "userid": userid,
        "prefab": prefab,
        "count": count,
        "shard": shard.1,
    }))
}

pub fn kick_value(state: &AppState, body: &Value) -> Result<Value, ApiError> {
    let userid = required_str(body, "userid")?;
    if userid.is_empty() {
        return Err(ApiError::bad_request("userid is required"));
    }
    let hint = optional_str(body, "shard")?;
    let shard = resolve_player_shard(state, &userid, hint.as_deref())?;
    let line = kick_line(&userid);
    let reply = query_marker(state, &shard.0, &shard.1, &line, KICK_MARKER)
        .map_err(|err| reply_error(err, KICK_MARKER, &shard.1))?;
    let result = reply.trim().to_string();
    if result != "OK" && result != "ERR_PLAYER" {
        return Err(ApiError::internal(format!(
            "unexpected kick result: {result}"
        )));
    }
    Ok(json!({ "result": result, "userid": userid, "shard": shard.1 }))
}

fn running_cluster(state: &AppState) -> Result<Cluster, ApiError> {
    let name = state
        .current_cluster_name()
        .or_else(|| state.last_cluster_name())
        .ok_or_else(|| ApiError::conflict("no running instance"))?;
    state.resolve_cluster(Some(&name)).map_err(ApiError::from)
}

fn running_shards(state: &AppState) -> Vec<String> {
    let mut names: Vec<String> = state
        .live_pids()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    names.sort();
    names.dedup();
    names
}

/// 返回 (cluster 根目录, shard)。
fn resolve_player_shard(
    state: &AppState,
    userid: &str,
    hint: Option<&str>,
) -> Result<(PathBuf, String), ApiError> {
    let shards = running_shards(state);
    if shards.is_empty() {
        return Err(ApiError::not_found("player not found in any shard"));
    }
    let cluster = running_cluster(state)?;
    let mut order = Vec::new();
    if let Some(hint) = hint
        && shards.iter().any(|name| name == hint)
    {
        order.push(hint.to_string());
    }
    for shard in &shards {
        if !order.iter().any(|name| name == shard) {
            order.push(shard.clone());
        }
    }

    let mut hits = Vec::new();
    let mut errors: Vec<(String, ReplyError)> = Vec::new();
    for shard in &order {
        match query_marker(state, &cluster.root, shard, PLAYERS_LINE, PLAYERS_MARKER) {
            Ok(reply) => {
                let list = parse_players(&reply, shard)
                    .map_err(|err| ApiError::internal(err.message()))?;
                if list
                    .iter()
                    .any(|player| player["userid"].as_str() == Some(userid))
                {
                    hits.push(shard.clone());
                }
            }
            Err(err) => errors.push((shard.clone(), err)),
        }
    }
    hits.sort();
    hits.dedup();
    match hits.len() {
        1 => Ok((cluster.root, hits.remove(0))),
        0 => {
            if let Some(hint) = hint
                && let Some((_, ReplyError::NoChannel)) =
                    errors.iter().find(|(shard, _)| shard == hint)
            {
                return Err(ApiError::conflict("console channel not found")
                    .with_detail("shard", json!(hint)));
            }
            if errors.len() == order.len()
                && let Some((shard, err)) = errors.first()
            {
                return Err(reply_error(err.clone(), PLAYERS_MARKER, shard));
            }
            Err(ApiError::not_found("player not found in any shard"))
        }
        _ => Err(ApiError::conflict("player found in multiple shards")
            .with_detail("shards", json!(hits))),
    }
}

fn query_marker(
    state: &AppState,
    cluster_root: &Path,
    shard: &str,
    line: &str,
    marker: &str,
) -> Result<String, ReplyError> {
    let args = vec![
        "cmd".to_string(),
        "--json".to_string(),
        "--text-file".to_string(),
        "-".to_string(),
        "--dir".to_string(),
        state.dir.to_string_lossy().into_owned(),
        "--cluster".to_string(),
        cluster_root.to_string_lossy().into_owned(),
        "--shard".to_string(),
        shard.to_string(),
        "--wait".to_string(),
        "--timeout".to_string(),
        format!("{}ms", TIMEOUT.as_millis()),
        "--marker".to_string(),
        marker.to_string(),
    ];
    let run = cli::run(&args, Some(line)).map_err(|err| ReplyError::Io(err.message))?;
    let values = run
        .json_lines()
        .map_err(|err| ReplyError::Io(err.message))?;
    let Some(value) = values.first() else {
        if !run.success {
            return Err(ReplyError::Io(format!(
                "dstjit cmd 退出码 {:?}: {}",
                run.code,
                run.stderr_tail()
            )));
        }
        return Err(ReplyError::Timeout);
    };
    if value.get("ok").and_then(Value::as_bool) != Some(true) {
        let error = value
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("dstjit cmd failed");
        if error == "console channel not found" {
            return Err(ReplyError::NoChannel);
        }
        return Err(ReplyError::Io(format!("console send failed: {error}")));
    }
    let lines: Vec<String> = value
        .get("lines")
        .and_then(Value::as_array)
        .map(|lines| {
            lines
                .iter()
                .filter_map(|line| line.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    extract_marker(&lines, marker).ok_or(ReplyError::Timeout)
}

fn extract_marker(lines: &[String], marker: &str) -> Option<String> {
    for line in lines {
        if let Some(position) = line.find(marker) {
            let before = line[..position].trim();
            // 忽略控制台把输入原样回显的 RemoteCommandInput 行。
            let marker_at_start =
                before.is_empty() || before.ends_with(':') || before.ends_with(']');
            if !marker_at_start {
                continue;
            }
            return Some(line[position + marker.len()..].to_string());
        }
    }
    None
}

fn parse_players(reply: &str, shard: &str) -> Result<Vec<Value>, ReplyError> {
    let value: Value =
        serde_json::from_str(reply.trim()).map_err(|err| ReplyError::BadJson(err.to_string()))?;
    let array = value
        .as_array()
        .ok_or_else(|| ReplyError::BadJson("top-level is not an array".into()))?;
    let mut players = Vec::new();
    for player in array {
        if let Some(object) = player.as_object() {
            let mut object = object.clone();
            object.insert("shard".into(), json!(shard));
            players.push(Value::Object(object));
        }
    }
    Ok(players)
}

fn reply_error(err: ReplyError, marker: &str, shard: &str) -> ApiError {
    match err {
        ReplyError::NoChannel => {
            ApiError::conflict("console channel not found").with_detail("shard", json!(shard))
        }
        ReplyError::Timeout => no_response(marker),
        ReplyError::Io(message) => ApiError::internal(message),
        ReplyError::BadJson(message) => ApiError::internal(message),
    }
}

fn no_response(marker: &str) -> ApiError {
    ApiError::new(StatusCode::GATEWAY_TIMEOUT, "no response from console")
        .with_detail("marker", json!(marker.trim_end()))
}

fn required_str(body: &Value, key: &str) -> Result<String, ApiError> {
    body.get(key)
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .ok_or_else(|| ApiError::bad_request(format!("{key} is required")))
}

fn optional_str(body: &Value, key: &str) -> Result<Option<String>, ApiError> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(ApiError::bad_request(format!("{key} must be a string"))),
    }
}

fn count_field(body: &Value) -> Result<i64, ApiError> {
    let count = match body.get("count") {
        None | Some(Value::Null) => 1,
        Some(value) => value
            .as_i64()
            .or_else(|| value.as_u64().and_then(|n| i64::try_from(n).ok()))
            .ok_or_else(|| ApiError::bad_request("count must be an integer"))?,
    };
    if !(1..=64).contains(&count) {
        return Err(ApiError::bad_request("count must be 1..64"));
    }
    Ok(count)
}

fn valid_give_result(result: &str) -> bool {
    if result == "OK"
        || matches!(
            result,
            "ERR_PLAYER" | "ERR_PREFAB" | "ERR_NOT_ITEM" | "ERR_FULL"
        )
    {
        return true;
    }
    let Some(rest) = result.strip_prefix("PARTIAL ") else {
        return false;
    };
    let Some((ok, count)) = rest.split_once('/') else {
        return false;
    };
    ok.parse::<u64>().is_ok() && count.parse::<u64>().is_ok()
}

fn lua_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// 分析师笔记 1.3：count=1 用单件分支，保留 ERR_FULL。
fn give_line(userid: &str, prefab: &str, count: i64) -> String {
    let userid = lua_string(userid);
    let prefab = lua_string(prefab);
    if count == 1 {
        format!(
            r#"local p=UserToPlayer({userid}) if not p then print("DSTJIT_GIVE ERR_PLAYER") else local it=SpawnPrefab({prefab}) if not it then print("DSTJIT_GIVE ERR_PREFAB") elseif not it.components.inventoryitem then it:Remove() print("DSTJIT_GIVE ERR_NOT_ITEM") else print("DSTJIT_GIVE "..(p.components.inventory:GiveItem(it) and "OK" or "ERR_FULL")) end end"#
        )
    } else {
        format!(
            r#"local u,pf,n={userid},{prefab},{count} local p=UserToPlayer(u) local ok,c=0,n if not p then print("DSTJIT_GIVE ERR_PLAYER") else for i=1,c do local it=SpawnPrefab(pf) if not it then if i==1 then print("DSTJIT_GIVE ERR_PREFAB") end break end if not it.components.inventoryitem then it:Remove() if i==1 then print("DSTJIT_GIVE ERR_NOT_ITEM") end break end if p.components.inventory:GiveItem(it) then ok=ok+1 else it:Remove() end end print("DSTJIT_GIVE "..(ok==c and "OK" or ("PARTIAL "..ok.."/"..c))) end"#
        )
    }
}

fn kick_line(userid: &str) -> String {
    let userid = lua_string(userid);
    format!(
        r#"print("DSTJIT_KICK "..(function(u) if TheNet:GetClientTableForUser(u)==nil then return "ERR_PLAYER" end TheNet:Kick(u) return "OK" end)({userid}))"#
    )
}

#[cfg(test)]
mod tests {
    use super::{kick_line, lua_string};

    #[test]
    fn lua_string_escapes_quotes_backslashes_and_control_chars() {
        assert_eq!(lua_string("a\"b\\c;d)e"), "\"a\\\"b\\\\c;d)e\"");
        assert_eq!(lua_string("a\nb\tc"), "\"a\\nb\\tc\"");
        let line = kick_line("KU_x\"); print(\"pwn\")");
        assert!(line.contains("\\\");"), "{line}");
        let with_backslash = kick_line("a\\b");
        assert!(with_backslash.contains("\\\\"), "{with_backslash}");
    }
}
