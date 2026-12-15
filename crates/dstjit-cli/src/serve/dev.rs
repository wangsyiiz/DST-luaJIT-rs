//! 模组开发 API：只做输入校验与 `dstjit dev` 子进程封装，不直接写文件。

use axum::http::StatusCode;
use serde_json::Value;

use crate::serve::cli;
use crate::serve::cli::CliRun;
use crate::serve::error::ApiError;
use crate::serve::git_config;
use crate::serve::state::AppState;
use crate::dev::{ADD_TEMPLATES, CREATE_TEMPLATES};

const MAX_NAME_CHARS: usize = 128;
const MAX_DESCRIPTION_CHARS: usize = 1024;
const MAX_AUTHOR_CHARS: usize = 128;
const MAX_VERSION_CHARS: usize = 32;
const MAX_WRITE_BYTES: usize = 1024 * 1024;
const MAX_TEMPLATE_NAME_CHARS: usize = 64;
const MAX_DIR_PATH_CHARS: usize = 256;
const MAX_DIR_SEGMENT_CHARS: usize = 64;

fn validate_folder(folder: &str) -> Result<(), ApiError> {
    let valid = !folder.is_empty()
        && folder.chars().count() <= 64
        && folder
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if !valid {
        return Err(ApiError::bad_request("folder 必须匹配 [A-Za-z0-9_-]{1,64}"));
    }
    if folder.starts_with("workshop-") {
        return Err(ApiError::bad_request("folder 不能以 workshop- 开头"));
    }
    Ok(())
}

fn validate_rel_path(path: &str) -> Result<(), ApiError> {
    if path.is_empty() {
        return Err(ApiError::bad_request("path 不能为空"));
    }
    if path.contains('\0') {
        return Err(ApiError::bad_request("path 不能包含 NUL 字节"));
    }
    if path.starts_with('/') {
        return Err(ApiError::bad_request("path 必须是工程内相对路径"));
    }
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(ApiError::bad_request("path 不能包含 .、.. 或空段"));
        }
    }
    Ok(())
}

fn validate_dir_path(path: &str) -> Result<(), ApiError> {
    if path.is_empty() {
        return Err(ApiError::bad_request("path 不能为空"));
    }
    if path.chars().count() > MAX_DIR_PATH_CHARS {
        return Err(ApiError::bad_request(format!(
            "path 长度不能超过 {MAX_DIR_PATH_CHARS} 个字符"
        )));
    }
    if path.contains('\0') {
        return Err(ApiError::bad_request("path 不能包含 NUL 字节"));
    }
    if path.contains('\\') {
        return Err(ApiError::bad_request("path 不能包含反斜杠"));
    }
    if path.starts_with('/') {
        return Err(ApiError::bad_request("path 必须是工程内相对路径"));
    }
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(ApiError::bad_request("path 不能包含 .、.. 或空段"));
        }
        if segment.chars().count() > MAX_DIR_SEGMENT_CHARS {
            return Err(ApiError::bad_request(format!(
                "path 每段长度不能超过 {MAX_DIR_SEGMENT_CHARS} 个字符"
            )));
        }
        let valid = segment
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.');
        if !valid {
            return Err(ApiError::bad_request(
                "path 每段只能包含 [A-Za-z0-9_.-]",
            ));
        }
    }
    Ok(())
}

fn validate_template_name(key: &str, value: &str) -> Result<(), ApiError> {
    let valid = !value.is_empty()
        && value.chars().count() <= MAX_TEMPLATE_NAME_CHARS
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if !valid {
        return Err(ApiError::bad_request(format!(
            "{key} 必须匹配 [A-Za-z0-9_-]{{1,{MAX_TEMPLATE_NAME_CHARS}}}"
        )));
    }
    Ok(())
}

fn optional_text(body: &Value, key: &str, max: usize) -> Result<Option<String>, ApiError> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => {
            if text.chars().count() > max {
                return Err(ApiError::bad_request(format!(
                    "{key} 长度不能超过 {max} 个字符"
                )));
            }
            if text.trim().is_empty() {
                Ok(None)
            } else {
                Ok(Some(text.clone()))
            }
        }
        Some(_) => Err(ApiError::bad_request(format!("{key} 必须是字符串"))),
    }
}

fn requested_type(body: &Value) -> Result<&'static str, ApiError> {
    match body.get("type") {
        None | Some(Value::Null) => Ok("all_clients"),
        Some(Value::String(raw)) => match raw.as_str() {
            "all_clients" | "all-clients" | "all" => Ok("all_clients"),
            "server_only" | "server-only" | "server" => Ok("server_only"),
            other => Err(ApiError::bad_request(format!(
                "未知 type: {other}（可选 all_clients / server_only）"
            ))),
        },
        Some(_) => Err(ApiError::bad_request("type 必须是字符串")),
    }
}

fn requested_update_type(body: &Value) -> Result<Option<&'static str>, ApiError> {
    match body.get("type") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => match raw.as_str() {
            "all_clients" | "all-clients" | "all" => Ok(Some("all_clients")),
            "server_only" | "server-only" | "server" => Ok(Some("server_only")),
            other => Err(ApiError::bad_request(format!(
                "未知 type: {other}（可选 all_clients / server_only）"
            ))),
        },
        Some(_) => Err(ApiError::bad_request("type 必须是字符串")),
    }
}

fn patch_text(body: &Value, key: &str, max: usize) -> Result<Option<String>, ApiError> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => {
            if text.chars().count() > max {
                return Err(ApiError::bad_request(format!(
                    "{key} 长度不能超过 {max} 个字符"
                )));
            }
            if text.trim().is_empty() {
                return Err(ApiError::bad_request(format!("{key} 不能为空")));
            }
            Ok(Some(text.clone()))
        }
        Some(_) => Err(ApiError::bad_request(format!("{key} 必须是字符串"))),
    }
}

fn optional_template_name(body: &Value, keys: &[&str]) -> Result<Option<String>, ApiError> {
    for key in keys {
        match body.get(*key) {
            None | Some(Value::Null) => continue,
            Some(Value::String(text)) => {
                if text.trim().is_empty() {
                    continue;
                }
                validate_template_name(key, text)?;
                return Ok(Some(text.clone()));
            }
            Some(_) => {
                return Err(ApiError::bad_request(format!("{key} 必须是字符串")));
            }
        }
    }
    Ok(None)
}

fn requested_create_template(body: &Value) -> Result<&'static str, ApiError> {
    match body.get("template") {
        None | Some(Value::Null) => Ok("blank"),
        Some(Value::String(raw)) if raw.is_empty() => Ok("blank"),
        Some(Value::String(raw)) => CREATE_TEMPLATES
            .iter()
            .find(|id| **id == raw.as_str())
            .copied()
            .ok_or_else(|| {
                ApiError::bad_request(format!(
                    "未知模板: {raw}（可选 {}）",
                    CREATE_TEMPLATES.join(" / ")
                ))
            }),
        Some(_) => Err(ApiError::bad_request("template 必须是字符串")),
    }
}

/// 请求体里的自定义 git 身份：`Some(None)` 表示显式留空（不设 local），
/// `Some(Some(v))` 表示自定义值，`None` 表示未提供（回退 serve 全局配置）。
fn git_identity_override(
    body: &Value,
    keys: &[&str],
    key_label: &str,
    validate: fn(&str) -> Result<String, crate::util::CliError>,
) -> Result<Option<Option<String>>, ApiError> {
    for key in keys {
        match body.get(*key) {
            None => continue,
            Some(Value::Null) => return Ok(Some(None)),
            Some(Value::String(text)) => {
                let value =
                    validate(text).map_err(|error| ApiError::bad_request(error.message))?;
                return Ok(Some(if value.is_empty() { None } else { Some(value) }));
            }
            Some(_) => {
                return Err(ApiError::bad_request(format!(
                    "{key_label} 必须是字符串或 null"
                )));
            }
        }
    }
    Ok(None)
}

fn requested_add_template(body: &Value) -> Result<String, ApiError> {
    let raw = body
        .get("template")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::bad_request("缺少 template（字符串）"))?;
    if !ADD_TEMPLATES.contains(&raw) {
        return Err(ApiError::bad_request(format!(
            "模板 {raw} 不支持 dev add（可选 {}）",
            ADD_TEMPLATES.join(" / ")
        )));
    }
    Ok(raw.to_string())
}

pub fn list(state: &AppState) -> Result<Value, ApiError> {
    let args = vec![
        "dev".to_string(),
        "list".to_string(),
        "--dir".to_string(),
        state.dir.to_string_lossy().into_owned(),
        "--json".to_string(),
    ];
    let run = cli::run(&args, None)?;
    if !run.success {
        return Err(run.failure("dstjit dev list"));
    }
    let value = run.json()?;
    if value.get("projects").and_then(Value::as_array).is_none() {
        return Err(ApiError::internal(
            "dstjit dev list --json 缺少 projects 数组",
        ));
    }
    Ok(value)
}

pub fn templates(state: &AppState) -> Result<Value, ApiError> {
    let args = vec![
        "dev".to_string(),
        "templates".to_string(),
        "--dir".to_string(),
        state.dir.to_string_lossy().into_owned(),
        "--json".to_string(),
    ];
    let run = cli::run(&args, None)?;
    if !run.success {
        return Err(cli_failure(run, "dstjit dev templates"));
    }
    let value = run.json()?;
    if value.get("templates").and_then(Value::as_array).is_none() {
        return Err(ApiError::internal(
            "dstjit dev templates --json 缺少 templates 数组",
        ));
    }
    Ok(value)
}

pub fn create(state: &AppState, body: &Value) -> Result<(StatusCode, Value), ApiError> {
    if !body.is_object() {
        return Err(ApiError::bad_request("请求体必须是 JSON 对象"));
    }
    let folder = body
        .get("folder")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::bad_request("缺少 folder（字符串）"))?;
    validate_folder(folder)?;
    let name = optional_text(body, "name", MAX_NAME_CHARS)?;
    let description = optional_text(body, "description", MAX_DESCRIPTION_CHARS)?;
    let author = optional_text(body, "author", MAX_AUTHOR_CHARS)?;
    let version = optional_text(body, "version", MAX_VERSION_CHARS)?;
    let kind = requested_type(body)?;
    let template = requested_create_template(body)?;
    let prefab_name = optional_template_name(body, &["prefabName", "prefab_name"])?;
    let widget_name = optional_template_name(body, &["widgetName", "widget_name"])?;
    let char_name = optional_template_name(body, &["charName", "char_name"])?;
    let git_name_override = git_identity_override(
        body,
        &["gitName", "git_name"],
        "gitName",
        crate::dev::validate_git_name,
    )?;
    let git_email_override = git_identity_override(
        body,
        &["gitEmail", "git_email"],
        "gitEmail",
        crate::dev::validate_git_email,
    )?;
    let global_git = git_config::global_get(&state.dir)?;
    let global_git_name = global_git["name"].as_str().unwrap_or("").to_string();
    let global_git_email = global_git["email"].as_str().unwrap_or("").to_string();
    let git_name = match git_name_override {
        Some(value) => value.unwrap_or_default(),
        None => global_git_name,
    };
    let git_email = match git_email_override {
        Some(value) => value.unwrap_or_default(),
        None => global_git_email,
    };

    let mut args = vec![
        "dev".to_string(),
        "new".to_string(),
        "--dir".to_string(),
        state.dir.to_string_lossy().into_owned(),
        "--json".to_string(),
    ];
    for (flag, value) in [
        ("--name", name),
        ("--description", description),
        ("--author", author),
        ("--version", version),
    ] {
        if let Some(value) = value {
            args.push(format!("{flag}={value}"));
        }
    }
    args.push("--template".to_string());
    args.push(template.to_string());
    for (flag, value) in [
        ("--prefab-name", prefab_name),
        ("--widget-name", widget_name),
        ("--char-name", char_name),
    ] {
        if let Some(value) = value {
            args.push(format!("{flag}={value}"));
        }
    }
    if kind == "server_only" {
        args.push("--server-only".to_string());
    } else {
        args.push("--all-clients".to_string());
    }
    if !git_name.is_empty() {
        args.push("--git-name".to_string());
        args.push(git_name);
    }
    if !git_email.is_empty() {
        args.push("--git-email".to_string());
        args.push(git_email);
    }
    args.push("--".to_string());
    args.push(folder.to_string());

    let run = cli::run(&args, None)?;
    if !run.success {
        let tail = run.stderr_tail();
        let message = if tail.is_empty() {
            format!("dstjit dev new 退出码 {:?}", run.code)
        } else {
            tail
        };
        let message = message
            .strip_prefix("dstjit:")
            .map(str::trim_start)
            .unwrap_or(message.as_str())
            .to_string();
        return if run.code == Some(2) {
            if message.contains("已存在") {
                Err(ApiError::conflict(message))
            } else {
                Err(ApiError::bad_request(message))
            }
        } else {
            Err(ApiError::internal(format!("dstjit dev new 失败: {message}")))
        };
    }
    let value = run.json()?;
    if value.get("folder").and_then(Value::as_str).is_none() {
        return Err(ApiError::internal("dstjit dev new --json 缺少 folder"));
    }
    Ok((StatusCode::CREATED, value))
}

pub fn add_template(
    state: &AppState,
    folder: &str,
    body: &Value,
) -> Result<Value, ApiError> {
    validate_folder(folder)?;
    if !body.is_object() {
        return Err(ApiError::bad_request("请求体必须是 JSON 对象"));
    }
    let template = requested_add_template(body)?;
    let name = optional_template_name(body, &["name"])?;
    let mut args = vec![
        "dev".to_string(),
        "add".to_string(),
        "--dir".to_string(),
        state.dir.to_string_lossy().into_owned(),
        "--json".to_string(),
    ];
    if let Some(name) = &name {
        args.push(format!("--name={name}"));
    }
    args.push("--".to_string());
    args.push(folder.to_string());
    args.push(template);

    let run = cli::run(&args, None)?;
    if !run.success {
        return Err(cli_failure(run, "dstjit dev add"));
    }
    let value = run.json()?;
    if value.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(ApiError::internal("dstjit dev add --json 缺少 ok=true"));
    }
    Ok(value)
}

pub fn mkdir(state: &AppState, folder: &str, body: &Value) -> Result<Value, ApiError> {
    validate_folder(folder)?;
    if !body.is_object() {
        return Err(ApiError::bad_request("请求体必须是 JSON 对象"));
    }
    let path = body
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::bad_request("缺少 path（字符串）"))?;
    validate_dir_path(path)?;
    let args = vec![
        "dev".to_string(),
        "mkdir".to_string(),
        "--dir".to_string(),
        state.dir.to_string_lossy().into_owned(),
        "--json".to_string(),
        "--".to_string(),
        folder.to_string(),
        path.to_string(),
    ];
    let run = cli::run(&args, None)?;
    if !run.success {
        return Err(cli_failure(run, "dstjit dev mkdir"));
    }
    let value = run.json()?;
    if value.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(ApiError::internal("dstjit dev mkdir --json 缺少 ok=true"));
    }
    if value.get("path").and_then(Value::as_str).is_none() {
        return Err(ApiError::internal("dstjit dev mkdir --json 缺少 path"));
    }
    Ok(value)
}

pub fn update(state: &AppState, folder: &str, body: &Value) -> Result<Value, ApiError> {
    validate_folder(folder)?;
    if !body.is_object() {
        return Err(ApiError::bad_request("请求体必须是 JSON 对象"));
    }
    let name = patch_text(body, "name", MAX_NAME_CHARS)?;
    let description = patch_text(body, "description", MAX_DESCRIPTION_CHARS)?;
    let author = patch_text(body, "author", MAX_AUTHOR_CHARS)?;
    let version = patch_text(body, "version", MAX_VERSION_CHARS)?;
    let kind = requested_update_type(body)?;

    let mut args = vec![
        "dev".to_string(),
        "update".to_string(),
        "--dir".to_string(),
        state.dir.to_string_lossy().into_owned(),
        "--json".to_string(),
    ];
    for (flag, value) in [
        ("--name", name),
        ("--description", description),
        ("--author", author),
        ("--version", version),
    ] {
        if let Some(value) = value {
            args.push(format!("{flag}={value}"));
        }
    }
    if let Some(kind) = kind {
        args.push(if kind == "server_only" {
            "--server-only".to_string()
        } else {
            "--all-clients".to_string()
        });
    }
    args.push("--".to_string());
    args.push(folder.to_string());

    let run = cli::run(&args, None)?;
    if !run.success {
        return Err(cli_failure(run, "dstjit dev update"));
    }
    let value = run.json()?;
    if value.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(ApiError::internal("dstjit dev update --json 缺少 ok=true"));
    }
    if value.get("folder").and_then(Value::as_str).is_none() {
        return Err(ApiError::internal("dstjit dev update --json 缺少 folder"));
    }
    Ok(value)
}

fn cli_failure(run: CliRun, action: &str) -> ApiError {
    let tail = run.stderr_tail();
    let cleaned = tail
        .split(" | ")
        .map(|part| {
            part.strip_prefix("dstjit:")
                .map(str::trim_start)
                .unwrap_or(part)
        })
        .collect::<Vec<_>>()
        .join(" | ");
    let message = if cleaned.is_empty() {
        format!("{action} 退出码 {:?}", run.code)
    } else {
        cleaned
    };
    if run.code == Some(2) {
        return if message.contains("不存在") {
            ApiError::not_found(message)
        } else if message.contains("已存在") {
            ApiError::conflict(message)
        } else {
            ApiError::bad_request(message)
        };
    }
    ApiError::internal(format!("{action} 失败: {message}"))
}

pub fn files(state: &AppState, folder: &str) -> Result<Value, ApiError> {
    validate_folder(folder)?;
    let args = vec![
        "dev".to_string(),
        "files".to_string(),
        "--dir".to_string(),
        state.dir.to_string_lossy().into_owned(),
        "--json".to_string(),
        "--".to_string(),
        folder.to_string(),
    ];
    let run = cli::run(&args, None)?;
    if !run.success {
        return Err(cli_failure(run, "dstjit dev files"));
    }
    let value = run.json()?;
    if value.get("files").and_then(Value::as_array).is_none() {
        return Err(ApiError::internal("dstjit dev files --json 缺少 files 数组"));
    }
    Ok(value)
}

pub fn read(state: &AppState, folder: &str, path: &str) -> Result<Value, ApiError> {
    validate_folder(folder)?;
    validate_rel_path(path)?;
    let args = vec![
        "dev".to_string(),
        "read".to_string(),
        "--dir".to_string(),
        state.dir.to_string_lossy().into_owned(),
        "--json".to_string(),
        "--".to_string(),
        folder.to_string(),
        path.to_string(),
    ];
    let run = cli::run(&args, None)?;
    if !run.success {
        return Err(cli_failure(run, "dstjit dev read"));
    }
    let value = run.json()?;
    if value.get("content").and_then(Value::as_str).is_none() {
        return Err(ApiError::internal("dstjit dev read --json 缺少 content"));
    }
    Ok(value)
}

pub fn write(state: &AppState, folder: &str, body: &Value) -> Result<Value, ApiError> {
    validate_folder(folder)?;
    if !body.is_object() {
        return Err(ApiError::bad_request("请求体必须是 JSON 对象"));
    }
    let path = body
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::bad_request("缺少 path（字符串）"))?;
    let content = body
        .get("content")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::bad_request("缺少 content（字符串）"))?;
    validate_rel_path(path)?;
    if content.len() > MAX_WRITE_BYTES {
        return Err(ApiError::bad_request("内容超过 1024KB 上限"));
    }
    let args = vec![
        "dev".to_string(),
        "write".to_string(),
        "--dir".to_string(),
        state.dir.to_string_lossy().into_owned(),
        "--json".to_string(),
        "--content-file".to_string(),
        "-".to_string(),
        "--".to_string(),
        folder.to_string(),
        path.to_string(),
    ];
    let run = cli::run(&args, Some(content))?;
    if !run.success {
        return Err(cli_failure(run, "dstjit dev write"));
    }
    let value = run.json()?;
    if value.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(ApiError::internal("dstjit dev write --json 缺少 ok=true"));
    }
    Ok(value)
}

/// `dstjit dev apply <folder>`：把开发工程同步到 `mods/`，可选合并 modoverrides。
pub fn apply(state: &AppState, body: &Value) -> Result<Value, ApiError> {
    if !body.is_object() {
        return Err(ApiError::bad_request("请求体必须是 JSON 对象"));
    }
    let folder = body
        .get("folder")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::bad_request("缺少 folder（字符串）"))?;
    validate_folder(folder)?;
    let cluster = match body
        .get("cluster")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        Some(name) => Some(state.resolve_cluster(Some(name))?),
        None => None,
    };
    let shard = body
        .get("shard")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty());
    let mut args = vec![
        "dev".to_string(),
        "apply".to_string(),
        "--dir".to_string(),
        state.dir.to_string_lossy().into_owned(),
        "--json".to_string(),
    ];
    if let Some(cluster) = &cluster {
        args.push("--cluster".to_string());
        args.push(cluster.root.to_string_lossy().into_owned());
    }
    if let Some(shard) = shard {
        args.push("--shard".to_string());
        args.push(shard.to_string());
    }
    args.push("--".to_string());
    args.push(folder.to_string());

    let run = cli::run(&args, None)?;
    if !run.success {
        return Err(cli_failure(run, "dstjit dev apply"));
    }
    let value = run.json()?;
    if value.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(ApiError::internal("dstjit dev apply --json 缺少 ok=true"));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn folder_validation_rejects_bad_names() {
        assert!(validate_folder("my_mod-1").is_ok());
        assert!(validate_folder("").is_err());
        assert!(validate_folder("a/b").is_err());
        assert!(validate_folder("..").is_err());
        assert!(validate_folder("workshop-123").is_err());
        assert!(validate_folder(&"x".repeat(65)).is_err());
    }

    #[test]
    fn optional_text_enforces_type_and_length() {
        assert!(optional_text(&json!({}), "name", 4).unwrap().is_none());
        assert_eq!(
            optional_text(&json!({"name": "abcd"}), "name", 4).unwrap(),
            Some("abcd".to_string())
        );
        assert!(optional_text(&json!({"name": "abcde"}), "name", 4).is_err());
        assert!(optional_text(&json!({"name": 1}), "name", 4).is_err());
    }

    #[test]
    fn patch_text_rejects_empty_and_overlong_values() {
        assert!(patch_text(&json!({}), "name", 4).unwrap().is_none());
        assert!(patch_text(&json!({"name": null}), "name", 4).unwrap().is_none());
        assert_eq!(
            patch_text(&json!({"name": "abcd"}), "name", 4).unwrap(),
            Some("abcd".to_string())
        );
        assert!(patch_text(&json!({"name": "abcde"}), "name", 4).is_err());
        assert!(patch_text(&json!({"name": "   "}), "name", 4).is_err());
        assert!(patch_text(&json!({"name": 1}), "name", 4).is_err());
        assert_eq!(
            requested_update_type(&json!({})).unwrap(),
            None
        );
        assert_eq!(
            requested_update_type(&json!({"type": "server_only"})).unwrap(),
            Some("server_only")
        );
        assert_eq!(
            requested_update_type(&json!({"type": "all_clients"})).unwrap(),
            Some("all_clients")
        );
        assert!(requested_update_type(&json!({"type": "bogus"})).is_err());
    }

    #[test]
    fn rel_path_validation_rejects_traversal() {
        assert!(validate_rel_path("modinfo.lua").is_ok());
        assert!(validate_rel_path("scripts/prefabs/demo.lua").is_ok());
        for bad in ["", "../x", "/etc/passwd", "a/../../b", "a//b", "./x", "a\0b"] {
            assert!(validate_rel_path(bad).is_err(), "should reject {bad:?}");
        }
    }

    #[test]
    fn template_validation_accepts_known_ids_and_names() {
        assert_eq!(requested_create_template(&json!({})).unwrap(), "blank");
        assert_eq!(
            requested_create_template(&json!({"template": "prefab"})).unwrap(),
            "prefab"
        );
        assert!(requested_create_template(&json!({"template": "component"})).is_err());
        assert!(requested_create_template(&json!({"template": "bogus"})).is_err());
        assert!(requested_create_template(&json!({"template": 1})).is_err());

        assert_eq!(
            requested_add_template(&json!({"template": "component"})).unwrap(),
            "component"
        );
        assert!(requested_add_template(&json!({})).is_err());
        assert!(requested_add_template(&json!({"template": "blank"})).is_err());
        assert!(requested_add_template(&json!({"template": "bogus"})).is_err());

        assert_eq!(
            optional_template_name(&json!({"prefabName": "sword"}), &["prefabName", "prefab_name"])
                .unwrap(),
            Some("sword".to_string())
        );
        assert_eq!(
            optional_template_name(&json!({"prefab_name": "sword"}), &["prefabName", "prefab_name"])
                .unwrap(),
            Some("sword".to_string())
        );
        assert_eq!(
            optional_template_name(&json!({"widgetName": "  "}), &["widgetName"]).unwrap(),
            None
        );
        assert!(optional_template_name(&json!({"charName": "bad/name"}), &["charName"]).is_err());
        assert!(
            optional_template_name(
                &json!({"charName": "x".repeat(65)}),
                &["charName"]
            )
            .is_err()
        );
        assert!(optional_template_name(&json!({"charName": 3}), &["charName"]).is_err());
    }

    #[test]
    fn dir_path_validation_enforces_relative_safe_segments() {
        assert!(validate_dir_path("maps").is_ok());
        assert!(validate_dir_path("a/b/c").is_ok());
        assert!(validate_dir_path("scripts/my-dir_1.0").is_ok());
        for bad in [
            "",
            "../x",
            "/etc/passwd",
            "a/../b",
            "a//b",
            "a/./b",
            "a\\b",
            "a\0b",
            "dir with space",
            "中文",
        ] {
            assert!(validate_dir_path(bad).is_err(), "should reject {bad:?}");
        }
        let long_segment = format!("{}/x", "a".repeat(65));
        let long_path = "a".repeat(MAX_DIR_PATH_CHARS + 1);
        assert!(validate_dir_path(&long_segment).is_err());
        assert!(validate_dir_path(&long_path).is_err());
    }
}
