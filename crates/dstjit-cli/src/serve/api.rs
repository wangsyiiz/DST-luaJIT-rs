//! JSON API 路由与 handler。

use std::collections::HashMap;

use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, delete, get, patch, post, put};
use axum::{Json, Router};
use serde_json::{Value, json};

use crate::serve::error::ApiError;
use crate::serve::process::{self, StartRequest};
use crate::serve::state::{AppState, Router as StateRouter, Sample};
use crate::serve::{
    config_api, connect, console, dev, git_config, git_http, install, items, mcp, mod_icons,
    log_struct, mod_options, modqueue, mods, mod_updates, players, plugins, save_config, saves,
    scheduler, static_files, system, tokens, upload,
};

pub fn router(mcp_enabled: bool, git_enabled: bool) -> StateRouter {
    let router = Router::new()
        .route("/api/health", get(health))
        .route("/api/system", get(system_info))
        .route("/api/state", get(state))
        .route("/api/tick", get(tick))
        .route("/api/metrics", get(metrics))
        .route("/api/doctor", get(doctor))
        .route("/api/install", get(install_status))
        .route("/api/server/start", post(start))
        .route("/api/server/stop", post(stop))
        .route("/api/logs", get(logs))
        .route("/api/logs/structured", get(logs_structured))
        .route("/api/logs/range", get(logs_range))
        .route("/api/console/shards", get(console_shards))
        .route("/api/console/cmd", post(console_cmd))
        .route("/api/mods", get(list_mods))
        .route("/api/mods/add", post(add_mod))
        .route("/api/mods/jobs/{job}", get(mod_job))
        .route(
            "/api/mods/queue",
            get(mod_queue).post(enqueue_mods).delete(clear_mod_queue),
        )
        .route("/api/mods/queue/{id}", delete(cancel_mod_queue))
        .route("/api/mods/{id}/icon", get(mod_icon))
        .route("/api/mods/{id}", delete(delete_mod))
        .route("/api/saves", get(list_saves))
        .route(
            "/api/saves/upload",
            post(upload_save).layer(DefaultBodyLimit::max(upload::MAX_BODY_BYTES)),
        )
        .route("/api/saves/active", get(active_save))
        .route("/api/saves/{cluster}", delete(delete_save))
        .route("/api/saves/{cluster}/apply", post(apply_save))
        .route("/api/saves/{cluster}/schema", get(cluster_schema))
        .route(
            "/api/saves/{cluster}/values",
            get(cluster_values).put(put_cluster_values),
        )
        .route("/api/saves/{cluster}/{shard}/schema", get(shard_schema))
        .route(
            "/api/saves/{cluster}/{shard}/values",
            get(shard_values).put(put_shard_values),
        )
        .route("/api/saves/{cluster}/mods", get(list_save_mods))
        .route("/api/saves/{cluster}/mod-updates", get(save_mod_updates))
        .route("/api/saves/{cluster}/mods/{id}", put(update_save_mod))
        .route("/api/config/schema", get(config_schema))
        .route("/api/config", get(config_values).put(put_config))
        .route("/api/players", get(list_players))
        .route("/api/players/give", post(give_item))
        .route("/api/players/kick", post(kick_player))
        .route("/api/items", get(list_items))
        .route("/api/connect", get(connect_info))
        .route("/api/schedules", get(list_schedules).post(create_schedule))
        .route("/api/schedules/preview", get(preview_schedules))
        .route(
            "/api/schedules/{id}",
            put(update_schedule).delete(delete_schedule),
        )
        .route("/api/schedules/{id}/run", post(run_schedule))
        .route(
            "/api/tokens",
            get(tokens::list_handler).post(tokens::create_handler),
        )
        .route("/api/tokens/{id}", delete(tokens::delete_handler))
        .route(
            "/api/git/global-config",
            get(git_config::get_global).put(git_config::put_global),
        )
        .route("/api/plugins", get(list_plugins))
        .route(
            "/api/dev/projects",
            get(list_dev_projects).post(create_dev_project),
        )
        .route("/api/dev/templates", get(list_dev_templates))
        .route("/api/dev/projects/{folder}", patch(update_dev_project))
        .route(
            "/api/dev/projects/{folder}/templates",
            post(add_dev_template),
        )
        .route("/api/dev/projects/{folder}/dirs", post(create_dev_dir))
        .route("/api/dev/projects/{folder}/files", get(list_dev_files))
        .route(
            "/api/dev/projects/{folder}/file",
            get(read_dev_file).put(write_dev_file),
        )
        .route(
            "/api/dev/projects/{folder}/git-config",
            get(git_config::get_project).put(git_config::put_project),
        )
        .route("/", get(static_files::index))
        .fallback(static_files::fallback);
    let router = if git_enabled {
        router.route(
            "/git/{*path}",
            get(git_http::handle)
                .post(git_http::handle)
                .layer(DefaultBodyLimit::max(git_http::MAX_BODY_BYTES)),
        )
    } else {
        router.route("/git/{*path}", any(git_disabled))
    };
    if mcp_enabled {
        router.route("/mcp", get(mcp::get).post(mcp::post).delete(mcp::delete))
    } else {
        router.route("/mcp", any(mcp_disabled))
    }
}

async fn mcp_disabled() -> ApiError {
    ApiError::not_found("MCP 未启用（使用 dstjit serve --mcp 开启）")
}

async fn git_disabled() -> ApiError {
    ApiError::not_found("Git 服务未启用")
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

async fn tick(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Json<Value> {
    let shard = query.get("shard").filter(|value| !value.is_empty());
    Json(state.tick.value(shard.map(String::as_str)))
}

async fn system_info() -> Json<Value> {
    Json(system::value())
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
        .iter()
        .map(Sample::to_json)
        .collect();
    Json(json!({ "samples": samples, "interval_s": 1 }))
}

async fn doctor(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let refresh = query
        .get("refresh")
        .map(|value| value == "1" || value.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let state = state.clone();
    let result = tokio::task::spawn_blocking(move || crate::serve::doctor::value(&state, refresh))
        .await
        .map_err(|e| ApiError::internal(format!("doctor 任务失败: {e}")))??;
    Ok(Json(result))
}

async fn install_status(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let refresh = query
        .get("refresh")
        .map(|value| value == "1" || value.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let state = state.clone();
    let result = tokio::task::spawn_blocking(move || install::value(&state, refresh))
        .await
        .map_err(|e| ApiError::internal(format!("install 任务失败: {e}")))??;
    Ok(Json(result))
}

async fn start(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let request = StartRequest {
        vm: string_field(&body, "vm"),
        shard: string_field(&body, "shard"),
        shards: shard_list(&body, "shards")?,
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
    let shards = shard_list(&body, "shards")?;
    let state = state.clone();
    let result =
        tokio::task::spawn_blocking(move || process::stop(&state, graceful, timeout_s, shards))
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
    Ok(Json(console::logs_value(&state, shard, count)?))
}

async fn logs_structured(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let shard = query
        .get("shard")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ApiError::bad_request("缺少 shard 参数"))?;
    Ok(Json(log_struct::structured_value(&state, shard)?))
}

async fn logs_range(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let shard = query
        .get("shard")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ApiError::bad_request("缺少 shard 参数"))?;
    let start = query
        .get("start")
        .ok_or_else(|| ApiError::bad_request("缺少 start 参数"))?
        .parse::<usize>()
        .map_err(|_| ApiError::bad_request("start 参数无效"))?;
    if start == 0 {
        return Err(ApiError::bad_request("start 必须 >= 1"));
    }
    let count = match query.get("count") {
        Some(raw) => raw
            .parse::<usize>()
            .map_err(|_| ApiError::bad_request("count 参数无效"))?,
        None => 200,
    }
    .clamp(1, 1000);
    Ok(Json(log_struct::range_value(&state, shard, start, count)?))
}

async fn console_shards(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(console::shards_value(&state)?))
}

async fn console_cmd(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let state = state.clone();
    let result = tokio::task::spawn_blocking(move || console::cmd_value(&state, &body))
        .await
        .map_err(|e| ApiError::internal(format!("console cmd 任务失败: {e}")))??;
    Ok(Json(result))
}

async fn list_mods(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(mods::list(&state)?))
}

async fn add_mod(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let job = mods::start_add(&state, &body)?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "job": job }))))
}

async fn mod_job(
    State(state): State<AppState>,
    Path(job): Path<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(mods::job(&state, &job)?))
}

async fn mod_queue(State(state): State<AppState>) -> Json<Value> {
    Json(state.queue.snapshot())
}

async fn enqueue_mods(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let result = modqueue::enqueue_request(&state, &body)?;
    Ok((StatusCode::ACCEPTED, Json(result)))
}

async fn cancel_mod_queue(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(modqueue::cancel_request(&state, &id)?))
}

async fn clear_mod_queue(State(state): State<AppState>) -> Json<Value> {
    Json(modqueue::clear_request(&state))
}

async fn delete_mod(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(mods::delete(&state, &id, &query)?))
}

async fn mod_icon(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let bytes = mod_icons::icon_bytes(&state, &id)?;
    Ok((StatusCode::OK, [(header::CONTENT_TYPE, "image/png")], bytes).into_response())
}

async fn list_plugins() -> Json<Value> {
    Json(json!({ "plugins": plugins::names() }))
}

async fn list_dev_projects(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(dev::list(&state)?))
}

async fn list_dev_templates(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(dev::templates(&state)?))
}

async fn create_dev_project(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (status, value) = dev::create(&state, &body)?;
    Ok((status, Json(value)))
}

async fn add_dev_template(
    State(state): State<AppState>,
    Path(folder): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(dev::add_template(&state, &folder, &body)?))
}

async fn create_dev_dir(
    State(state): State<AppState>,
    Path(folder): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(dev::mkdir(&state, &folder, &body)?))
}

async fn update_dev_project(
    State(state): State<AppState>,
    Path(folder): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(dev::update(&state, &folder, &body)?))
}

async fn list_dev_files(
    State(state): State<AppState>,
    Path(folder): Path<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(dev::files(&state, &folder)?))
}

async fn read_dev_file(
    State(state): State<AppState>,
    Path(folder): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let path = query
        .get("path")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ApiError::bad_request("缺少 path 参数"))?;
    Ok(Json(dev::read(&state, &folder, path)?))
}

async fn write_dev_file(
    State(state): State<AppState>,
    Path(folder): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(dev::write(&state, &folder, &body)?))
}

async fn list_saves(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(saves::list(&state)?))
}

async fn upload_save(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
    multipart: Multipart,
) -> Result<Json<Value>, ApiError> {
    upload::upload(State(state), Query(query), multipart).await
}

async fn active_save(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(saves::active_json(&state)?))
}

async fn apply_save(
    State(state): State<AppState>,
    Path(cluster): Path<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(saves::apply(&state, &cluster)?))
}

async fn delete_save(
    State(state): State<AppState>,
    Path(cluster): Path<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(saves::delete(&state, &cluster)?))
}

async fn cluster_schema(
    State(state): State<AppState>,
    Path(cluster): Path<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(save_config::cluster_schema(&state, &cluster)?))
}

async fn cluster_values(
    State(state): State<AppState>,
    Path(cluster): Path<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(save_config::cluster_values(&state, &cluster)?))
}

async fn put_cluster_values(
    State(state): State<AppState>,
    Path(cluster): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(save_config::put_cluster(&state, &cluster, &body)?))
}

async fn shard_schema(
    State(state): State<AppState>,
    Path((cluster, shard)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(save_config::shard_schema(&state, &cluster, &shard)?))
}

async fn shard_values(
    State(state): State<AppState>,
    Path((cluster, shard)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(save_config::shard_values(&state, &cluster, &shard)?))
}

async fn put_shard_values(
    State(state): State<AppState>,
    Path((cluster, shard)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(save_config::put_shard(
        &state, &cluster, &shard, &body,
    )?))
}

async fn list_save_mods(
    State(state): State<AppState>,
    Path(cluster): Path<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(mod_options::list(&state, &cluster)?))
}

async fn save_mod_updates(
    State(state): State<AppState>,
    Path(cluster): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let refresh = query
        .get("refresh")
        .map(|value| value == "1" || value.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let state = state.clone();
    let result = tokio::task::spawn_blocking(move || mod_updates::value(&state, &cluster, refresh))
        .await
        .map_err(|e| ApiError::internal(format!("mod-updates 任务失败: {e}")))??;
    Ok(Json(result))
}

async fn update_save_mod(
    State(state): State<AppState>,
    Path((cluster, id)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(mod_options::update(&state, &cluster, &id, &body)?))
}

async fn config_schema(State(state): State<AppState>) -> Json<Value> {
    Json(config_api::schema(&state))
}

async fn config_values(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(config_api::values(&state)?))
}

async fn put_config(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(config_api::put(&state, &body)?))
}

async fn list_players(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let shard = query.get("shard").cloned();
    let state = state.clone();
    let result =
        tokio::task::spawn_blocking(move || players::players_value(&state, shard.as_deref()))
            .await
            .map_err(|e| ApiError::internal(format!("players 任务失败: {e}")))??;
    Ok(Json(result))
}

async fn give_item(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let state = state.clone();
    let result = tokio::task::spawn_blocking(move || players::give_value(&state, &body))
        .await
        .map_err(|e| ApiError::internal(format!("give 任务失败: {e}")))??;
    Ok(Json(result))
}

async fn kick_player(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let state = state.clone();
    let result = tokio::task::spawn_blocking(move || players::kick_value(&state, &body))
        .await
        .map_err(|e| ApiError::internal(format!("kick 任务失败: {e}")))??;
    Ok(Json(result))
}

async fn list_items() -> Result<Json<Value>, ApiError> {
    Ok(Json(items::value()?))
}

async fn connect_info(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(connect::value(&state)?))
}

async fn list_schedules(State(state): State<AppState>) -> Json<Value> {
    Json(state.scheduler.list())
}

async fn create_schedule(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(state.scheduler.create(&body)?))
}

async fn update_schedule(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(state.scheduler.update(&id, &body)?))
}

async fn delete_schedule(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(state.scheduler.delete(&id)?))
}

async fn run_schedule(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let state = state.clone();
    let result = tokio::task::spawn_blocking(move || state.scheduler.run_now(&state, &id))
        .await
        .map_err(|e| ApiError::internal(format!("run schedule task failed: {e}")))??;
    Ok(Json(result))
}

async fn preview_schedules(
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let cron = query.get("cron").map(String::as_str).unwrap_or("");
    let count = match query.get("count") {
        None => 3,
        Some(value) => value
            .parse::<usize>()
            .map_err(|_| ApiError::bad_request("count must be an integer"))?,
    };
    Ok(Json(scheduler::Scheduler::preview(cron, count)?))
}

fn string_field(body: &Value, key: &str) -> Option<String> {
    body.get(key)
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

fn shard_list(body: &Value, key: &str) -> Result<Option<Vec<String>>, ApiError> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            let mut names = Vec::with_capacity(items.len());
            for item in items {
                let name = item
                    .as_str()
                    .ok_or_else(|| ApiError::bad_request(format!("{key} 必须是字符串数组")))?;
                names.push(name.to_string());
            }
            Ok(Some(names))
        }
        Some(_) => Err(ApiError::bad_request(format!("{key} 必须是字符串数组"))),
    }
}
