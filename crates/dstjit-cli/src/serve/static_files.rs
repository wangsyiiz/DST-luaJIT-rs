//! 静态托管：`--static-dir` 指向前端 `dist`；未构建时 `/` 返回 200 纯文本。

use std::path::{Component, Path, PathBuf};

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};

use crate::serve::state::AppState;

const NOT_BUILT: &str = "前端未构建\n";
const NO_STORE: &str = "no-store";
const IMMUTABLE: &str = "public, max-age=31536000, immutable";
const SHORT_CACHE: &str = "public, max-age=300";

#[derive(Clone, Copy)]
enum CachePolicy {
    NoStore,
    Immutable,
    Short,
}

pub async fn index(State(state): State<AppState>) -> Response {
    let index = state
        .static_dir
        .as_ref()
        .map(|dir| dir.join("index.html"))
        .filter(|path| path.is_file());
    match index {
        Some(path) => match std::fs::read(&path) {
            Ok(bytes) => response_with_type("html", bytes, CachePolicy::NoStore),
            Err(_) => text(StatusCode::OK, NOT_BUILT, CachePolicy::NoStore),
        },
        None => text(StatusCode::OK, NOT_BUILT, CachePolicy::NoStore),
    }
}

pub async fn fallback(State(state): State<AppState>, uri: Uri) -> Response {
    if uri.path().starts_with("/api/") {
        return text(StatusCode::NOT_FOUND, "not found\n", CachePolicy::NoStore);
    }
    let Some(root) = state.static_dir.as_ref() else {
        return text(StatusCode::NOT_FOUND, "not found\n", CachePolicy::NoStore);
    };
    let Some(relative) = safe_relative(uri.path()) else {
        return text(StatusCode::NOT_FOUND, "not found\n", CachePolicy::NoStore);
    };
    let path = root.join(relative);
    if !path.is_file() {
        return text(StatusCode::NOT_FOUND, "not found\n", CachePolicy::NoStore);
    }
    match std::fs::read(&path) {
        Ok(bytes) => {
            let policy = if is_hashed_asset(&path) {
                CachePolicy::Immutable
            } else {
                CachePolicy::Short
            };
            response_with_type(&extension(&path), bytes, policy)
        }
        Err(_) => text(StatusCode::NOT_FOUND, "not found\n", CachePolicy::NoStore),
    }
}

/// `/assets/*` 或文件名里带 8+ 位十六进制内容哈希 → 长缓存。
fn is_hashed_asset(path: &Path) -> bool {
    if path
        .components()
        .any(|component| matches!(component, Component::Normal(name) if name == "assets"))
    {
        return true;
    }
    let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
        return false;
    };
    stem.split(|ch: char| !ch.is_ascii_hexdigit())
        .any(|run| run.len() >= 8)
}

/// 只接受普通相对路径，拒绝 `..` / 绝对路径 / 前缀。
fn safe_relative(path: &str) -> Option<PathBuf> {
    let trimmed = path.trim_start_matches('/');
    let mut out = PathBuf::new();
    for component in Path::new(trimmed).components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn response_with_type(kind: &str, bytes: Vec<u8>, policy: CachePolicy) -> Response {
    let content_type = match kind {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "wasm" => "application/wasm",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "ico" => "image/x-icon",
        "map" => "application/json; charset=utf-8",
        _ => "application/octet-stream",
    };
    let response = (
        StatusCode::OK,
        [(header::CONTENT_TYPE, content_type)],
        Body::from(bytes),
    )
        .into_response();
    with_cache(response, policy)
}

fn text(status: StatusCode, body: &str, policy: CachePolicy) -> Response {
    let response = (
        status,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        body.to_string(),
    )
        .into_response();
    with_cache(response, policy)
}

fn with_cache(mut response: Response, policy: CachePolicy) -> Response {
    let value = match policy {
        CachePolicy::NoStore => NO_STORE,
        CachePolicy::Immutable => IMMUTABLE,
        CachePolicy::Short => SHORT_CACHE,
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(value));
    if matches!(policy, CachePolicy::NoStore) {
        response
            .headers_mut()
            .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
    response
}
