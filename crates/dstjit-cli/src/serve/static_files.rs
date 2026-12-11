//! 静态托管：`--static-dir` 指向前端 `dist`；未构建时 `/` 返回 200 纯文本。

use std::path::{Component, Path, PathBuf};

use axum::body::Body;
use axum::extract::State;
use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};

use crate::serve::state::AppState;

const NOT_BUILT: &str = "前端未构建\n";

pub async fn index(State(state): State<AppState>) -> Response {
    let index = state
        .static_dir
        .as_ref()
        .map(|dir| dir.join("index.html"))
        .filter(|path| path.is_file());
    match index {
        Some(path) => match std::fs::read(&path) {
            Ok(bytes) => response_with_type("html", bytes),
            Err(_) => text(StatusCode::OK, NOT_BUILT),
        },
        None => text(StatusCode::OK, NOT_BUILT),
    }
}

pub async fn fallback(State(state): State<AppState>, uri: Uri) -> Response {
    if uri.path().starts_with("/api/") {
        return text(StatusCode::NOT_FOUND, "not found\n");
    }
    let Some(root) = state.static_dir.as_ref() else {
        return text(StatusCode::NOT_FOUND, "not found\n");
    };
    let Some(relative) = safe_relative(uri.path()) else {
        return text(StatusCode::NOT_FOUND, "not found\n");
    };
    let path = root.join(relative);
    if !path.is_file() {
        return text(StatusCode::NOT_FOUND, "not found\n");
    }
    match std::fs::read(&path) {
        Ok(bytes) => response_with_type(&extension(&path), bytes),
        Err(_) => text(StatusCode::NOT_FOUND, "not found\n"),
    }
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

fn response_with_type(kind: &str, bytes: Vec<u8>) -> Response {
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
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, content_type)],
        Body::from(bytes),
    )
        .into_response()
}

fn text(status: StatusCode, body: &str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        body.to_string(),
    )
        .into_response()
}
