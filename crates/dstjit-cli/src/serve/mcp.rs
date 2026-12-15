//! 内置 MCP（Model Context Protocol）Streamable HTTP 端点：`/mcp`。
//!
//! 只负责 JSON-RPC 2.0 协议、工具 schema 与 confirm 门禁；每个工具底层复用
//! `serve` 现有函数或 `dstjit` CLI 子进程，不另写能力实现。

use std::collections::HashMap;
use std::convert::Infallible;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_core::Stream;
use serde_json::{Map, Value, json};
use tokio::time::{Instant, Sleep};

use crate::dev::{ADD_TEMPLATES, CREATE_TEMPLATES};
use crate::serve::cli;
use crate::serve::error::ApiError;
use crate::serve::process::StartRequest;
use crate::serve::state::AppState;
use crate::serve::{
    config_api, connect, console, dev, doctor, install, items, mod_updates, modqueue, mods,
    players, process, save_config, saves, system,
};

const DEFAULT_PROTOCOL_VERSION: &str = "2025-03-26";
const SUPPORTED_PROTOCOL_VERSIONS: [&str; 2] = ["2025-03-26", "2024-11-05"];
const MCP_SESSION_HEADER: &str = "mcp-session-id";
const CONFIRM_ERROR: &str = "需要显式确认：confirm=true";
const JSONRPC_VERSION: &str = "2.0";
const SSE_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(15);
const SSE_HEARTBEAT_FRAME: &[u8] = b": ping\n\n";

static SESSION_COUNTER: AtomicU64 = AtomicU64::new(1);

const TOOL_NAMES: [&str; 24] = [
    "dst_status",
    "dst_metrics",
    "dst_diagnose",
    "dst_logs",
    "dst_items",
    "dst_server_start",
    "dst_server_stop",
    "dst_console_exec",
    "dst_players_list",
    "dst_player_action",
    "dst_mods_list",
    "dst_mods_search",
    "dst_mod_install",
    "dst_mod_remove",
    "dst_mod_queue",
    "dst_mod_check_updates",
    "dst_saves_list",
    "dst_save_apply",
    "dst_save_config",
    "dst_config",
    "dst_schedules",
    "dst_dev_projects",
    "dst_dev_files",
    "dst_dev_apply",
];

struct RpcResponse {
    status: StatusCode,
    body: Option<Value>,
    session_id: Option<String>,
}

impl RpcResponse {
    fn result(id: Value, result: Value) -> Self {
        Self::result_with_session(id, result, None)
    }

    fn result_with_session(id: Value, result: Value, session_id: Option<String>) -> Self {
        Self {
            status: StatusCode::OK,
            body: Some(json!({
                "jsonrpc": JSONRPC_VERSION,
                "id": id,
                "result": result,
            })),
            session_id,
        }
    }

    fn error(id: Value, code: i64, message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::OK,
            body: Some(json!({
                "jsonrpc": JSONRPC_VERSION,
                "id": id,
                "error": {
                    "code": code,
                    "message": message.into(),
                },
            })),
            session_id: None,
        }
    }

    fn accepted() -> Self {
        Self {
            status: StatusCode::ACCEPTED,
            body: None,
            session_id: None,
        }
    }
}

impl IntoResponse for RpcResponse {
    fn into_response(self) -> Response {
        let Some(body) = self.body else {
            return self.status.into_response();
        };
        let text = serde_json::to_string(&body).unwrap_or_else(|_| "{}".into());
        let mut builder = Response::builder()
            .status(self.status)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::CACHE_CONTROL, "no-store");
        if let Some(session_id) = self.session_id {
            builder = builder.header(MCP_SESSION_HEADER, session_id);
        }
        builder
            .body(Body::from(text))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
    }
}

pub(crate) async fn post(State(state): State<AppState>, body: Bytes) -> Response {
    let text = String::from_utf8_lossy(&body).into_owned();
    match tokio::task::spawn_blocking(move || handle_text(&state, &text)).await {
        Ok(response) => response.into_response(),
        Err(error) => {
            RpcResponse::error(Value::Null, -32603, format!("内部错误: {error}")).into_response()
        }
    }
}

pub(crate) async fn get() -> Response {
    let body = Body::from_stream(HeartbeatStream::new(SSE_HEARTBEAT_INTERVAL));
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONNECTION, "keep-alive")
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

pub(crate) async fn delete() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

/// GET `/mcp` 的 SSE 长连接：连接建立即发一帧注释心跳，之后每 15s 一行 `: ping`。
/// 客户端断开后 hyper 丢弃 body 并结束任务；不阻塞运行时。
struct HeartbeatStream {
    interval: Duration,
    initial: bool,
    timer: Pin<Box<Sleep>>,
}

impl HeartbeatStream {
    fn new(interval: Duration) -> Self {
        Self {
            interval,
            initial: true,
            timer: Box::pin(tokio::time::sleep(interval)),
        }
    }
}

impl Stream for HeartbeatStream {
    type Item = Result<Bytes, Infallible>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.initial {
            this.initial = false;
            this.timer.as_mut().reset(Instant::now() + this.interval);
            return Poll::Ready(Some(Ok(Bytes::from_static(SSE_HEARTBEAT_FRAME))));
        }
        match this.timer.as_mut().poll(cx) {
            Poll::Ready(()) => {
                this.timer.as_mut().reset(Instant::now() + this.interval);
                Poll::Ready(Some(Ok(Bytes::from_static(SSE_HEARTBEAT_FRAME))))
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

fn new_session_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let seq = SESSION_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("dstjit-{nanos:x}-{seq:x}")
}

fn handle_text(state: &AppState, text: &str) -> RpcResponse {
    let message: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(error) => {
            return RpcResponse::error(Value::Null, -32700, format!("Parse error: {error}"));
        }
    };
    handle_message(state, &message)
}

fn handle_message(state: &AppState, message: &Value) -> RpcResponse {
    let Some(object) = message.as_object() else {
        return RpcResponse::error(Value::Null, -32600, "Invalid Request");
    };
    let id = object.get("id").cloned();
    if let Some(id_value) = &id
        && !(id_value.is_string() || id_value.is_number() || id_value.is_null())
    {
        return RpcResponse::error(Value::Null, -32600, "Invalid Request");
    }
    if object.get("jsonrpc").and_then(Value::as_str) != Some(JSONRPC_VERSION) {
        return RpcResponse::error(id.unwrap_or(Value::Null), -32600, "Invalid Request");
    }
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        return RpcResponse::error(id.unwrap_or(Value::Null), -32600, "Invalid Request");
    };
    if method == "notifications/initialized" {
        return RpcResponse::accepted();
    }
    let Some(id) = id else {
        // JSON-RPC 通知：按 Streamable HTTP 返回 202 且无 body。
        return RpcResponse::accepted();
    };
    match method {
        "initialize" => {
            let requested = object
                .get("params")
                .and_then(|params| params.get("protocolVersion"))
                .and_then(Value::as_str);
            let version = match requested {
                Some(version) if SUPPORTED_PROTOCOL_VERSIONS.contains(&version) => version,
                _ => DEFAULT_PROTOCOL_VERSION,
            };
            RpcResponse::result_with_session(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": {} },
                    "serverInfo": {
                        "name": "dstjit",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                }),
                Some(new_session_id()),
            )
        }
        "ping" => RpcResponse::result(id, json!({})),
        "tools/list" => RpcResponse::result(id, json!({ "tools": tool_definitions() })),
        "tools/call" => handle_tools_call(state, id, object.get("params")),
        other => RpcResponse::error(id, -32601, format!("Method not found: {other}")),
    }
}

fn handle_tools_call(state: &AppState, id: Value, params: Option<&Value>) -> RpcResponse {
    let Some(params) = params.and_then(Value::as_object) else {
        return RpcResponse::error(id, -32602, "Invalid params: params must be an object");
    };
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return RpcResponse::error(id, -32602, "Invalid params: missing tool name");
    };
    let arguments = match params.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(Value::Object(_)) => params.get("arguments").cloned().unwrap_or_else(|| json!({})),
        Some(_) => {
            return RpcResponse::error(
                id,
                -32602,
                "Invalid params: arguments must be an object",
            );
        }
    };
    if !TOOL_NAMES.contains(&name) {
        return RpcResponse::error(id, -32602, format!("Invalid params: unknown tool {name}"));
    }
    match call_tool(state, name, &arguments) {
        Ok(value) => {
            let text = serde_json::to_string(&value).unwrap_or_else(|_| "null".into());
            RpcResponse::result(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                }),
            )
        }
        Err(message) => RpcResponse::result(
            id,
            json!({
                "content": [{ "type": "text", "text": message }],
                "isError": true,
            }),
        ),
    }
}

type ToolResult = Result<Value, String>;

fn api_err(err: ApiError) -> String {
    match err.detail {
        Some(detail) if !detail.is_empty() => {
            format!("{}: {}", err.message, Value::Object(detail))
        }
        _ => err.message,
    }
}

fn require_confirm(args: &Value) -> Result<(), String> {
    if args.get("confirm").and_then(Value::as_bool) == Some(true) {
        Ok(())
    } else {
        Err(CONFIRM_ERROR.to_string())
    }
}

fn req_str(args: &Value, key: &str) -> Result<String, String> {
    match args.get(key) {
        None | Some(Value::Null) => Err(format!("缺少参数: {key}")),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => Err(format!("参数 {key} 必须是字符串")),
    }
}

fn opt_str(args: &Value, key: &str) -> Result<Option<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(format!("参数 {key} 必须是字符串")),
    }
}

fn req_string_array(args: &Value, key: &str) -> Result<Vec<String>, String> {
    match opt_string_array(args, key)? {
        Some(values) => Ok(values),
        None => Err(format!("缺少参数: {key}")),
    }
}

fn opt_string_array(args: &Value, key: &str) -> Result<Option<Vec<String>>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            let mut values = Vec::with_capacity(items.len());
            for item in items {
                let Some(text) = item.as_str() else {
                    return Err(format!("参数 {key} 必须是字符串数组"));
                };
                values.push(text.to_string());
            }
            Ok(Some(values))
        }
        Some(_) => Err(format!("参数 {key} 必须是字符串数组")),
    }
}

fn opt_bool(args: &Value, key: &str, default: bool) -> Result<bool, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(format!("参数 {key} 必须是布尔值")),
    }
}

fn opt_i64(args: &Value, key: &str, default: i64) -> Result<i64, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value
            .as_i64()
            .ok_or_else(|| format!("参数 {key} 必须是整数")),
    }
}

fn opt_f64(args: &Value, key: &str, default: f64) -> Result<f64, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value
            .as_f64()
            .ok_or_else(|| format!("参数 {key} 必须是数字")),
    }
}

fn req_object<'a>(args: &'a Value, key: &str) -> Result<&'a Map<String, Value>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Err(format!("缺少参数: {key}")),
        Some(Value::Object(map)) => Ok(map),
        Some(_) => Err(format!("参数 {key} 必须是对象")),
    }
}

fn call_tool(state: &AppState, name: &str, args: &Value) -> ToolResult {
    match name {
        "dst_status" => tool_status(state),
        "dst_metrics" => tool_metrics(state, args),
        "dst_diagnose" => tool_diagnose(state, args),
        "dst_logs" => tool_logs(state, args),
        "dst_items" => tool_items(args),
        "dst_server_start" => tool_server_start(state, args),
        "dst_server_stop" => tool_server_stop(state, args),
        "dst_console_exec" => tool_console_exec(state, args),
        "dst_players_list" => tool_players_list(state, args),
        "dst_player_action" => tool_player_action(state, args),
        "dst_mods_list" => mods::list_raw(state).map_err(api_err),
        "dst_mods_search" => tool_mods_search(state, args),
        "dst_mod_install" => tool_mod_install(state, args),
        "dst_mod_remove" => tool_mod_remove(state, args),
        "dst_mod_queue" => tool_mod_queue(state, args),
        "dst_mod_check_updates" => tool_mod_check_updates(state, args),
        "dst_saves_list" => tool_saves_list(state),
        "dst_save_apply" => tool_save_apply(state, args),
        "dst_save_config" => tool_save_config(state, args),
        "dst_config" => tool_config(state, args),
        "dst_schedules" => tool_schedules(state, args),
        "dst_dev_projects" => tool_dev_projects(state, args),
        "dst_dev_files" => tool_dev_files(state, args),
        "dst_dev_apply" => tool_dev_apply(state, args),
        other => Err(format!("未知工具: {other}")),
    }
}

fn tool_status(state: &AppState) -> ToolResult {
    let state_json = state.state_json();
    let connect = match connect::value(state) {
        Ok(mut value) => {
            if let Some(object) = value.as_object_mut() {
                let address = object.get("ip").cloned().unwrap_or(Value::Null);
                object.insert("address".into(), address);
            }
            value
        }
        Err(_) => Value::Null,
    };
    let console_shards = console::shards_value(state)
        .ok()
        .and_then(|value| value.get("shards").cloned())
        .unwrap_or_else(|| json!([]));
    let system = system::value();
    Ok(json!({
        "running": state_json.get("running").cloned().unwrap_or(json!(false)),
        "cluster": state_json.get("cluster").cloned().unwrap_or(Value::Null),
        "vm": state_json.get("vm").cloned().unwrap_or(Value::Null),
        "pids": state_json.get("pids").cloned().unwrap_or_else(|| json!({})),
        "run_id": state_json.get("run_id").cloned().unwrap_or(json!(0)),
        "uptime_s": state_json.get("uptime_s").cloned().unwrap_or(json!(0)),
        "tick_probe": state_json.get("tick_probe").cloned().unwrap_or(json!(false)),
        "tick_active": state_json.get("tick_active").cloned().unwrap_or(json!(false)),
        "cpu_count": system.get("cpu_count").cloned().unwrap_or(json!(0)),
        "mem_total_kb": system.get("mem_total_kb").cloned().unwrap_or(json!(0)),
        "connect": connect,
        "console_shards": console_shards,
    }))
}

fn tool_metrics(state: &AppState, args: &Value) -> ToolResult {
    let window_s = opt_i64(args, "window_s", 60)?.clamp(1, 600) as u64;
    let shard = opt_str(args, "shard")?.filter(|text| !text.trim().is_empty());
    let samples = state.metrics_window(window_s);
    let points = samples.len();
    let latest = samples.last().map(|sample| {
        json!({
            "t": sample.t,
            "cpu_pct": sample.cpu_pct,
            "rss_kb": sample.rss_kb,
        })
    });
    let mut per_shard: Vec<Value> = Vec::new();
    let mut seen: HashMap<String, bool> = HashMap::new();
    for sample in samples.iter().rev() {
        for shard_sample in &sample.shards {
            if let Some(want) = &shard
                && shard_sample.name != *want
            {
                continue;
            }
            if seen.contains_key(&shard_sample.name) {
                continue;
            }
            seen.insert(shard_sample.name.clone(), true);
            per_shard.push(json!({
                "name": shard_sample.name,
                "cpu_pct": shard_sample.cpu_pct,
                "rss_kb": shard_sample.rss_kb,
            }));
        }
    }
    per_shard.sort_by(|left, right| {
        left["name"]
            .as_str()
            .unwrap_or("")
            .cmp(right["name"].as_str().unwrap_or(""))
    });
    let recent: Vec<Value> = samples
        .iter()
        .rev()
        .take(10)
        .rev()
        .map(|sample| {
            json!({
                "t": sample.t,
                "cpu_pct": sample.cpu_pct,
                "rss_kb": sample.rss_kb,
            })
        })
        .collect();
    let tick_raw = state.tick.value(shard.as_deref());
    let tick_enabled = tick_raw
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let tick_shards: Vec<Value> = tick_raw
        .get("shards")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .map(|entry| {
                    json!({
                        "shard": entry.get("shard").cloned().unwrap_or(Value::Null),
                        "latest": entry.get("window").cloned().unwrap_or(Value::Null),
                        "total": entry.get("total").cloned().unwrap_or(Value::Null),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(json!({
        "window_s": window_s,
        "interval_s": 1,
        "points": points,
        "latest": latest,
        "shards": per_shard,
        "recent": recent,
        "tick": {
            "enabled": tick_enabled,
            "shards": tick_shards,
        },
    }))
}

fn tool_diagnose(state: &AppState, args: &Value) -> ToolResult {
    let refresh = opt_bool(args, "refresh", false)?;
    let doctor = match doctor::value(state, refresh) {
        Ok(value) => json!({
            "ok": value.get("ok").cloned().unwrap_or(json!(false)),
            "summary": value.get("summary").cloned().unwrap_or_else(|| json!({})),
            "checks": value.get("checks").cloned().unwrap_or_else(|| json!([])),
        }),
        Err(err) => json!({ "ok": false, "error": api_err(err) }),
    };
    let install = match install::value(state, refresh) {
        Ok(value) => json!({
            "ok": true,
            "installed": value.get("installed").cloned().unwrap_or(json!(false)),
            "build_id": value.get("build_id").cloned().unwrap_or(Value::Null),
            "libs": value.get("libs").cloned().unwrap_or_else(|| json!({})),
            "status": value.get("status").cloned().unwrap_or(Value::Null),
            "error": Value::Null,
        }),
        Err(err) => json!({ "ok": false, "error": api_err(err) }),
    };
    Ok(json!({
        "doctor": doctor,
        "install": install,
    }))
}

fn tool_logs(state: &AppState, args: &Value) -> ToolResult {
    let shard = req_str(args, "shard")?;
    if shard.trim().is_empty() {
        return Err("参数 shard 不能为空".into());
    }
    let lines = opt_i64(args, "lines", 100)?.clamp(1, 500) as usize;
    let search = opt_str(args, "search")?.filter(|text| !text.is_empty());
    let fetch = if search.is_some() { 5000 } else { lines };
    let value = console::logs_value(state, &shard, fetch).map_err(api_err)?;
    let raw: Vec<String> = value
        .get("lines")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|item| item.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mut filtered: Vec<String> = match &search {
        Some(needle) => raw
            .into_iter()
            .filter(|line| line.contains(needle.as_str()))
            .collect(),
        None => raw,
    };
    if filtered.len() > lines {
        filtered.drain(..filtered.len() - lines);
    }
    let count = filtered.len();
    Ok(json!({
        "cluster": value.get("cluster").cloned().unwrap_or(Value::Null),
        "shard": shard,
        "path": value.get("path").cloned().unwrap_or(Value::Null),
        "lines": filtered,
        "count": count,
    }))
}

fn tool_items(args: &Value) -> ToolResult {
    let catalog = items::value().map_err(api_err)?;
    let query = opt_str(args, "query")?
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let limit = opt_i64(args, "limit", 20)?.clamp(1, 100) as usize;
    let all = catalog
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let matched: Vec<&Value> = all
        .iter()
        .filter(|item| {
            if query.is_empty() {
                return true;
            }
            ["prefab", "name_en", "name_zh"].iter().any(|key| {
                item.get(*key)
                    .and_then(Value::as_str)
                    .is_some_and(|text| text.to_lowercase().contains(&query))
            })
        })
        .collect();
    let total = matched.len();
    let records: Vec<Value> = matched
        .into_iter()
        .take(limit)
        .map(|item| {
            let prefab = item.get("prefab").and_then(Value::as_str).unwrap_or("");
            let name_en = item.get("name_en").and_then(Value::as_str).unwrap_or("");
            let name_zh = item.get("name_zh").and_then(Value::as_str).unwrap_or("");
            let name = if !name_en.is_empty() {
                name_en
            } else if !name_zh.is_empty() {
                name_zh
            } else {
                prefab
            };
            json!({
                "id": prefab,
                "prefab": prefab,
                "name": name,
                "name_en": name_en,
                "name_zh": name_zh,
                "icon": item.get("icon").cloned().unwrap_or(Value::Null),
            })
        })
        .collect();
    Ok(json!({
        "items": records,
        "total": total,
        "limit": limit,
    }))
}

fn tool_server_start(state: &AppState, args: &Value) -> ToolResult {
    let vm = opt_str(args, "vm")?.filter(|text| !text.trim().is_empty());
    if let Some(vm) = &vm
        && vm != "jit"
        && vm != "puc"
    {
        return Err(format!("vm 只能是 jit|puc（实际 {vm}）"));
    }
    let shards = opt_string_array(args, "shards")?;
    let request = StartRequest {
        vm,
        shard: None,
        shards,
        cluster: None,
        skip_sign: false,
    };
    process::start(state, request).map_err(api_err)
}

fn tool_server_stop(state: &AppState, args: &Value) -> ToolResult {
    require_confirm(args)?;
    let shards = opt_string_array(args, "shards")?;
    let graceful = opt_bool(args, "graceful", true)?;
    let timeout_s = opt_f64(args, "timeout_s", 10.0)?;
    process::stop(state, graceful, timeout_s, shards).map_err(api_err)
}

fn tool_console_exec(state: &AppState, args: &Value) -> ToolResult {
    require_confirm(args)?;
    let command = req_str(args, "command")?;
    if command.trim().is_empty() {
        return Err("command 不能为空".into());
    }
    let shard = opt_str(args, "shard")?
        .filter(|text| !text.trim().is_empty())
        .unwrap_or_else(|| "master".to_string());
    let wait = opt_bool(args, "wait", false)?;
    let marker = opt_bool(args, "marker", false)?;
    let timeout_ms = opt_f64(args, "timeout_ms", 5000.0)?;
    let body = json!({
        "text": command,
        "shard": shard,
        "wait": wait || marker,
        "timeout_ms": timeout_ms,
    });
    console::cmd_value(state, &body).map_err(api_err)
}

fn tool_players_list(state: &AppState, args: &Value) -> ToolResult {
    let shard = opt_str(args, "shard")?.filter(|text| !text.trim().is_empty());
    players::players_value(state, shard.as_deref()).map_err(api_err)
}

fn tool_player_action(state: &AppState, args: &Value) -> ToolResult {
    require_confirm(args)?;
    let action = req_str(args, "action")?;
    let player = req_str(args, "player")?;
    if player.trim().is_empty() {
        return Err("player 不能为空".into());
    }
    let reason = opt_str(args, "reason")?;
    match action.as_str() {
        "give" => {
            let item = req_str(args, "item")?;
            let amount = opt_i64(args, "amount", 1)?;
            let mut body = json!({
                "userid": player,
                "prefab": item,
                "count": amount,
            });
            if let Some(reason) = reason {
                body["reason"] = json!(reason);
            }
            players::give_value(state, &body).map_err(api_err)
        }
        "kick" => {
            let mut body = json!({ "userid": player });
            if let Some(reason) = reason {
                body["reason"] = json!(reason);
            }
            players::kick_value(state, &body).map_err(api_err)
        }
        other => Err(format!("action 只能是 give|kick（实际 {other}）")),
    }
}

fn tool_mods_search(state: &AppState, args: &Value) -> ToolResult {
    let query = req_str(args, "query")?;
    if query.trim().is_empty() {
        return Err("query 不能为空".into());
    }
    let local_only = opt_bool(args, "local_only", false)?;
    let mut cli_args = vec![
        "mod".to_string(),
        "search".to_string(),
        query,
        "--dir".to_string(),
        state.dir.to_string_lossy().into_owned(),
    ];
    if local_only {
        cli_args.push("--local-only".to_string());
    }
    cli_args.push("--json".to_string());
    let run = cli::run(&cli_args, None).map_err(api_err)?;
    let trimmed = run.stdout.trim();
    if trimmed.is_empty() {
        if run.success {
            return Err("dstjit mod search 没有输出".into());
        }
        return Err(run.failure("dstjit mod search").message);
    }
    let parsed: Value = serde_json::from_str(trimmed)
        .map_err(|error| format!("dstjit mod search 输出不是 JSON: {error}"))?;
    let mut result = match parsed {
        Value::Object(map) => map,
        _ => return Err("dstjit mod search 输出顶层不是对象".into()),
    };
    result.insert("ok".into(), json!(run.success));
    let tail = run.stderr_tail();
    if !tail.is_empty() {
        result.insert("stderr_tail".into(), json!(tail));
    }
    Ok(Value::Object(result))
}

fn tool_mod_install(state: &AppState, args: &Value) -> ToolResult {
    require_confirm(args)?;
    let raw_ids = req_string_array(args, "ids")?;
    if raw_ids.is_empty() {
        return Err("ids 不能为空".into());
    }
    let enable = opt_bool(args, "enable", false)?;
    let cluster = opt_str(args, "cluster")?.filter(|text| !text.trim().is_empty());
    let shard = opt_str(args, "shard")?.filter(|text| !text.trim().is_empty());
    let mut ids = Vec::with_capacity(raw_ids.len());
    for raw in &raw_ids {
        ids.push(crate::mod_cmd::parse_modid(raw).map_err(|error| error.message)?);
    }
    let mut jobs = Vec::new();
    for id in &ids {
        let mut body = json!({ "id": id, "enable": enable });
        if let Some(cluster) = &cluster {
            body["cluster"] = json!(cluster);
        }
        if let Some(shard) = &shard {
            body["shard"] = json!(shard);
        }
        let job = mods::start_add(state, &body).map_err(api_err)?;
        jobs.push(json!({ "id": id, "job": job }));
    }
    let first_job = jobs
        .first()
        .map(|entry| entry["job"].clone())
        .unwrap_or(Value::Null);
    Ok(json!({
        "job": first_job,
        "jobs": jobs,
    }))
}

fn tool_mod_remove(state: &AppState, args: &Value) -> ToolResult {
    require_confirm(args)?;
    let id = req_str(args, "id")?;
    let purge_overrides = opt_bool(args, "purge_overrides", false)?;
    let shard = opt_str(args, "shard")?
        .filter(|text| !text.trim().is_empty())
        .unwrap_or_else(|| "all".to_string());
    let mut query = HashMap::new();
    if purge_overrides {
        query.insert("purge_overrides".to_string(), "true".to_string());
    }
    query.insert("shard".to_string(), shard);
    mods::delete(state, &id, &query).map_err(api_err)
}

fn tool_mod_queue(state: &AppState, args: &Value) -> ToolResult {
    let op = req_str(args, "op")?;
    match op.as_str() {
        "status" => Ok(state.queue.snapshot()),
        "enqueue" => {
            require_confirm(args)?;
            let action = req_str(args, "action")?;
            let all = opt_bool(args, "all", false)?;
            let ids = opt_string_array(args, "ids")?;
            let mut body = json!({ "action": action, "all": all });
            if let Some(ids) = ids {
                body["ids"] = json!(ids);
            }
            modqueue::enqueue_request(state, &body).map_err(api_err)
        }
        "cancel" => {
            require_confirm(args)?;
            let id = req_str(args, "id")?;
            modqueue::cancel_request(state, &id).map_err(api_err)
        }
        "clear" => {
            require_confirm(args)?;
            Ok(modqueue::clear_request(state))
        }
        other => Err(format!(
            "op 只能是 status|enqueue|cancel|clear（实际 {other}）"
        )),
    }
}

fn tool_mod_check_updates(state: &AppState, args: &Value) -> ToolResult {
    let refresh = opt_bool(args, "refresh", false)?;
    let cluster = match opt_str(args, "cluster")?.filter(|text| !text.trim().is_empty()) {
        Some(cluster) => cluster,
        None => saves::active_cluster(state)
            .ok_or_else(|| "没有当前应用存档（请先 dst_save_apply）".to_string())?,
    };
    mod_updates::value(state, &cluster, refresh).map_err(api_err)
}

fn tool_saves_list(state: &AppState) -> ToolResult {
    let saves = saves::list(state).map_err(api_err)?;
    let active = saves::active_cluster(state);
    Ok(json!({
        "saves": saves,
        "active_cluster": active,
    }))
}

fn tool_save_apply(state: &AppState, args: &Value) -> ToolResult {
    require_confirm(args)?;
    let cluster = req_str(args, "cluster")?;
    saves::apply(state, &cluster).map_err(api_err)
}

fn tool_save_config(state: &AppState, args: &Value) -> ToolResult {
    let op = req_str(args, "op")?;
    let cluster = req_str(args, "cluster")?;
    let shard = opt_str(args, "shard")?.filter(|text| !text.trim().is_empty());
    match op.as_str() {
        "read" => {
            if let Some(shard) = shard {
                let schema =
                    save_config::shard_schema(state, &cluster, &shard).map_err(api_err)?;
                let values =
                    save_config::shard_values(state, &cluster, &shard).map_err(api_err)?;
                Ok(json!({
                    "cluster": cluster,
                    "shard": shard,
                    "kind": schema.get("kind").cloned().unwrap_or(Value::Null),
                    "file": schema.get("file").cloned().unwrap_or(Value::Null),
                    "values": values.get("values").cloned().unwrap_or_else(|| json!({})),
                    "schema": { "fields": compact_save_fields(schema.get("fields")) },
                }))
            } else {
                let schema = save_config::cluster_schema(state, &cluster).map_err(api_err)?;
                let values = save_config::cluster_values(state, &cluster).map_err(api_err)?;
                Ok(json!({
                    "cluster": cluster,
                    "kind": schema.get("kind").cloned().unwrap_or(Value::Null),
                    "file": schema.get("file").cloned().unwrap_or(Value::Null),
                    "values": values.get("values").cloned().unwrap_or_else(|| json!({})),
                    "schema": { "fields": compact_save_fields(schema.get("fields")) },
                }))
            }
        }
        "write" => {
            require_confirm(args)?;
            let values = req_object(args, "values")?.clone();
            let body = json!({ "values": Value::Object(values), "confirm": true });
            if let Some(shard) = shard {
                save_config::put_shard(state, &cluster, &shard, &body).map_err(api_err)
            } else {
                save_config::put_cluster(state, &cluster, &body).map_err(api_err)
            }
        }
        other => Err(format!("op 只能是 read|write（实际 {other}）")),
    }
}

fn tool_config(state: &AppState, args: &Value) -> ToolResult {
    let op = req_str(args, "op")?;
    match op.as_str() {
        "read" => {
            let values = config_api::values(state).map_err(api_err)?;
            let schema = config_api::schema(state);
            Ok(json!({
                "path": values.get("path").cloned().unwrap_or(Value::Null),
                "exists": values.get("exists").cloned().unwrap_or(json!(false)),
                "values": values.get("values").cloned().unwrap_or_else(|| json!({})),
                "schema": { "fields": compact_config_fields(schema.get("fields")) },
            }))
        }
        "write" => {
            require_confirm(args)?;
            let values = req_object(args, "values")?.clone();
            config_api::put(state, &json!({ "values": Value::Object(values) })).map_err(api_err)
        }
        other => Err(format!("op 只能是 read|write（实际 {other}）")),
    }
}

fn tool_schedules(state: &AppState, args: &Value) -> ToolResult {
    let op = req_str(args, "op")?;
    match op.as_str() {
        "list" => Ok(state.scheduler.list()),
        "create" => {
            require_confirm(args)?;
            let schedule = args
                .get("schedule")
                .ok_or_else(|| "缺少参数: schedule".to_string())?;
            if !schedule.is_object() {
                return Err("参数 schedule 必须是对象".into());
            }
            state.scheduler.create(schedule).map_err(api_err)
        }
        "run" => {
            require_confirm(args)?;
            let id = req_str(args, "id")?;
            state.scheduler.run_now(state, &id).map_err(api_err)
        }
        "delete" => {
            require_confirm(args)?;
            let id = req_str(args, "id")?;
            state.scheduler.delete(&id).map_err(api_err)
        }
        other => Err(format!(
            "op 只能是 list|create|run|delete（实际 {other}）"
        )),
    }
}

fn tool_dev_projects(state: &AppState, args: &Value) -> ToolResult {
    let op = req_str(args, "op")?;
    match op.as_str() {
        "list" => dev::list(state).map_err(api_err),
        "create" => {
            require_confirm(args)?;
            let name = req_str(args, "name")?;
            let mut body = args.clone();
            body["folder"] = json!(name);
            let (_status, value) = dev::create(state, &body).map_err(api_err)?;
            Ok(value)
        }
        "update" => {
            require_confirm(args)?;
            let folder = req_str(args, "folder")?;
            dev::update(state, &folder, args).map_err(api_err)
        }
        other => Err(format!("op 只能是 list|create|update（实际 {other}）")),
    }
}

fn tool_dev_files(state: &AppState, args: &Value) -> ToolResult {
    let op = req_str(args, "op")?;
    let folder = req_str(args, "folder")?;
    match op.as_str() {
        "list" => dev::files(state, &folder).map_err(api_err),
        "read" => {
            let path = req_str(args, "path")?;
            dev::read(state, &folder, &path).map_err(api_err)
        }
        "write" => {
            require_confirm(args)?;
            let path = req_str(args, "path")?;
            let content = req_str(args, "content")?;
            dev::write(
                state,
                &folder,
                &json!({ "path": path, "content": content }),
            )
            .map_err(api_err)
        }
        "add_template" => {
            require_confirm(args)?;
            let template = req_str(args, "template")?;
            let mut body = json!({ "template": template });
            if let Some(name) = opt_str(args, "name")?.filter(|text| !text.trim().is_empty()) {
                body["name"] = json!(name);
            }
            dev::add_template(state, &folder, &body).map_err(api_err)
        }
        "mkdir" => {
            require_confirm(args)?;
            let path = req_str(args, "path")?;
            dev::mkdir(state, &folder, &json!({ "path": path })).map_err(api_err)
        }
        other => Err(format!(
            "op 只能是 list|read|write|add_template|mkdir（实际 {other}）"
        )),
    }
}

fn tool_dev_apply(state: &AppState, args: &Value) -> ToolResult {
    require_confirm(args)?;
    let folder = req_str(args, "folder")?;
    let mut body = json!({ "folder": folder });
    if let Some(cluster) = opt_str(args, "cluster")?.filter(|text| !text.trim().is_empty()) {
        body["cluster"] = json!(cluster);
    }
    if let Some(shard) = opt_str(args, "shard")?.filter(|text| !text.trim().is_empty()) {
        body["shard"] = json!(shard);
    }
    dev::apply(state, &body).map_err(api_err)
}

fn compact_save_fields(fields: Option<&Value>) -> Vec<Value> {
    compact_fields(
        fields,
        &[
            "key", "section", "type", "default", "label", "edit", "restart", "danger", "options",
            "range",
        ],
    )
}

fn compact_config_fields(fields: Option<&Value>) -> Vec<Value> {
    compact_fields(
        fields,
        &[
            "key", "type", "default", "label", "restart", "path", "options", "range",
        ],
    )
}

fn compact_fields(fields: Option<&Value>, keys: &[&str]) -> Vec<Value> {
    fields
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .map(|field| {
                    let mut out = Map::new();
                    for key in keys {
                        if let Some(value) = field.get(*key) {
                            out.insert((*key).to_string(), value.clone());
                        }
                    }
                    Value::Object(out)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn confirm_schema() -> Value {
    json!({
        "type": "boolean",
        "description": "危险操作必须显式设为 true 才会执行",
    })
}

fn object_schema(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
    })
}

fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "dst_status",
            "description": "只读：合并服务状态、连接信息、系统资源与控制台 shard 列表。",
            "inputSchema": object_schema(json!({}), &[]),
        }),
        json!({
            "name": "dst_metrics",
            "description": "只读：返回最近指标摘要（点数、各 shard 最新 CPU/RSS、最近样本与 Tick 最新 p50/p95/p99/n）。",
            "inputSchema": object_schema(json!({
                "window_s": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 600,
                    "default": 60,
                    "description": "时间窗口秒数（默认 60，clamp 1..=600）",
                },
                "shard": { "type": "string", "description": "只取指定 shard" },
            }), &[]),
        }),
        json!({
            "name": "dst_diagnose",
            "description": "只读：doctor 摘要（ok/warn/fail 与逐行检查）与 install 状态摘要。",
            "inputSchema": object_schema(json!({
                "refresh": { "type": "boolean", "default": false, "description": "跳过缓存重新检查" },
            }), &[]),
        }),
        json!({
            "name": "dst_logs",
            "description": "只读：读取指定 shard 最近日志，可选子串过滤。",
            "inputSchema": object_schema(json!({
                "shard": { "type": "string", "description": "shard 名" },
                "lines": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 500,
                    "default": 100,
                    "description": "返回最近行数（默认 100，clamp 1..=500）",
                },
                "search": { "type": "string", "description": "可选子串过滤" },
            }), &["shard"]),
        }),
        json!({
            "name": "dst_items",
            "description": "只读：搜索物品目录，返回精简条目与命中总数。",
            "inputSchema": object_schema(json!({
                "query": { "type": "string", "description": "按 prefab/英文名/中文名过滤" },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 100,
                    "default": 20,
                    "description": "最多返回条数（默认 20，max 100）",
                },
            }), &[]),
        }),
        json!({
            "name": "dst_server_start",
            "description": "启动受控专服（未运行时）或追加缺失 shard（运行中）；启动不需要 confirm。",
            "inputSchema": object_schema(json!({
                "shards": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "要启动/追加的 shard 列表；缺省全部",
                },
                "vm": {
                    "type": "string",
                    "enum": ["jit", "puc"],
                    "description": "VM 类型；缺省沿用配置",
                },
            }), &[]),
        }),
        json!({
            "name": "dst_server_stop",
            "description": "停止受控专服（缺省全部；含 master 则全停）。危险操作：必须显式确认 confirm=true。",
            "inputSchema": object_schema(json!({
                "shards": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "要停止的 shard 列表；缺省全部",
                },
                "graceful": { "type": "boolean", "default": true, "description": "是否优雅停止" },
                "timeout_s": { "type": "number", "default": 10, "description": "等待超时秒数" },
                "confirm": confirm_schema(),
            }), &["confirm"]),
        }),
        json!({
            "name": "dst_console_exec",
            "description": "向专服控制台发送一行 Lua。危险写操作：必须显式确认 confirm=true。",
            "inputSchema": object_schema(json!({
                "shard": { "type": "string", "default": "master", "description": "目标 shard（缺省 master）" },
                "command": { "type": "string", "description": "要发送的 Lua 文本" },
                "wait": { "type": "boolean", "default": false, "description": "是否等待控制台新输出" },
                "marker": { "type": "boolean", "default": false, "description": "为 true 时等待输出（等同 wait）" },
                "timeout_ms": { "type": "number", "default": 5000, "description": "等待超时毫秒数" },
                "confirm": confirm_schema(),
            }), &["command", "confirm"]),
        }),
        json!({
            "name": "dst_players_list",
            "description": "只读：通过控制台查询在线玩家。",
            "inputSchema": object_schema(json!({
                "shard": { "type": "string", "description": "只查指定 shard" },
            }), &[]),
        }),
        json!({
            "name": "dst_player_action",
            "description": "玩家操作：give 发物品、kick 踢人。危险操作：必须显式确认 confirm=true。",
            "inputSchema": object_schema(json!({
                "action": { "type": "string", "enum": ["give", "kick"], "description": "操作类型" },
                "player": { "type": "string", "description": "玩家 userid" },
                "item": { "type": "string", "description": "give 时的物品 prefab" },
                "amount": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 64,
                    "default": 1,
                    "description": "give 数量（缺省 1）",
                },
                "reason": { "type": "string", "description": "可选原因" },
                "confirm": confirm_schema(),
            }), &["action", "player", "confirm"]),
        }),
        json!({
            "name": "dst_mods_list",
            "description": "只读：列出已安装模组与 setup 登记（dstjit mod list --json）。",
            "inputSchema": object_schema(json!({}), &[]),
        }),
        json!({
            "name": "dst_mods_search",
            "description": "只读：搜索本地/创意工坊模组（dstjit mod search --json）。",
            "inputSchema": object_schema(json!({
                "query": { "type": "string", "description": "搜索关键字" },
                "local_only": { "type": "boolean", "default": false, "description": "只搜本地" },
            }), &["query"]),
        }),
        json!({
            "name": "dst_mod_install",
            "description": "异步安装/下载工坊模组（复用现有 dstjit mod add 任务）。危险操作：必须显式确认 confirm=true。",
            "inputSchema": object_schema(json!({
                "ids": {
                    "type": "array",
                    "items": { "type": "string" },
                    "minItems": 1,
                    "description": "modid 或创意工坊 URL 列表",
                },
                "enable": { "type": "boolean", "default": false, "description": "同时写入 modoverrides 启用" },
                "cluster": { "type": "string", "description": "enable 时指定 cluster（缺省当前存档）" },
                "shard": { "type": "string", "description": "enable 时的 shard 选择（all/master/具体名）" },
                "confirm": confirm_schema(),
            }), &["ids", "confirm"]),
        }),
        json!({
            "name": "dst_mod_remove",
            "description": "删除本地模组与 setup 登记（dstjit mod remove --json）。危险操作：必须显式确认 confirm=true。",
            "inputSchema": object_schema(json!({
                "id": { "type": "string", "description": "modid" },
                "purge_overrides": { "type": "boolean", "default": false, "description": "同时清理 modoverrides.lua" },
                "shard": { "type": "string", "description": "purge_overrides 时的 shard 选择" },
                "confirm": confirm_schema(),
            }), &["id", "confirm"]),
        }),
        json!({
            "name": "dst_mod_queue",
            "description": "模组下载/更新队列。status 只读；enqueue/cancel/clear 为危险操作，必须显式确认 confirm=true。",
            "inputSchema": object_schema(json!({
                "op": { "type": "string", "enum": ["status", "enqueue", "cancel", "clear"], "description": "队列操作" },
                "action": { "type": "string", "enum": ["download", "update"], "description": "enqueue 时的动作" },
                "ids": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "enqueue 时的 modid 列表",
                },
                "all": { "type": "boolean", "default": false, "description": "enqueue 全部已安装模组" },
                "id": { "type": "string", "description": "cancel 时的 modid" },
                "confirm": confirm_schema(),
            }), &["op"]),
        }),
        json!({
            "name": "dst_mod_check_updates",
            "description": "只读：检查模组更新（复用 /mod-updates 的 CLI 与缓存逻辑）。",
            "inputSchema": object_schema(json!({
                "refresh": { "type": "boolean", "default": false, "description": "跳过缓存重新检查" },
                "cluster": { "type": "string", "description": "存档名；缺省当前应用存档" },
            }), &[]),
        }),
        json!({
            "name": "dst_saves_list",
            "description": "只读：列出存档与当前 active cluster。",
            "inputSchema": object_schema(json!({}), &[]),
        }),
        json!({
            "name": "dst_save_apply",
            "description": "切换应用存档（active cluster）。危险操作：必须显式确认 confirm=true；需停服再启动才生效。",
            "inputSchema": object_schema(json!({
                "cluster": { "type": "string", "description": "存档名（如 Cluster_*）" },
                "confirm": confirm_schema(),
            }), &["cluster", "confirm"]),
        }),
        json!({
            "name": "dst_save_config",
            "description": "读写存档配置（cluster.ini / server.ini）。read 只读；write 合并写入，危险操作必须显式确认 confirm=true。",
            "inputSchema": object_schema(json!({
                "op": { "type": "string", "enum": ["read", "write"], "description": "读写操作" },
                "cluster": { "type": "string", "description": "存档名" },
                "shard": { "type": "string", "description": "写/读 shard 的 server.ini；缺省 cluster.ini" },
                "values": {
                    "type": "object",
                    "description": "write 时要合并写入的字段（只传要改的键）",
                    "additionalProperties": true,
                },
                "confirm": confirm_schema(),
            }), &["op", "cluster"]),
        }),
        json!({
            "name": "dst_config",
            "description": "读写全局 dstjit.json 配置。read 只读；write 为危险操作，必须显式确认 confirm=true。",
            "inputSchema": object_schema(json!({
                "op": { "type": "string", "enum": ["read", "write"], "description": "读写操作" },
                "values": {
                    "type": "object",
                    "description": "write 时要写入的配置键值",
                    "additionalProperties": true,
                },
                "confirm": confirm_schema(),
            }), &["op"]),
        }),
        json!({
            "name": "dst_schedules",
            "description": "定时任务管理。list 只读；create/run/delete 为危险操作，必须显式确认 confirm=true。",
            "inputSchema": object_schema(json!({
                "op": { "type": "string", "enum": ["list", "create", "run", "delete"], "description": "定时任务操作" },
                "id": { "type": "string", "description": "run/delete 时的任务 id" },
                "schedule": {
                    "type": "object",
                    "description": "create 时的任务定义",
                    "properties": {
                        "name": { "type": "string", "description": "任务名称（≤100 字符）" },
                        "cron": { "type": "string", "description": "5 或 6 段 cron 表达式" },
                        "script": { "type": "string", "description": "要发送到控制台的 Lua 脚本（≤8KB）" },
                        "type": { "type": "string", "enum": ["lua"], "description": "任务类型（目前仅 lua）" },
                        "enabled": { "type": "boolean", "description": "是否启用" },
                        "target": {
                            "type": "object",
                            "description": "目标 shard",
                            "properties": { "shard": { "type": "string" } },
                            "required": ["shard"],
                        },
                    },
                    "required": ["name", "cron", "script", "target"],
                },
                "confirm": confirm_schema(),
            }), &["op"]),
        }),
        json!({
            "name": "dst_dev_projects",
            "description": "模组开发工程：list 只读；create/update 为危险操作，必须显式确认 confirm=true。create 时 name 为工程文件夹名，template 缺省 blank。",
            "inputSchema": object_schema(json!({
                "op": { "type": "string", "enum": ["list", "create", "update"], "description": "工程操作" },
                "name": { "type": "string", "description": "create 时的工程文件夹名" },
                "folder": { "type": "string", "description": "update 时的工程文件夹名" },
                "template": {
                    "type": "string",
                    "enum": CREATE_TEMPLATES,
                    "default": "blank",
                    "description": "create 时的模板（缺省 blank）",
                },
                "description": { "type": "string", "description": "模组描述" },
                "author": { "type": "string", "description": "作者" },
                "version": { "type": "string", "description": "版本" },
                "type": {
                    "type": "string",
                    "enum": ["all_clients", "server_only"],
                    "description": "客户端可见性类型",
                },
                "prefab_name": { "type": "string", "description": "prefab 模板的 prefab 名" },
                "widget_name": { "type": "string", "description": "ui 模板的 widget 名" },
                "char_name": { "type": "string", "description": "character 模板的角色名" },
                "confirm": confirm_schema(),
            }), &["op"]),
        }),
        json!({
            "name": "dst_dev_files",
            "description": "模组开发工程文件：list/read 只读；write/add_template/mkdir 为危险操作，必须显式确认 confirm=true。",
            "inputSchema": object_schema(json!({
                "op": {
                    "type": "string",
                    "enum": ["list", "read", "write", "add_template", "mkdir"],
                    "description": "文件操作",
                },
                "folder": { "type": "string", "description": "开发工程文件夹名" },
                "path": { "type": "string", "description": "工程内相对路径（read/write/mkdir）" },
                "content": { "type": "string", "description": "write 时的文本内容" },
                "template": {
                    "type": "string",
                    "enum": ADD_TEMPLATES,
                    "description": "add_template 时的模板",
                },
                "name": { "type": "string", "description": "add_template 时的文件/模板名" },
                "confirm": confirm_schema(),
            }), &["op", "folder"]),
        }),
        json!({
            "name": "dst_dev_apply",
            "description": "把开发工程同步到 mods/ 并可合并 modoverrides。危险操作：必须显式确认 confirm=true。",
            "inputSchema": object_schema(json!({
                "folder": { "type": "string", "description": "开发工程文件夹名" },
                "cluster": { "type": "string", "description": "可选 cluster 名或目录" },
                "shard": { "type": "string", "description": "all|master|具体 shard 名" },
                "confirm": confirm_schema(),
            }), &["folder", "confirm"]),
        }),
    ]
}
