//! 静态托管：默认托管构建期内嵌的前端；`--static-dir` 可覆盖为磁盘目录；
//! 未嵌入且未传 `--static-dir` 时 `/` 返回 200 纯文本。

use std::path::{Component, Path, PathBuf};

use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};

use crate::serve::state::AppState;

const NOT_BUILT: &str = "前端未构建\n";
const NO_STORE: &str = "no-store";
const IMMUTABLE: &str = "public, max-age=31536000, immutable";
const SHORT_CACHE: &str = "public, max-age=300";

include!(concat!(env!("OUT_DIR"), "/web_assets.rs"));

#[derive(Clone, Copy)]
enum CachePolicy {
    NoStore,
    Immutable,
    Short,
}

pub async fn index(State(state): State<AppState>) -> Response {
    if let Some(root) = state.static_dir.as_ref() {
        let path = root.join("index.html");
        if !path.is_file() {
            return text(StatusCode::OK, NOT_BUILT, CachePolicy::NoStore);
        }
        return match std::fs::read(&path) {
            Ok(bytes) => response_with_type("html", bytes, CachePolicy::NoStore),
            Err(_) => text(StatusCode::OK, NOT_BUILT, CachePolicy::NoStore),
        };
    }
    match embedded("index.html") {
        Some(bytes) => response_with_type("html", bytes, CachePolicy::NoStore),
        None => text(StatusCode::OK, NOT_BUILT, CachePolicy::NoStore),
    }
}

pub async fn fallback(State(state): State<AppState>, uri: Uri) -> Response {
    if uri.path().starts_with("/api/") {
        return not_found();
    }
    let Some(relative) = safe_relative(uri.path()) else {
        return not_found();
    };
    if let Some(root) = state.static_dir.as_ref() {
        let path = root.join(&relative);
        if !path.is_file() {
            return not_found();
        }
        return match std::fs::read(&path) {
            Ok(bytes) => response_with_type(&extension(&path), bytes, cache_policy(&path)),
            Err(_) => not_found(),
        };
    }
    let key = path_key(&relative);
    let Some(bytes) = embedded(&key) else {
        return not_found();
    };
    response_with_type(&extension(&relative), bytes, cache_policy(&relative))
}

fn embedded(relative: &str) -> Option<&'static [u8]> {
    EMBEDDED_FILES
        .binary_search_by(|(path, _)| (*path).cmp(relative))
        .ok()
        .map(|index| EMBEDDED_FILES[index].1)
}

fn path_key(path: &Path) -> String {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn cache_policy(path: &Path) -> CachePolicy {
    if is_hashed_asset(path) {
        CachePolicy::Immutable
    } else {
        CachePolicy::Short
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

fn response_with_type<B: IntoResponse>(kind: &str, body: B, policy: CachePolicy) -> Response {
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
    let response = (StatusCode::OK, [(header::CONTENT_TYPE, content_type)], body).into_response();
    with_cache(response, policy)
}

fn not_found() -> Response {
    text(StatusCode::NOT_FOUND, "not found\n", CachePolicy::NoStore)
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
