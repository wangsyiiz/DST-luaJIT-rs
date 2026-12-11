//! JSON API 路由与 handler。

use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

use crate::serve::error::ApiError;
use crate::serve::process::{self, StartRequest};
use crate::serve::state::{AppState, Router as StateRouter, Sample};
use crate::serve::{mods, plugins, static_files};

pub fn router() -> StateRouter {
    Router::new()
        .route("/api/health", get(health))
        .route("/api/state", get(state))
        .route("/api/metrics", get(metrics))
        .route("/api/server/start", post(start))
        .route("/api/server/stop", post(stop))
        .route("/api/logs", get(logs))
        .route("/api/mods", get(list_mods))
        .route("/api/mods/add", post(add_mod))
        .route("/api/mods/{id}", delete(delete_mod))
        .route("/api/plugins", get(list_plugins))
        .route("/", get(static_files::index))
        .fallback(static_files::fallback)
}

async fn health(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "ok": true,
        "version": env!("CARGO_PKG_VERSION"),
        "uptime_s": state.uptime_s(),
    }))
}

async fn state(State(state): State<AppState>) -> Json<Value> {
    Json(state.state_json())
}

async fn metrics(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Json<Value> {
    let window = query
        .get("window")
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(600);
    let samples: Vec<Value> = state
        .metrics_window(window)
        .into_iter()
        .map(Sample::to_json)
        .collect();
    Json(json!({ "samples": samples, "interval_s": 1 }))
}

async fn start(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let request = StartRequest {
        vm: string_field(&body, "vm"),
        shard: string_field(&body, "shard"),
        cluster: string_field(&body, "cluster"),
        skip_sign: body
            .get("skip_sign")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    };
    let state = state.clone();
    let result = tokio::task::spawn_blocking(move || process::start(&state, request))
        .await
        .map_err(|e| ApiError::internal(format!("start 任务失败: {e}")))??;
    Ok(Json(result))
}

async fn stop(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let graceful = body
        .get("graceful")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let timeout_s = body
        .get("timeout_s")
        .and_then(Value::as_f64)
        .unwrap_or(10.0);
    let state = state.clone();
    let result = tokio::task::spawn_blocking(move || process::stop(&state, graceful, timeout_s))
        .await
        .map_err(|e| ApiError::internal(format!("stop 任务失败: {e}")))??;
    Ok(Json(result))
}

async fn logs(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let shard = query
        .get("shard")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ApiError::bad_request("缺少 shard 参数"))?;
    let count = query
        .get("lines")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(200)
        .clamp(1, 10_000);
    let cluster = state
        .last_cluster_name()
        .ok_or_else(|| ApiError::bad_request("尚无 cluster 信息（先 start 一次）"))?;
    let path = state.log_path(&cluster, shard);
    let lines = tail_lines(&path, count);
    Ok(Json(json!({ "lines": lines })))
}

async fn list_mods(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(mods::list(&state)?))
}

async fn add_mod(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(mods::add(&state, &body)?))
}

async fn delete_mod(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(mods::delete(&state, &id, &query)?))
}

async fn list_plugins() -> Json<Value> {
    Json(json!({ "plugins": plugins::names() }))
}

fn string_field(body: &Value, key: &str) -> Option<String> {
    body.get(key)
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

fn tail_lines(path: &std::path::Path, count: usize) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut lines: Vec<String> = text.lines().map(ToString::to_string).collect();
    if lines.len() > count {
        lines.drain(..lines.len() - count);
    }
    lines
}
