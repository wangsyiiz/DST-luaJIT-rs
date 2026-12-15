//! Git Smart HTTP：`/git/{*path}` → `git http-backend`（CGI）。
//!
//! 鉴权在进入 git 之前完成（Basic 的 user/password 或 Bearer）；请求体流式
//! 写入子进程 stdin，响应按 CGI header/body 原样返回（二进制安全）。

use std::future::poll_fn;
use std::pin::Pin;
use std::process::Stdio;
use std::task::Poll;

use axum::Json;
use axum::body::{Body, Bytes, HttpBody};
use axum::extract::{OriginalUri, Path as AxumPath, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::serve::error::ApiError;
use crate::serve::state::AppState;
use crate::serve::tokens::{self, AuthResult};

/// `/git/...` 请求体上限：允许数十 MB 的 clone/push pack。
pub const MAX_BODY_BYTES: usize = 256 * 1024 * 1024;

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Basic realm=\"dstjit\"")],
        Json(json!({ "error": "未认证或 token 无效" })),
    )
        .into_response()
}

fn validate_path(path: &str) -> Result<(), ApiError> {
    if path.is_empty() {
        return Err(ApiError::bad_request("git 路径为空"));
    }
    if path.contains('\0') || path.contains('\\') {
        return Err(ApiError::bad_request("git 路径包含非法字符"));
    }
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(ApiError::bad_request("git 路径不能包含 .、.. 或空段"));
        }
    }
    Ok(())
}

async fn next_data(body: &mut Body) -> Option<Result<Bytes, axum::Error>> {
    poll_fn(|cx| {
        let mut pinned = Pin::new(&mut *body);
        loop {
            match pinned.as_mut().poll_frame(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(None) => return Poll::Ready(None),
                Poll::Ready(Some(Ok(frame))) => {
                    if let Ok(data) = frame.into_data() {
                        return Poll::Ready(Some(Ok(data)));
                    }
                }
                Poll::Ready(Some(Err(error))) => return Poll::Ready(Some(Err(error))),
            }
        }
    })
    .await
}

pub async fn handle(
    State(state): State<AppState>,
    AxumPath(path): AxumPath<String>,
    OriginalUri(uri): OriginalUri,
    method: Method,
    headers: HeaderMap,
    mut body: Body,
) -> Response {
    // 先鉴权：失败时不触发任何 git 子进程。
    let remote_user = match tokens::authenticate(&state.dir, &headers) {
        Ok(AuthResult::Authenticated { user }) => user,
        Ok(AuthResult::Unauthorized) => return unauthorized(),
        Err(error) => return error.into_response(),
    };
    if let Err(error) = validate_path(&path) {
        return error.into_response();
    }

    let project_root = state.dir.join("dev_mods");
    let path_info = format!("/{path}");
    let query = uri.query().unwrap_or("");
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let content_length = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .map(ToString::to_string)
        .or_else(|| body.size_hint().exact().map(|size| size.to_string()))
        .unwrap_or_default();
    let git_protocol = headers
        .get("git-protocol")
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty());

    let mut command = tokio::process::Command::new("git");
    command
        .arg("http-backend")
        .env("GIT_PROJECT_ROOT", &project_root)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("PATH_INFO", &path_info)
        .env("REQUEST_METHOD", method.as_str())
        .env("QUERY_STRING", query)
        .env("CONTENT_TYPE", content_type)
        .env("CONTENT_LENGTH", &content_length)
        .env("REMOTE_USER", &remote_user)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(protocol) = git_protocol {
        command.env("GIT_PROTOCOL", protocol);
    } else {
        command.env_remove("GIT_PROTOCOL");
    }

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return ApiError::internal(format!(
                "无法启动 git http-backend（需要 PATH 中的 git 与 git-http-backend）: {error}"
            ))
            .into_response();
        }
    };

    let mut stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let stdout_task = tokio::spawn(async move {
        let mut buffer = Vec::new();
        if let Some(mut out) = stdout {
            let _ = out.read_to_end(&mut buffer).await;
        }
        buffer
    });
    let stderr_task = tokio::spawn(async move {
        let mut buffer = Vec::new();
        if let Some(mut err) = stderr {
            let _ = err.read_to_end(&mut buffer).await;
        }
        buffer
    });

    let mut write_error: Option<String> = None;
    let mut too_large = false;
    let mut total = 0usize;
    if let Some(mut input) = stdin.take() {
        loop {
            match next_data(&mut body).await {
                None => break,
                Some(Ok(chunk)) => {
                    total = total.saturating_add(chunk.len());
                    if total > MAX_BODY_BYTES {
                        too_large = true;
                        break;
                    }
                    if let Err(error) = input.write_all(&chunk).await {
                        write_error = Some(format!("写入 git http-backend stdin 失败: {error}"));
                        break;
                    }
                }
                Some(Err(error)) => {
                    write_error = Some(format!("读取请求体失败: {error}"));
                    break;
                }
            }
        }
        let _ = input.shutdown().await;
    }

    if too_large {
        let _ = child.kill().await;
        let _ = child.wait().await;
        let _ = stdout_task.await;
        let _ = stderr_task.await;
        return ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("请求体超过 {}MB 上限", MAX_BODY_BYTES / 1024 / 1024),
        )
        .into_response();
    }

    let wait_status = child.wait().await;
    let stdout = stdout_task.await.unwrap_or_default();
    let stderr = stderr_task.await.unwrap_or_default();
    let exit_code = wait_status.as_ref().ok().and_then(|status| status.code());

    if let Some((status, headers, body_bytes)) = parse_cgi(&stdout) {
        let mut builder = Response::builder().status(status);
        for (name, value) in headers {
            builder = builder.header(name, value);
        }
        return builder
            .body(Body::from(Bytes::from(body_bytes)))
            .unwrap_or_else(|error| {
                ApiError::internal(format!("构建 git 响应失败: {error}")).into_response()
            });
    }

    let stderr_text = String::from_utf8_lossy(&stderr).trim().to_string();
    let mut detail = if stderr_text.is_empty() {
        format!("git http-backend 退出码 {:?}", exit_code)
    } else {
        format!("git http-backend 退出码 {:?}: {stderr_text}", exit_code)
    };
    if let Some(error) = write_error {
        detail.push_str(&format!("；{error}"));
    }
    ApiError::internal(format!(
        "git http-backend 未返回有效 CGI 响应（需要 git-http-backend）: {detail}"
    ))
    .into_response()
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn parse_cgi(output: &[u8]) -> Option<(StatusCode, Vec<(HeaderName, HeaderValue)>, Vec<u8>)> {
    let crlf = find_subslice(output, b"\r\n\r\n").map(|pos| (pos, pos + 4));
    let lf = find_subslice(output, b"\n\n").map(|pos| (pos, pos + 2));
    let (header_end, body_start) = match (crlf, lf) {
        (Some(a), Some(b)) => {
            if a.0 <= b.0 {
                a
            } else {
                b
            }
        }
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => return None,
    };
    let header_text = std::str::from_utf8(&output[..header_end]).ok()?;
    let mut status = StatusCode::OK;
    let mut headers = Vec::new();
    for line in header_text.split('\n') {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        let (name, value) = line.split_once(':')?;
        let name = name.trim();
        let value = value.trim();
        if name.eq_ignore_ascii_case("Status") {
            let code = value.split_whitespace().next()?.parse::<u16>().ok()?;
            status = StatusCode::from_u16(code).ok()?;
            continue;
        }
        if name.eq_ignore_ascii_case("Content-Length") {
            continue;
        }
        let Ok(header_name) = HeaderName::from_bytes(name.as_bytes()) else {
            continue;
        };
        let Ok(header_value) = HeaderValue::from_bytes(value.as_bytes()) else {
            continue;
        };
        headers.push((header_name, header_value));
    }
    Some((status, headers, output[body_start..].to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_crlf_cgi_response() {
        let raw = b"Status: 200 OK\r\nContent-Type: application/x-git-upload-pack-advertisement\r\n\r\n001e# service=git-upload-pack\n";
        let (status, headers, body) = parse_cgi(raw).unwrap();
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers.len(), 1);
        assert_eq!(body, b"001e# service=git-upload-pack\n");
    }

    #[test]
    fn parses_status_and_binary_body() {
        let mut raw = b"Status: 404 Not Found\nContent-Type: text/plain\n\n".to_vec();
        raw.extend_from_slice(&[0, 1, 2, 255]);
        let (status, _, body) = parse_cgi(&raw).unwrap();
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body, vec![0, 1, 2, 255]);
    }

    #[test]
    fn path_validation_rejects_traversal() {
        assert!(validate_path("demo/info/refs").is_ok());
        assert!(validate_path("../etc/passwd").is_err());
        assert!(validate_path("demo/../../x").is_err());
        assert!(validate_path("demo//info").is_err());
        assert!(validate_path("").is_err());
        assert!(validate_path("demo/a\\b").is_err());
    }
}
