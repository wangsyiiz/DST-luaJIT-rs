//! `dstjit dev`：本地模组开发工程（`<server>/dev_mods/<folder>/`）。
//!
//! 与 `dstjit mod` 隔离：开发工程不写入 `mods/`，也不进 `mod list`；只有显式
//! `dev apply` 才把工程同步到 `mods/<folder>/`，并可把启用条目合并进
//! `modoverrides.lua`。

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::cluster;
use crate::mod_info::PucLua;
use crate::util::{CliError, default_dir};

pub const MAX_NAME_CHARS: usize = 128;
pub const MAX_DESCRIPTION_CHARS: usize = 1024;
pub const MAX_AUTHOR_CHARS: usize = 128;
pub const MAX_VERSION_CHARS: usize = 32;
pub const MAX_LIST_ENTRIES: usize = 1000;
pub const MAX_READ_BYTES: u64 = 512 * 1024;
pub const MAX_WRITE_BYTES: usize = 1024 * 1024;
const API_VERSION: i64 = 10;
const DEFAULT_VERSION: &str = "0.1.0";
const DEFAULT_DESCRIPTION: &str = "A minimal Don't Starve Together mod.";
const DEFAULT_AUTHOR: &str = "Your Name";

pub struct NewOptions {
    pub folder: String,
    pub dir: Option<PathBuf>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub author: Option<String>,
    pub version: Option<String>,
    pub server_only: bool,
    pub json: bool,
}

pub struct ListOptions {
    pub dir: Option<PathBuf>,
    pub json: bool,
}

pub struct ApplyOptions {
    pub folder: String,
    pub dir: Option<PathBuf>,
    pub cluster: Option<String>,
    pub shard: Option<String>,
    pub json: bool,
}

pub struct FilesOptions {
    pub folder: String,
    pub dir: Option<PathBuf>,
    pub json: bool,
}

pub struct ReadOptions {
    pub folder: String,
    pub path: String,
    pub dir: Option<PathBuf>,
    pub json: bool,
}

pub struct WriteOptions {
    pub folder: String,
    pub path: String,
    pub dir: Option<PathBuf>,
    pub content_file: PathBuf,
    pub json: bool,
}

pub struct UpdateOptions {
    pub folder: String,
    pub dir: Option<PathBuf>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub author: Option<String>,
    pub version: Option<String>,
    /// `None` = 不改类型；`Some(false)` = server-only；`Some(true)` = all-clients。
    pub all_clients_require: Option<bool>,
    pub json: bool,
}

pub fn validate_folder(folder: &str) -> Result<(), CliError> {
    let valid = !folder.is_empty()
        && folder.chars().count() <= 64
        && folder
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if !valid {
        return Err(CliError::usage(
            "folder 必须匹配 [A-Za-z0-9_-]{1,64}",
        ));
    }
    if folder.starts_with("workshop-") {
        return Err(CliError::usage("folder 不能以 workshop- 开头"));
    }
    Ok(())
}

/// 用户输入的工程内相对路径：只允许普通 `/` 分隔段，拒绝绝对路径、`.`、`..`、空段与 NUL。
pub fn validate_rel_path(rel: &str) -> Result<PathBuf, CliError> {
    if rel.is_empty() {
        return Err(CliError::usage("路径不能为空"));
    }
    if rel.contains('\0') {
        return Err(CliError::usage("路径不能包含 NUL 字节"));
    }
    if rel.starts_with('/') || Path::new(rel).is_absolute() {
        return Err(CliError::usage("路径必须是工程内相对路径（不能以 / 开头）"));
    }
    let mut path = PathBuf::new();
    for segment in rel.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(CliError::usage("路径不能包含 .、.. 或空段"));
        }
        path.push(segment);
    }
    Ok(path)
}

fn project_root(dir: &Path, folder: &str) -> Result<(PathBuf, PathBuf), CliError> {
    validate_folder(folder)?;
    let root = dir.join("dev_mods").join(folder);
    if !root.is_dir() {
        return Err(CliError::usage(format!(
            "dev 工程不存在: {}",
            root.display()
        )));
    }
    let canonical = fs::canonicalize(&root).map_err(|e| {
        CliError::usage(format!("无法解析 dev 工程 {}: {e}", root.display()))
    })?;
    Ok((root, canonical))
}

fn inside_root(resolved: &Path, root_canonical: &Path) -> bool {
    resolved.starts_with(root_canonical)
}

fn list_project_files(root: &Path) -> Result<Vec<Value>, CliError> {
    let mut entries: Vec<(String, &'static str, u64)> = Vec::new();
    collect_entries(root, Path::new(""), &mut entries)?;
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(entries
        .into_iter()
        .map(|(path, kind, size)| json!({ "path": path, "type": kind, "size": size }))
        .collect())
}

fn collect_entries(
    dir: &Path,
    prefix: &Path,
    out: &mut Vec<(String, &'static str, u64)>,
) -> Result<(), CliError> {
    let read_dir = fs::read_dir(dir).map_err(|e| {
        CliError::install(format!("读取目录 {} 失败: {e}", dir.display()))
    })?;
    let mut children: Vec<_> = read_dir.flatten().collect();
    children.sort_by_key(|entry| entry.file_name());

    for entry in children {
        let name = entry.file_name();
        let name_text = name.to_string_lossy();
        if name_text == ".git" || name_text == "node_modules" {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        // 符号链接不进入列表：避免把工程外文件的大小/路径暴露给编辑器。
        if file_type.is_symlink() {
            continue;
        }
        let rel = prefix.join(&name);
        let rel_text = rel.to_string_lossy().replace('\\', "/");
        if file_type.is_dir() {
            if out.len() >= MAX_LIST_ENTRIES {
                return Err(CliError::usage(format!(
                    "文件列表超过 {MAX_LIST_ENTRIES} 条上限"
                )));
            }
            out.push((rel_text, "dir", 0));
            collect_entries(&entry.path(), &rel, out)?;
        } else if file_type.is_file() {
            if out.len() >= MAX_LIST_ENTRIES {
                return Err(CliError::usage(format!(
                    "文件列表超过 {MAX_LIST_ENTRIES} 条上限"
                )));
            }
            let size = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
            out.push((rel_text, "file", size));
        }
    }
    Ok(())
}

fn resolve_existing_file(
    root: &Path,
    root_canonical: &Path,
    rel: &Path,
) -> Result<PathBuf, CliError> {
    let candidate = root.join(rel);
    let rel_text = rel.to_string_lossy();
    let _ = fs::symlink_metadata(&candidate).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            CliError::usage(format!("文件不存在: {rel_text}"))
        } else {
            CliError::usage(format!("无法访问 {rel_text}: {e}"))
        }
    })?;
    let resolved = fs::canonicalize(&candidate).map_err(|e| {
        CliError::usage(format!("无法解析 {rel_text}（可能是失效符号链接）: {e}"))
    })?;
    if !inside_root(&resolved, root_canonical) {
        return Err(CliError::usage("路径越界：解析后不在工程根内"));
    }
    Ok(resolved)
}

fn read_project_file(root: &Path, root_canonical: &Path, rel: &Path) -> Result<Value, CliError> {
    let resolved = resolve_existing_file(root, root_canonical, rel)?;
    let meta = fs::metadata(&resolved).map_err(|e| {
        CliError::usage(format!("无法读取 {}: {e}", rel.to_string_lossy()))
    })?;
    if !meta.is_file() {
        return Err(CliError::usage(format!(
            "路径不是文件: {}",
            rel.to_string_lossy()
        )));
    }
    if meta.len() > MAX_READ_BYTES {
        return Err(CliError::usage(format!(
            "文件超过 {}KB 上限，无法作为文本打开",
            MAX_READ_BYTES / 1024
        )));
    }
    let bytes = fs::read(&resolved).map_err(|e| {
        CliError::usage(format!("读取 {} 失败: {e}", rel.to_string_lossy()))
    })?;
    if bytes.len() as u64 > MAX_READ_BYTES {
        return Err(CliError::usage(format!(
            "文件超过 {}KB 上限，无法作为文本打开",
            MAX_READ_BYTES / 1024
        )));
    }
    if bytes.contains(&0) {
        return Err(CliError::usage("文件包含 NUL 字节，看起来是二进制文件"));
    }
    let content = String::from_utf8(bytes)
        .map_err(|_| CliError::usage("文件不是有效的 UTF-8 文本"))?;
    Ok(json!({
        "path": rel.to_string_lossy(),
        "content": content,
        "size": content.len(),
    }))
}

fn prepare_write_parent(
    root: &Path,
    root_canonical: &Path,
    rel: &Path,
) -> Result<PathBuf, CliError> {
    let parent = rel.parent().unwrap_or_else(|| Path::new(""));
    let mut current = root.to_path_buf();
    for component in parent.components() {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    let resolved = fs::canonicalize(&current).map_err(|e| {
                        CliError::usage(format!(
                            "父目录符号链接无效 {}: {e}",
                            current.display()
                        ))
                    })?;
                    if !inside_root(&resolved, root_canonical) {
                        return Err(CliError::usage("路径越界：父目录指向工程外"));
                    }
                    current = resolved;
                } else if !meta.is_dir() {
                    return Err(CliError::usage(format!(
                        "父路径不是目录: {}",
                        current.display()
                    )));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&current).map_err(|err| {
                    CliError::install(format!(
                        "无法创建目录 {}: {err}",
                        current.display()
                    ))
                })?;
            }
            Err(e) => {
                return Err(CliError::install(format!(
                    "无法访问 {}: {e}",
                    current.display()
                )));
            }
        }
    }
    let canonical = fs::canonicalize(&current).map_err(|e| {
        CliError::install(format!("无法解析父目录 {}: {e}", current.display()))
    })?;
    if !inside_root(&canonical, root_canonical) {
        return Err(CliError::usage("路径越界：父目录不在工程根内"));
    }
    Ok(canonical)
}

fn read_content_file(path: &Path) -> Result<Vec<u8>, CliError> {
    let mut bytes = Vec::new();
    if path == Path::new("-") {
        std::io::stdin()
            .read_to_end(&mut bytes)
            .map_err(|e| CliError::usage(format!("读取 stdin 失败: {e}")))?;
    } else {
        bytes = fs::read(path).map_err(|e| {
            CliError::usage(format!(
                "读取 --content-file {} 失败: {e}",
                path.display()
            ))
        })?;
    }
    Ok(bytes)
}

fn write_project_file(
    root: &Path,
    root_canonical: &Path,
    rel: &Path,
    bytes: &[u8],
) -> Result<Value, CliError> {
    if bytes.len() > MAX_WRITE_BYTES {
        return Err(CliError::usage(format!(
            "内容超过 {}KB 上限",
            MAX_WRITE_BYTES / 1024
        )));
    }
    if bytes.contains(&0) {
        return Err(CliError::usage("内容包含 NUL 字节，不能写入为文本"));
    }
    let content = std::str::from_utf8(bytes)
        .map_err(|_| CliError::usage("内容不是有效的 UTF-8 文本"))?;
    let parent = prepare_write_parent(root, root_canonical, rel)?;
    let Some(file_name) = rel.file_name() else {
        return Err(CliError::usage("路径缺少文件名"));
    };
    let target = parent.join(file_name);
    if let Ok(meta) = fs::symlink_metadata(&target) {
        if meta.file_type().is_symlink() {
            let resolved = fs::canonicalize(&target).map_err(|e| {
                CliError::usage(format!(
                    "目标符号链接无效 {}: {e}",
                    rel.to_string_lossy()
                ))
            })?;
            if !inside_root(&resolved, root_canonical) {
                return Err(CliError::usage("路径越界：目标指向工程外"));
            }
        } else if !meta.is_file() {
            return Err(CliError::usage(format!(
                "目标路径不是普通文件: {}",
                rel.to_string_lossy()
            )));
        }
    }

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let tmp = parent.join(format!(".dstjit-write-{}-{stamp}.tmp", std::process::id()));
    fs::write(&tmp, bytes).map_err(|e| {
        CliError::install(format!(
            "写入临时文件 {} 失败: {e}",
            tmp.display()
        ))
    })?;
    if let Err(e) = fs::rename(&tmp, &target) {
        let _ = fs::remove_file(&tmp);
        return Err(CliError::install(format!(
            "写入 {} 失败: {e}",
            target.display()
        )));
    }
    Ok(json!({
        "ok": true,
        "path": rel.to_string_lossy(),
        "size": content.len(),
    }))
}

fn check_len(label: &str, value: &str, max: usize) -> Result<(), CliError> {
    if value.chars().count() > max {
        return Err(CliError::usage(format!(
            "{label} 长度不能超过 {max} 个字符"
        )));
    }
    Ok(())
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.and_then(|text| {
        if text.trim().is_empty() {
            None
        } else {
            Some(text)
        }
    })
}

/// Lua 5.1 双引号字符串转义（运维性转义，不改变语义）。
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
            ch if (ch as u32) < 0x20 || ch == '\u{7f}' => {
                let code = ch as u32;
                out.push('\\');
                out.push_str(&format!("{code:03}"));
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn skeleton_modinfo(
    name: &str,
    description: &str,
    author: &str,
    version: &str,
    all_clients_require: bool,
) -> String {
    format!(
        concat!(
            "name = {name}\n",
            "description = {description}\n",
            "author = {author}\n",
            "version = {version}\n",
            "\n",
            "api_version = {api_version}\n",
            "\n",
            "dst_compatible = true\n",
            "dont_starve_compatible = false\n",
            "reign_of_giants_compatible = false\n",
            "\n",
            "client_only_mod = false\n",
            "all_clients_require_mod = {all_clients_require}\n",
            "\n",
            "server_filter_tags = {{}}\n",
            "priority = 0\n",
            "\n",
            "configuration_options = {{}}\n",
        ),
        name = lua_string(name),
        description = lua_string(description),
        author = lua_string(author),
        version = lua_string(version),
        api_version = API_VERSION,
        all_clients_require = if all_clients_require { "true" } else { "false" },
    )
}

const SKELETON_MODMAIN: &str = concat!(
    "-- 该文件在受限 env 中运行；GLOBAL 指向 _G。\n",
    "PrefabFiles = {}\n",
    "Assets = {}\n",
    "\n",
    "AddPlayerPostInit(function(player)\n",
    "  if not GLOBAL.TheWorld or not GLOBAL.TheWorld.ismastersim then\n",
    "    return\n",
    "  end\n",
    "end)\n",
);

fn create_project(dir: &Path, opts: &NewOptions) -> Result<Value, CliError> {
    validate_folder(&opts.folder)?;
    if let Some(value) = &opts.name {
        check_len("name", value, MAX_NAME_CHARS)?;
    }
    if let Some(value) = &opts.description {
        check_len("description", value, MAX_DESCRIPTION_CHARS)?;
    }
    if let Some(value) = &opts.author {
        check_len("author", value, MAX_AUTHOR_CHARS)?;
    }
    if let Some(value) = &opts.version {
        check_len("version", value, MAX_VERSION_CHARS)?;
    }

    let name = non_empty(opts.name.clone()).unwrap_or_else(|| opts.folder.clone());
    let description = non_empty(opts.description.clone())
        .unwrap_or_else(|| DEFAULT_DESCRIPTION.to_string());
    let author = non_empty(opts.author.clone()).unwrap_or_else(|| DEFAULT_AUTHOR.to_string());
    let version = non_empty(opts.version.clone()).unwrap_or_else(|| DEFAULT_VERSION.to_string());

    let dev_root = dir.join("dev_mods");
    let project_path = dev_root.join(&opts.folder);
    if project_path.exists() {
        return Err(CliError::usage(format!(
            "dev 工程已存在: {}",
            project_path.display()
        )));
    }
    fs::create_dir_all(&project_path).map_err(|e| {
        CliError::install(format!(
            "无法创建 dev 工程目录 {}: {e}",
            project_path.display()
        ))
    })?;

    let modinfo = skeleton_modinfo(
        &name,
        &description,
        &author,
        &version,
        !opts.server_only,
    );
    let write_result = (|| -> std::io::Result<()> {
        fs::write(project_path.join("modinfo.lua"), modinfo)?;
        fs::write(project_path.join("modmain.lua"), SKELETON_MODMAIN)?;
        Ok(())
    })();
    if let Err(e) = write_result {
        let _ = fs::remove_dir_all(&project_path);
        return Err(CliError::install(format!(
            "写入 dev 工程 {} 失败: {e}",
            project_path.display()
        )));
    }

    Ok(json!({
        "ok": true,
        "folder": opts.folder,
        "path": project_path.to_string_lossy(),
        "files": ["modinfo.lua", "modmain.lua"],
        "name": name,
        "description": description,
        "author": author,
        "version": version,
        "api_version": API_VERSION,
        "client_only_mod": false,
        "all_clients_require_mod": !opts.server_only,
    }))
}

const TRACKED_INFO_KEYS: [&str; 6] = [
    "name",
    "description",
    "author",
    "version",
    "client_only_mod",
    "all_clients_require_mod",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockKind {
    If,
    Function,
    Loop,
    LoopAwaitDo,
    Do,
    Repeat,
}

#[derive(Clone, Default)]
struct LexState {
    brace: i32,
    paren: i32,
    bracket: i32,
    long_level: Option<usize>,
    blocks: Vec<BlockKind>,
}

impl LexState {
    fn at_top_level(&self) -> bool {
        self.brace == 0
            && self.paren == 0
            && self.bracket == 0
            && self.long_level.is_none()
            && self.blocks.is_empty()
    }

    fn has_unclosed_construct(&self) -> bool {
        !self.at_top_level()
    }
}

#[derive(Default)]
struct LineScan {
    last_code_char: Option<u8>,
    last_code_word: Option<String>,
}

/// 若 `bytes[pos..]` 是 Lua 长括号开头 `[=*[`，返回 (等号数, 内容起点)。
fn long_bracket_open(bytes: &[u8], pos: usize) -> Option<(usize, usize)> {
    if bytes.get(pos) != Some(&b'[') {
        return None;
    }
    let mut index = pos + 1;
    let mut level = 0;
    while bytes.get(index) == Some(&b'=') {
        level += 1;
        index += 1;
    }
    if bytes.get(index) == Some(&b'[') {
        Some((level, index + 1))
    } else {
        None
    }
}

/// 降低一整行 Lua 代码，更新括号/块/长字符串状态，并记录行尾代码 token。
fn scan_lua_line(line: &str, state: &mut LexState) -> LineScan {
    let bytes = line.as_bytes();
    let mut index = 0;
    let mut out = LineScan::default();

    while index < bytes.len() {
        let byte = bytes[index];
        if let Some(level) = state.long_level {
            if byte == b']' {
                let mut cursor = index + 1;
                let mut equals = 0;
                while bytes.get(cursor) == Some(&b'=') {
                    equals += 1;
                    cursor += 1;
                }
                if equals == level && bytes.get(cursor) == Some(&b']') {
                    state.long_level = None;
                    out.last_code_char = Some(b']');
                    out.last_code_word = None;
                    index = cursor + 1;
                    continue;
                }
            }
            index += 1;
            continue;
        }

        if byte == b'-' && bytes.get(index + 1) == Some(&b'-') {
            if let Some((level, after)) = long_bracket_open(bytes, index + 2) {
                state.long_level = Some(level);
                index = after;
                continue;
            }
            // 行注释：行尾内容不参与代码扫描。
            break;
        }

        if byte == b'"' || byte == b'\'' {
            let quote = byte;
            index += 1;
            while index < bytes.len() {
                if bytes[index] == b'\\' {
                    index += 2;
                    continue;
                }
                if bytes[index] == quote {
                    index += 1;
                    break;
                }
                index += 1;
            }
            out.last_code_char = Some(quote);
            out.last_code_word = None;
            continue;
        }

        if byte == b'[' {
            if let Some((level, after)) = long_bracket_open(bytes, index) {
                state.long_level = Some(level);
                out.last_code_char = Some(b'[');
                out.last_code_word = None;
                index = after;
                continue;
            }
            state.bracket += 1;
            out.last_code_char = Some(byte);
            out.last_code_word = None;
            index += 1;
            continue;
        }

        if byte == b'_' || byte.is_ascii_alphabetic() {
            let start = index;
            while index < bytes.len()
                && (bytes[index] == b'_' || bytes[index].is_ascii_alphanumeric())
            {
                index += 1;
            }
            let word = &line[start..index];
            match word {
                "if" => state.blocks.push(BlockKind::If),
                "function" => state.blocks.push(BlockKind::Function),
                "for" | "while" => state.blocks.push(BlockKind::LoopAwaitDo),
                "do" => {
                    if matches!(state.blocks.last(), Some(BlockKind::LoopAwaitDo)) {
                        if let Some(top) = state.blocks.last_mut() {
                            *top = BlockKind::Loop;
                        }
                    } else {
                        state.blocks.push(BlockKind::Do);
                    }
                }
                "repeat" => state.blocks.push(BlockKind::Repeat),
                "end" | "until" => {
                    state.blocks.pop();
                }
                _ => {}
            }
            out.last_code_word = Some(word.to_string());
            out.last_code_char = None;
            continue;
        }

        if byte.is_ascii_whitespace() {
            index += 1;
            continue;
        }

        match byte {
            b'{' => state.brace += 1,
            b'}' => state.brace -= 1,
            b'(' => state.paren += 1,
            b')' => state.paren -= 1,
            b']' => state.bracket -= 1,
            _ => {}
        }
        out.last_code_char = Some(byte);
        out.last_code_word = None;
        index += 1;
    }

    out
}

fn match_top_level_info_key(line: &str) -> Option<(&'static str, &str)> {
    let trimmed = line.trim_start();
    for key in TRACKED_INFO_KEYS {
        let Some(rest) = trimmed.strip_prefix(key) else {
            continue;
        };
        let rest = rest.trim_start();
        let Some(expr) = rest.strip_prefix('=') else {
            continue;
        };
        if expr.starts_with('=') {
            continue;
        }
        return Some((key, expr));
    }
    None
}

fn expression_complete(state: &LexState, scan: &LineScan, expr_is_empty: bool) -> bool {
    if state.has_unclosed_construct() {
        return false;
    }
    if let Some(word) = scan.last_code_word.as_deref()
        && (word == "and" || word == "or")
    {
        return false;
    }
    if let Some(byte) = scan.last_code_char {
        if matches!(
            byte,
            b'.' | b'+' | b'-' | b'*' | b'/' | b'%' | b'^' | b'=' | b','
        ) {
            return false;
        }
    } else if expr_is_empty {
        return false;
    }
    true
}

enum LineAction {
    Keep,
    Replace(String),
    Delete,
}

/// 只改写顶层目标字段的赋值语句，保留其余行（注释、configuration_options 等）。
fn apply_modinfo_updates(
    original: &str,
    updates: &[(&'static str, String)],
) -> Result<String, CliError> {
    let lines: Vec<&str> = original.split_inclusive('\n').collect();
    let mut state = LexState::default();
    let mut ranges: std::collections::HashMap<&'static str, Vec<(usize, usize)>> =
        std::collections::HashMap::new();
    let mut pending: Option<(&'static str, usize)> = None;

    for (index, raw) in lines.iter().enumerate() {
        let content = raw.strip_suffix('\n').unwrap_or(raw);
        let content = content.strip_suffix('\r').unwrap_or(content);

        if let Some((key, start)) = pending {
            let scan = scan_lua_line(content, &mut state);
            if expression_complete(&state, &scan, false) {
                ranges.entry(key).or_default().push((start, index + 1));
                pending = None;
            }
            continue;
        }

        if state.at_top_level()
            && let Some((key, expr)) = match_top_level_info_key(content)
        {
            let scan = scan_lua_line(content, &mut state);
            let complete = expression_complete(&state, &scan, expr.trim().is_empty());
            if complete {
                ranges.entry(key).or_default().push((index, index + 1));
            } else {
                pending = Some((key, index));
            }
            continue;
        }

        scan_lua_line(content, &mut state);
    }

    if let Some((key, start)) = pending {
        if state.has_unclosed_construct() {
            return Err(CliError::usage(
                "modinfo.lua 语法不完整，无法安全更新",
            ));
        }
        ranges.entry(key).or_default().push((start, lines.len()));
    }

    let default_eol = if original.contains("\r\n") { "\r\n" } else { "\n" };
    let mut actions: Vec<LineAction> = lines.iter().map(|_| LineAction::Keep).collect();
    let mut append: Vec<(&'static str, String)> = Vec::new();

    for (key, rhs) in updates {
        let rendered = format!("{key} = {rhs}");
        match ranges.get(key) {
            Some(found) if !found.is_empty() => {
                for (order, &(start, end)) in found.iter().enumerate() {
                    if order > 0 {
                        for action in actions.iter_mut().take(end).skip(start) {
                            *action = LineAction::Delete;
                        }
                        continue;
                    }
                    let last_raw = lines[end - 1];
                    let line_eol = if last_raw.ends_with("\r\n") {
                        "\r\n"
                    } else if last_raw.ends_with('\n') {
                        "\n"
                    } else {
                        ""
                    };
                    actions[start] = LineAction::Replace(format!("{rendered}{line_eol}"));
                    for action in actions.iter_mut().take(end).skip(start + 1) {
                        *action = LineAction::Delete;
                    }
                }
            }
            _ => append.push((*key, rhs.clone())),
        }
    }

    let mut output = String::with_capacity(original.len() + 64);
    for (index, raw) in lines.iter().enumerate() {
        match &actions[index] {
            LineAction::Keep => output.push_str(raw),
            LineAction::Replace(text) => output.push_str(text),
            LineAction::Delete => {}
        }
    }

    if !append.is_empty() {
        if !output.is_empty() && !output.ends_with('\n') {
            output.push_str(default_eol);
        }
        for (key, rhs) in append {
            output.push_str(&format!("{key} = {rhs}{default_eol}"));
        }
    }

    Ok(output)
}

fn update_project(dir: &Path, opts: &UpdateOptions) -> Result<Value, CliError> {
    validate_folder(&opts.folder)?;
    for (label, value, max) in [
        ("name", &opts.name, MAX_NAME_CHARS),
        ("description", &opts.description, MAX_DESCRIPTION_CHARS),
        ("author", &opts.author, MAX_AUTHOR_CHARS),
        ("version", &opts.version, MAX_VERSION_CHARS),
    ] {
        if let Some(text) = value {
            check_len(label, text, max)?;
            if text.trim().is_empty() {
                return Err(CliError::usage(format!("{label} 不能为空")));
            }
        }
    }

    let (root, _) = project_root(dir, &opts.folder)?;
    let path = root.join("modinfo.lua");
    let original = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(CliError::usage(format!(
                "dev 工程缺少 modinfo.lua: {}",
                path.display()
            )));
        }
        Err(e) => {
            return Err(CliError::install(format!(
                "读取 {} 失败: {e}",
                path.display()
            )));
        }
    };

    let mut updates: Vec<(&'static str, String)> = Vec::new();
    if let Some(value) = &opts.name {
        updates.push(("name", lua_string(value)));
    }
    if let Some(value) = &opts.description {
        updates.push(("description", lua_string(value)));
    }
    if let Some(value) = &opts.author {
        updates.push(("author", lua_string(value)));
    }
    if let Some(value) = &opts.version {
        updates.push(("version", lua_string(value)));
    }
    if let Some(all_clients) = opts.all_clients_require {
        updates.push(("client_only_mod", "false".to_string()));
        updates.push((
            "all_clients_require_mod",
            if all_clients { "true" } else { "false" }.to_string(),
        ));
    }

    if !updates.is_empty() {
        let updated = apply_modinfo_updates(&original, &updates)?;
        if updated.len() > MAX_WRITE_BYTES {
            return Err(CliError::usage(format!(
                "内容超过 {}KB 上限",
                MAX_WRITE_BYTES / 1024
            )));
        }
        write_atomic(&path, updated.as_bytes()).map_err(|e| {
            CliError::install(format!("写入 {} 失败: {e}", path.display()))
        })?;
    }

    let (puc, load_error) = match PucLua::load(None) {
        Ok(puc) => (Some(puc), None),
        Err(error) => (None, Some(error)),
    };
    let mut record = project_record(&opts.folder, &root, puc.as_ref(), load_error.as_deref());
    if puc.is_none() {
        if let Some(value) = &opts.name {
            record["name"] = json!(value);
        }
        if let Some(value) = &opts.description {
            record["description"] = json!(value);
        }
        if let Some(value) = &opts.author {
            record["author"] = json!(value);
        }
        if let Some(value) = &opts.version {
            record["version"] = json!(value);
        }
        if let Some(all_clients) = opts.all_clients_require {
            record["client_only_mod"] = json!(false);
            record["all_clients_require_mod"] = json!(all_clients);
        }
    }
    record["ok"] = json!(true);
    Ok(record)
}

fn validate_info(info: &crate::mod_info::ModInfo) -> Vec<String> {
    let mut errors = Vec::new();
    if !info.ok {
        errors.push(
            info.error
                .clone()
                .unwrap_or_else(|| "modinfo 解析失败".to_string()),
        );
        return errors;
    }
    for (field, value) in [
        ("name", &info.name),
        ("description", &info.description),
        ("author", &info.author),
        ("version", &info.version),
    ] {
        match value {
            Some(text) if !text.trim().is_empty() => {}
            Some(_) => errors.push(format!("{field} 不能为空")),
            None => errors.push(format!("缺少 {field}")),
        }
    }
    match &info.api_version {
        None => errors.push("缺少 api_version".to_string()),
        Some(Value::Number(number)) => match number.as_i64() {
            Some(value) if value > API_VERSION => {
                errors.push(format!("api_version={value} 超过 {API_VERSION}"));
            }
            Some(_) => {}
            None => errors.push("api_version 不是整数".to_string()),
        },
        Some(other) => errors.push(format!("api_version 不是数字（{other}）")),
    }
    let client_only = info
        .client_only_mod
        .as_ref()
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let all_clients = info
        .all_clients_require_mod
        .as_ref()
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if client_only && all_clients {
        errors.push("client_only_mod 与 all_clients_require_mod 不能同时为 true".to_string());
    }
    errors
}

fn project_record(
    folder: &str,
    path: &Path,
    puc: Option<&PucLua>,
    load_error: Option<&str>,
) -> Value {
    let Some(puc) = puc else {
        return json!({
            "folder": folder,
            "path": path.to_string_lossy(),
            "name": "",
            "description": "",
            "author": "",
            "version": "",
            "api_version": Value::Null,
            "client_only_mod": false,
            "all_clients_require_mod": false,
            "valid": false,
            "errors": [load_error.unwrap_or("无法加载 PUC Lua 沙箱")],
        });
    };
    let info = puc.read(path, folder, "en");
    let errors = validate_info(&info);
    json!({
        "folder": folder,
        "path": path.to_string_lossy(),
        "name": info.name.clone().unwrap_or_default(),
        "description": info.description.clone().unwrap_or_default(),
        "author": info.author.clone().unwrap_or_default(),
        "version": info.version.clone().unwrap_or_default(),
        "api_version": info.api_version.clone().unwrap_or(Value::Null),
        "client_only_mod": info.client_only_mod.as_ref().and_then(Value::as_bool).unwrap_or(false),
        "all_clients_require_mod": info.all_clients_require_mod.as_ref().and_then(Value::as_bool).unwrap_or(false),
        "valid": errors.is_empty(),
        "errors": errors,
    })
}

fn collect_projects(dir: &Path) -> Vec<Value> {
    let dev_root = dir.join("dev_mods");
    let entries = match fs::read_dir(&dev_root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(_) => return Vec::new(),
    };
    let mut folders: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_dir() {
                return None;
            }
            let name = path.file_name()?.to_string_lossy().into_owned();
            Some((name, path))
        })
        .collect();
    folders.sort_by(|a, b| a.0.cmp(&b.0));

    let (puc, load_error) = match PucLua::load(None) {
        Ok(puc) => (Some(puc), None),
        Err(error) => (None, Some(error)),
    };
    folders
        .iter()
        .map(|(folder, path)| {
            project_record(folder, path, puc.as_ref(), load_error.as_deref())
        })
        .collect()
}

fn copy_dir_all(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_all(&from, &to)?;
        } else {
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

fn sync_dir(src: &Path, dst: &Path) -> std::io::Result<()> {
    if dst.exists() {
        if dst.is_dir() {
            fs::remove_dir_all(dst)?;
        } else {
            fs::remove_file(dst)?;
        }
    }
    copy_dir_all(src, dst)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("lua.tmp.{}", std::process::id()));
    fs::write(&tmp, bytes)?;
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

fn find_matching_brace(text: &str, open: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.get(open) != Some(&b'{') {
        return None;
    }
    let mut depth = 0i32;
    let mut index = open;
    let mut quote: Option<u8> = None;
    while index < bytes.len() {
        let byte = bytes[index];
        if let Some(active_quote) = quote {
            if byte == b'\\' {
                index += 2;
                continue;
            }
            if byte == active_quote {
                quote = None;
            }
            index += 1;
            continue;
        }
        match byte {
            b'"' | b'\'' => {
                quote = Some(byte);
                index += 1;
            }
            b'-' if index + 1 < bytes.len() && bytes[index + 1] == b'-' => {
                index += 2;
                if index + 1 < bytes.len() && bytes[index] == b'[' && bytes[index + 1] == b'[' {
                    index += 2;
                    while index + 1 < bytes.len()
                        && !(bytes[index] == b']' && bytes[index + 1] == b']')
                    {
                        index += 1;
                    }
                    index += 2;
                } else {
                    while index < bytes.len() && bytes[index] != b'\n' {
                        index += 1;
                    }
                }
            }
            b'{' => {
                depth += 1;
                index += 1;
            }
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    None
}

fn find_entry_range(text: &str, folder: &str) -> Option<(usize, usize)> {
    let needles = [format!("[\"{folder}\"]"), format!("['{folder}']")];
    for needle in &needles {
        let Some(pos) = text.find(needle) else {
            continue;
        };
        let after_key = &text[pos + needle.len()..];
        let Some(eq_rel) = after_key.find('=') else {
            continue;
        };
        if !after_key[..eq_rel].trim().is_empty() {
            continue;
        }
        let eq = pos + needle.len() + eq_rel;
        let after_eq = &text[eq + 1..];
        let Some(open_rel) = after_eq.find('{') else {
            continue;
        };
        if !after_eq[..open_rel].trim().is_empty() {
            continue;
        }
        let open = eq + 1 + open_rel;
        let close = find_matching_brace(text, open)?;
        return Some((pos, close + 1));
    }
    None
}

fn insert_override_entry(text: &str, entry: &str) -> String {
    if let Some(pos) = text.rfind('}') {
        let before = &text[..pos];
        let trimmed = before.trim_end();
        let comma = if trimmed.is_empty() || trimmed.ends_with('{') || trimmed.ends_with(',') {
            ""
        } else {
            ","
        };
        let sep = if before.ends_with('\n') { "" } else { "\n" };
        format!("{before}{comma}{sep}  {entry},\n{}", &text[pos..])
    } else {
        format!("return {{\n  {entry},\n}}\n")
    }
}

fn merge_override(shard_dir: &Path, folder: &str) -> Result<(), CliError> {
    let path = shard_dir.join("modoverrides.lua");
    let original = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => {
            return Err(CliError::install(format!(
                "读取 {} 失败: {e}",
                path.display()
            )));
        }
    };
    let entry = format!("[\"{folder}\"] = {{ enabled = true, configuration_options = {{}} }}");
    let updated = if original.trim().is_empty() {
        format!("return {{\n  {entry},\n}}\n")
    } else if let Some((start, end)) = find_entry_range(&original, folder) {
        format!("{}{}{}", &original[..start], entry, &original[end..])
    } else {
        insert_override_entry(&original, &entry)
    };
    write_atomic(&path, updated.as_bytes()).map_err(|e| {
        CliError::install(format!("写入 {} 失败: {e}", path.display()))
    })
}

fn apply_project(
    dir: &Path,
    folder: &str,
    cluster_name: Option<&str>,
    shard: Option<&str>,
) -> Result<Value, CliError> {
    validate_folder(folder)?;
    let source = dir.join("dev_mods").join(folder);
    if !source.is_dir() {
        return Err(CliError::usage(format!(
            "dev 工程不存在: {}",
            source.display()
        )));
    }
    if !source.join("modinfo.lua").is_file() {
        return Err(CliError::usage(format!(
            "dev 工程缺少 modinfo.lua: {}",
            source.display()
        )));
    }

    let mods_root = dir.join("mods");
    fs::create_dir_all(&mods_root).map_err(|e| {
        CliError::install(format!(
            "无法创建 mods 目录 {}: {e}",
            mods_root.display()
        ))
    })?;
    let target = mods_root.join(folder);
    sync_dir(&source, &target).map_err(|e| {
        CliError::install(format!(
            "同步 {} → {} 失败: {e}",
            source.display(),
            target.display()
        ))
    })?;

    let mut overrides = Vec::new();
    if let Some(cluster_name) = cluster_name {
        let cluster = cluster::resolve(dir, Some(cluster_name))?;
        let selected = cluster::select_shards(&cluster, Some(shard.unwrap_or("all")))?;
        for shard in selected {
            merge_override(&shard.dir, folder)?;
            overrides.push(shard.name.clone());
        }
    }

    Ok(json!({
        "ok": true,
        "folder": folder,
        "target": target.to_string_lossy(),
        "overrides": overrides,
    }))
}

pub fn run_new(opts: NewOptions) -> Result<(), CliError> {
    let dir = default_dir(opts.dir.clone());
    let result = create_project(&dir, &opts)?;
    if opts.json {
        println!("{result}");
    } else {
        println!(
            "created folder={} path={}",
            opts.folder,
            result["path"].as_str().unwrap_or_default()
        );
    }
    Ok(())
}

pub fn run_list(opts: ListOptions) -> Result<(), CliError> {
    let dir = default_dir(opts.dir);
    let projects = collect_projects(&dir);
    if opts.json {
        println!("{}", json!({ "projects": projects }));
    } else {
        for project in &projects {
            println!(
                "folder={} name={} valid={} errors={}",
                project["folder"].as_str().unwrap_or_default(),
                project["name"].as_str().unwrap_or_default(),
                project["valid"].as_bool().unwrap_or(false),
                project["errors"]
                    .as_array()
                    .map(|errors| {
                        errors
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(" | ")
                    })
                    .unwrap_or_default()
            );
        }
    }
    Ok(())
}

pub fn run_apply(opts: ApplyOptions) -> Result<(), CliError> {
    let dir = default_dir(opts.dir);
    let result = apply_project(
        &dir,
        &opts.folder,
        opts.cluster.as_deref(),
        opts.shard.as_deref(),
    )?;
    if opts.json {
        println!("{result}");
    } else {
        println!(
            "applied folder={} target={} overrides={}",
            opts.folder,
            result["target"].as_str().unwrap_or_default(),
            result["overrides"]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(",")
                })
                .unwrap_or_default()
        );
    }
    Ok(())
}

pub fn run_files(opts: FilesOptions) -> Result<(), CliError> {
    let dir = default_dir(opts.dir);
    let (root, _) = project_root(&dir, &opts.folder)?;
    let files = list_project_files(&root)?;
    if opts.json {
        println!("{}", json!({ "files": files }));
    } else {
        for entry in &files {
            println!(
                "{} {} {}",
                entry["type"].as_str().unwrap_or_default(),
                entry["size"].as_u64().unwrap_or(0),
                entry["path"].as_str().unwrap_or_default()
            );
        }
    }
    Ok(())
}

pub fn run_read(opts: ReadOptions) -> Result<(), CliError> {
    let dir = default_dir(opts.dir);
    let rel = validate_rel_path(&opts.path)?;
    let (root, root_canonical) = project_root(&dir, &opts.folder)?;
    let result = read_project_file(&root, &root_canonical, &rel)?;
    if opts.json {
        println!("{result}");
    } else {
        print!("{}", result["content"].as_str().unwrap_or_default());
    }
    Ok(())
}

pub fn run_write(opts: WriteOptions) -> Result<(), CliError> {
    let dir = default_dir(opts.dir);
    let rel = validate_rel_path(&opts.path)?;
    let (root, root_canonical) = project_root(&dir, &opts.folder)?;
    let bytes = read_content_file(&opts.content_file)?;
    let result = write_project_file(&root, &root_canonical, &rel, &bytes)?;
    if opts.json {
        println!("{result}");
    } else {
        println!(
            "wrote path={} size={}",
            result["path"].as_str().unwrap_or_default(),
            result["size"].as_u64().unwrap_or(0)
        );
    }
    Ok(())
}

pub fn run_update(opts: UpdateOptions) -> Result<(), CliError> {
    let dir = default_dir(opts.dir.clone());
    let result = update_project(&dir, &opts)?;
    if opts.json {
        println!("{result}");
    } else {
        println!(
            "updated folder={} name={}",
            opts.folder,
            result["name"].as_str().unwrap_or_default()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "dstjit-dev-{label}-{}-{stamp}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn new_opts(folder: &str) -> NewOptions {
        NewOptions {
            folder: folder.to_string(),
            dir: None,
            name: None,
            description: None,
            author: None,
            version: None,
            server_only: false,
            json: true,
        }
    }

    fn ref_so_available() -> bool {
        crate::mod_info::resolve_ref_so(None).is_some()
    }

    #[test]
    fn new_writes_skeleton_with_escaped_fields_and_type_flags() {
        let temp = TempDir::new("new");
        let mut opts = new_opts("my_mod");
        opts.name = Some("My \"Quoted\" \\ Mod\nLine".to_string());
        opts.description = Some("desc \"x\"\nnext".to_string());
        opts.author = Some("Alice".to_string());
        opts.version = Some("1.2.3".to_string());
        opts.server_only = true;

        let result = create_project(&temp.0, &opts).expect("create project");
        assert_eq!(result["ok"], true);
        assert_eq!(result["folder"], "my_mod");
        assert_eq!(result["files"], json!(["modinfo.lua", "modmain.lua"]));
        let project_dir = temp.0.join("dev_mods").join("my_mod");
        assert_eq!(result["path"], project_dir.to_string_lossy().as_ref());
        assert!(project_dir.join("modinfo.lua").is_file());
        assert!(project_dir.join("modmain.lua").is_file());

        let modinfo = fs::read_to_string(project_dir.join("modinfo.lua")).unwrap();
        assert!(modinfo.contains(r#"name = "My \"Quoted\" \\ Mod\nLine""#));
        assert!(modinfo.contains(r#"description = "desc \"x\"\nnext""#));
        assert!(modinfo.contains("api_version = 10"));
        assert!(modinfo.contains("client_only_mod = false"));
        assert!(modinfo.contains("all_clients_require_mod = false"));

        let modmain = fs::read_to_string(project_dir.join("modmain.lua")).unwrap();
        assert!(modmain.contains("PrefabFiles = {}"));
        assert!(modmain.contains("AddPlayerPostInit"));
    }

    #[test]
    fn new_defaults_to_all_clients_and_validates_inputs() {
        let temp = TempDir::new("defaults");
        let result = create_project(&temp.0, &new_opts("default_mod")).unwrap();
        let modinfo =
            fs::read_to_string(temp.0.join("dev_mods/default_mod/modinfo.lua")).unwrap();
        assert!(modinfo.contains("api_version = 10"));
        assert!(modinfo.contains("client_only_mod = false"));
        assert!(modinfo.contains("all_clients_require_mod = true"));
        assert!(modinfo.contains(r#"version = "0.1.0""#));
        assert_eq!(result["ok"], true);

        let again = create_project(&temp.0, &new_opts("default_mod"));
        assert!(again.is_err(), "existing folder must fail");

        let invalid = create_project(&temp.0, &new_opts("bad/name"));
        assert!(invalid.is_err());
        let workshop = create_project(&temp.0, &new_opts("workshop-123"));
        assert!(workshop.is_err());

        let mut too_long = new_opts("long_name");
        too_long.name = Some("x".repeat(MAX_NAME_CHARS + 1));
        assert!(create_project(&temp.0, &too_long).is_err());
    }

    #[test]
    fn list_reports_valid_projects_and_bad_modinfo() {
        if !ref_so_available() {
            eprintln!("skip: liblua51ref-gcc9.so missing");
            return;
        }
        let temp = TempDir::new("list");
        let mut opts = new_opts("good_mod");
        opts.name = Some("Good Mod".to_string());
        create_project(&temp.0, &opts).unwrap();

        let bad_dir = temp.0.join("dev_mods/bad_mod");
        fs::create_dir_all(&bad_dir).unwrap();
        fs::write(bad_dir.join("modinfo.lua"), "name = \"broken\"\nthis is not lua\n").unwrap();

        let projects = collect_projects(&temp.0);
        assert_eq!(projects.len(), 2);
        let good = projects.iter().find(|p| p["folder"] == "good_mod").unwrap();
        assert_eq!(good["valid"], true, "{good}");
        assert_eq!(good["name"], "Good Mod");
        assert_eq!(good["api_version"], 10);
        assert_eq!(good["client_only_mod"], false);
        assert_eq!(good["all_clients_require_mod"], true);
        assert_eq!(good["errors"], json!([]));
        assert_eq!(good["path"], temp.0.join("dev_mods/good_mod").to_string_lossy().as_ref());

        let bad = projects.iter().find(|p| p["folder"] == "bad_mod").unwrap();
        assert_eq!(bad["valid"], false, "{bad}");
        assert!(
            bad["errors"].as_array().is_some_and(|errors| !errors.is_empty()),
            "{bad}"
        );
    }

    fn write_shard(cluster: &Path, shard: &str, is_master: bool, overrides: Option<&str>) {
        let shard_dir = cluster.join(shard);
        fs::create_dir_all(&shard_dir).unwrap();
        fs::write(
            shard_dir.join("server.ini"),
            format!("[SHARD]\nis_master = {is_master}\n"),
        )
        .unwrap();
        if let Some(text) = overrides {
            fs::write(shard_dir.join("modoverrides.lua"), text).unwrap();
        }
    }

    #[test]
    fn apply_copies_tree_and_merges_modoverrides() {
        let temp = TempDir::new("apply");
        let project_dir = temp.0.join("dev_mods/apply_mod");
        fs::create_dir_all(project_dir.join("scripts/prefabs")).unwrap();
        fs::write(project_dir.join("modinfo.lua"), "name = \"Apply\"\n").unwrap();
        fs::write(project_dir.join("modmain.lua"), "PrefabFiles = {}\n").unwrap();
        fs::write(project_dir.join("scripts/prefabs/demo.lua"), "-- demo\n").unwrap();
        // 目标里预先有一个过期文件，覆盖式同步后必须消失。
        fs::create_dir_all(temp.0.join("mods/apply_mod")).unwrap();
        fs::write(temp.0.join("mods/apply_mod/stale.lua"), "-- stale\n").unwrap();

        let cluster_root = temp.0.join("DoNotStarveTogether/Cluster_Test");
        fs::create_dir_all(&cluster_root).unwrap();
        fs::write(cluster_root.join("cluster.ini"), "[NETWORK]\ncluster_name = Test\n").unwrap();
        write_shard(
            &cluster_root,
            "Master",
            true,
            Some(
                "return {\n  [\"workshop-123\"] = { enabled = true, configuration_options = { x = 1 } },\n  [\"apply_mod\"] = { enabled = false, configuration_options = { old = true } },\n}\n",
            ),
        );
        write_shard(&cluster_root, "Caves", false, None);

        let result = apply_project(&temp.0, "apply_mod", Some("Cluster_Test"), Some("all"))
            .expect("apply project");
        assert_eq!(result["ok"], true);
        assert_eq!(result["folder"], "apply_mod");
        assert_eq!(
            result["overrides"],
            json!(["Caves", "Master"])
        );

        let target = temp.0.join("mods/apply_mod");
        assert!(!target.join("stale.lua").exists());
        assert_eq!(
            fs::read_to_string(target.join("modinfo.lua")).unwrap(),
            "name = \"Apply\"\n"
        );
        assert_eq!(
            fs::read_to_string(target.join("scripts/prefabs/demo.lua")).unwrap(),
            "-- demo\n"
        );

        let master = fs::read_to_string(cluster_root.join("Master/modoverrides.lua")).unwrap();
        assert!(master.contains("[\"workshop-123\"]"), "{master}");
        assert!(master.contains("[\"apply_mod\"] = { enabled = true, configuration_options = {} }"), "{master}");
        assert!(!master.contains("old = true"), "{master}");

        let caves = fs::read_to_string(cluster_root.join("Caves/modoverrides.lua")).unwrap();
        assert!(caves.starts_with("return {"), "{caves}");
        assert!(
            caves.contains("[\"apply_mod\"] = { enabled = true, configuration_options = {} }"),
            "{caves}"
        );

        // `mod list` 的目录发现只看纯数字 id，dev 名不会泄漏进去。
        let ids = crate::mod_cmd::list_modids(&temp.0.join("mods")).unwrap();
        assert!(!ids.iter().any(|id| id == "apply_mod"), "{ids:?}");
    }

    fn setup_project(temp: &TempDir, folder: &str) -> PathBuf {
        let project = temp.0.join("dev_mods").join(folder);
        fs::create_dir_all(project.join("scripts/prefabs")).unwrap();
        fs::write(project.join("modinfo.lua"), "name = \"Demo\"\n").unwrap();
        fs::write(project.join("modmain.lua"), "PrefabFiles = {}\n").unwrap();
        fs::write(project.join("scripts/prefabs/demo.lua"), "-- demo\n").unwrap();
        // 应被列表跳过的目录。
        fs::create_dir_all(project.join(".git")).unwrap();
        fs::write(project.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::create_dir_all(project.join("node_modules/pkg")).unwrap();
        fs::write(project.join("node_modules/pkg/index.js"), "x\n").unwrap();
        project
    }

    #[test]
    fn files_lists_sorted_entries_and_skips_ignored_dirs() {
        let temp = TempDir::new("files");
        setup_project(&temp, "demo");
        let (root, _) = project_root(&temp.0, "demo").unwrap();
        let files = list_project_files(&root).unwrap();
        let paths: Vec<&str> = files
            .iter()
            .map(|entry| entry["path"].as_str().unwrap())
            .collect();
        assert_eq!(
            paths,
            vec![
                "modinfo.lua",
                "modmain.lua",
                "scripts",
                "scripts/prefabs",
                "scripts/prefabs/demo.lua",
            ]
        );
        assert_eq!(files[0]["type"], "file");
        assert_eq!(files[0]["size"], "name = \"Demo\"\n".len());
        assert_eq!(files[2]["type"], "dir");
        assert_eq!(files[2]["size"], 0);
        assert!(!files.iter().any(|entry| {
            entry["path"].as_str().unwrap().contains(".git")
                || entry["path"].as_str().unwrap().contains("node_modules")
        }));
    }

    #[test]
    fn read_write_round_trip_and_creates_parent_directories() {
        let temp = TempDir::new("rw");
        setup_project(&temp, "demo");
        let (root, canonical) = project_root(&temp.0, "demo").unwrap();

        let read = read_project_file(
            &root,
            &canonical,
            &validate_rel_path("modinfo.lua").unwrap(),
        )
        .unwrap();
        assert_eq!(read["path"], "modinfo.lua");
        assert_eq!(read["content"], "name = \"Demo\"\n");
        assert_eq!(read["size"], "name = \"Demo\"\n".len());

        let rel = validate_rel_path("scripts/new/nested.lua").unwrap();
        let written =
            write_project_file(&root, &canonical, &rel, b"-- nested\nreturn 1\n").unwrap();
        assert_eq!(written["ok"], true);
        assert_eq!(written["path"], "scripts/new/nested.lua");
        assert_eq!(written["size"], "-- nested\nreturn 1\n".len());

        let read_back = read_project_file(&root, &canonical, &rel).unwrap();
        assert_eq!(read_back["content"], "-- nested\nreturn 1\n");
        assert!(root.join("scripts/new/nested.lua").is_file());
    }

    #[test]
    fn path_traversal_and_absolute_paths_are_rejected() {
        for bad in ["../x", "/etc/passwd", "a/../../b", "", "a//b", "./x", "a/./b"] {
            assert!(validate_rel_path(bad).is_err(), "should reject {bad:?}");
        }
        assert!(validate_rel_path("scripts/demo.lua").is_ok());
        assert!(validate_rel_path("a\0b").is_err());
    }

    #[test]
    fn read_rejects_binary_and_oversized_files() {
        let temp = TempDir::new("badread");
        let project = setup_project(&temp, "demo");
        fs::write(project.join("binary.lua"), b"abc\0def").unwrap();
        let (root, canonical) = project_root(&temp.0, "demo").unwrap();

        let binary = read_project_file(
            &root,
            &canonical,
            &validate_rel_path("binary.lua").unwrap(),
        )
        .unwrap_err();
        assert!(binary.message.contains("NUL"), "{}", binary.message);

        fs::write(project.join("big.lua"), vec![b'a'; MAX_READ_BYTES as usize + 1]).unwrap();
        let big = read_project_file(
            &root,
            &canonical,
            &validate_rel_path("big.lua").unwrap(),
        )
        .unwrap_err();
        assert!(big.message.contains("512KB"), "{}", big.message);
    }

    #[test]
    fn write_rejects_oversized_and_binary_content() {
        let temp = TempDir::new("badwrite");
        setup_project(&temp, "demo");
        let (root, canonical) = project_root(&temp.0, "demo").unwrap();
        let rel = validate_rel_path("new.lua").unwrap();

        let big = vec![b'a'; MAX_WRITE_BYTES + 1];
        assert!(write_project_file(&root, &canonical, &rel, &big).is_err());
        assert!(write_project_file(&root, &canonical, &rel, b"a\0b").is_err());
        assert!(write_project_file(&root, &canonical, &rel, &[0xff, 0xfe]).is_err());
        assert!(!root.join("new.lua").exists());
    }

    #[test]
    fn files_limit_is_enforced() {
        let temp = TempDir::new("limit");
        let project = temp.0.join("dev_mods/many");
        fs::create_dir_all(&project).unwrap();
        for index in 0..=MAX_LIST_ENTRIES {
            fs::write(project.join(format!("f{index:04}.lua")), b"").unwrap();
        }
        let (root, _) = project_root(&temp.0, "many").unwrap();
        let err = list_project_files(&root).unwrap_err();
        assert!(
            err.message.contains(&MAX_LIST_ENTRIES.to_string()),
            "{}",
            err.message
        );
    }

    #[test]
    fn unknown_folder_reports_error() {
        let temp = TempDir::new("unknown");
        let err = project_root(&temp.0, "missing").unwrap_err();
        assert!(err.message.contains("不存在"), "{}", err.message);
        assert_eq!(err.code, 2);
    }

    #[test]
    fn symlink_escape_is_rejected() {
        let temp = TempDir::new("symlink");
        setup_project(&temp, "demo");
        let outside = temp.0.join("outside.txt");
        fs::write(&outside, "secret\n").unwrap();
        let project = temp.0.join("dev_mods/demo");
        std::os::unix::fs::symlink(&outside, project.join("escape.lua")).unwrap();
        let (root, canonical) = project_root(&temp.0, "demo").unwrap();

        let err = read_project_file(
            &root,
            &canonical,
            &validate_rel_path("escape.lua").unwrap(),
        )
        .unwrap_err();
        assert!(err.message.contains("越界"), "{}", err.message);

        let write_err = write_project_file(
            &root,
            &canonical,
            &validate_rel_path("escape.lua").unwrap(),
            b"changed\n",
        )
        .unwrap_err();
        assert!(write_err.message.contains("越界"), "{}", write_err.message);
        assert_eq!(fs::read_to_string(&outside).unwrap(), "secret\n");
    }

    fn update_opts(folder: &str) -> UpdateOptions {
        UpdateOptions {
            folder: folder.to_string(),
            dir: None,
            name: None,
            description: None,
            author: None,
            version: None,
            all_clients_require: None,
            json: true,
        }
    }

    #[test]
    fn update_rewrites_fields_preserves_comments_and_configuration_options() {
        let temp = TempDir::new("update");
        let project = setup_project(&temp, "edit_me");
        let original = concat!(
            "-- header comment must stay\n",
            "name = \"Old Name\"\n",
            "description = \"old desc\"\n",
            "author = \"Old Author\"\n",
            "version = \"0.1.0\"\n",
            "api_version = 10\n",
            "client_only_mod = false\n",
            "all_clients_require_mod = true\n",
            "\n",
            "-- configuration comment must stay\n",
            "configuration_options =\n",
            "{\n",
            "    {\n",
            "        name = \"difficulty\",\n",
            "        label = \"Difficulty\",\n",
            "        options = {\n",
            "            { description = \"Easy\", data = 1 },\n",
            "            { description = \"Hard\", data = 2 },\n",
            "        },\n",
            "        default = 1,\n",
            "    },\n",
            "}\n",
        );
        fs::write(project.join("modinfo.lua"), original).unwrap();

        let mut opts = update_opts("edit_me");
        opts.name = Some("New \"Quoted\" Name".to_string());
        opts.description = Some("new desc\nsecond line".to_string());
        opts.author = Some("New Author".to_string());
        opts.version = Some("2.0.0".to_string());
        opts.all_clients_require = Some(true);
        let result = update_project(&temp.0, &opts).expect("update project");
        assert_eq!(result["ok"], true);
        assert_eq!(result["folder"], "edit_me");
        assert_eq!(result["name"], "New \"Quoted\" Name");
        assert_eq!(result["description"], "new desc\nsecond line");
        assert_eq!(result["author"], "New Author");
        assert_eq!(result["version"], "2.0.0");
        assert_eq!(result["client_only_mod"], false);
        assert_eq!(result["all_clients_require_mod"], true);

        let updated = fs::read_to_string(project.join("modinfo.lua")).unwrap();
        assert!(updated.contains("-- header comment must stay\n"), "{updated}");
        assert!(updated.contains("-- configuration comment must stay\n"), "{updated}");
        assert!(updated.contains("configuration_options =\n{\n"), "{updated}");
        assert!(updated.contains("name = \"difficulty\","), "{updated}");
        assert!(updated.contains("description = \"Easy\""), "{updated}");
        assert!(updated.contains("name = \"New \\\"Quoted\\\" Name\""), "{updated}");
        assert!(updated.contains("description = \"new desc\\nsecond line\""), "{updated}");
        assert!(updated.contains("author = \"New Author\""), "{updated}");
        assert!(updated.contains("version = \"2.0.0\""), "{updated}");
        assert!(updated.contains("client_only_mod = false"), "{updated}");
        assert!(updated.contains("all_clients_require_mod = true"), "{updated}");
        assert_eq!(updated.matches("name = \"difficulty\"").count(), 1, "{updated}");

        if ref_so_available() {
            let puc = PucLua::load(None).unwrap();
            let info = puc.read(&project, "edit_me", "en");
            assert!(info.ok, "{:?}", info.error);
            assert_eq!(info.name.as_deref(), Some("New \"Quoted\" Name"));
            assert_eq!(info.description.as_deref(), Some("new desc\nsecond line"));
            assert_eq!(info.author.as_deref(), Some("New Author"));
            assert_eq!(info.version.as_deref(), Some("2.0.0"));
            assert_eq!(info.client_only_mod, Some(Value::Bool(false)));
            assert_eq!(info.all_clients_require_mod, Some(Value::Bool(true)));
            assert_ne!(info.configuration_options, Value::Null);
        }
    }

    #[test]
    fn update_appends_missing_fields_and_switches_boolean_flags() {
        let temp = TempDir::new("update_append");
        let project = setup_project(&temp, "append_me");
        fs::write(
            project.join("modinfo.lua"),
            concat!(
                "-- only some fields exist\n",
                "name = \"Partial\"\n",
                "api_version = 10\n",
                "configuration_options = { { name = \"nested_name\", default = 1 } }\n",
            ),
        )
        .unwrap();

        let mut opts = update_opts("append_me");
        opts.description = Some("Added description".to_string());
        opts.author = Some("Added Author".to_string());
        opts.version = Some("0.2.0".to_string());
        opts.all_clients_require = Some(false);
        let result = update_project(&temp.0, &opts).expect("update project");
        assert_eq!(result["ok"], true);
        assert_eq!(result["name"], "Partial");
        assert_eq!(result["description"], "Added description");
        assert_eq!(result["client_only_mod"], false);
        assert_eq!(result["all_clients_require_mod"], false);

        let updated = fs::read_to_string(project.join("modinfo.lua")).unwrap();
        assert!(updated.contains("name = \"Partial\""), "{updated}");
        assert!(updated.contains("description = \"Added description\""), "{updated}");
        assert!(updated.contains("author = \"Added Author\""), "{updated}");
        assert!(updated.contains("version = \"0.2.0\""), "{updated}");
        assert!(updated.contains("client_only_mod = false"), "{updated}");
        assert!(updated.contains("all_clients_require_mod = false"), "{updated}");
        assert!(updated.contains("name = \"nested_name\""), "{updated}");

        let mut switch = update_opts("append_me");
        switch.all_clients_require = Some(true);
        update_project(&temp.0, &switch).expect("switch type");
        let switched = fs::read_to_string(project.join("modinfo.lua")).unwrap();
        assert!(switched.contains("client_only_mod = false"), "{switched}");
        assert!(switched.contains("all_clients_require_mod = true"), "{switched}");

        if ref_so_available() {
            let puc = PucLua::load(None).unwrap();
            let info = puc.read(&project, "append_me", "en");
            assert!(info.ok, "{:?}", info.error);
            assert_eq!(info.all_clients_require_mod, Some(Value::Bool(true)));
            assert_eq!(info.name.as_deref(), Some("Partial"));
            assert_eq!(info.description.as_deref(), Some("Added description"));
        }
    }

    #[test]
    fn update_rejects_unknown_empty_and_overlong() {
        let temp = TempDir::new("update_bad");
        setup_project(&temp, "edit_me");

        let mut unknown = update_opts("missing");
        unknown.name = Some("X".to_string());
        let err = update_project(&temp.0, &unknown).unwrap_err();
        assert!(err.message.contains("不存在"), "{}", err.message);
        assert_eq!(err.code, 2);

        let mut empty = update_opts("edit_me");
        empty.name = Some("   ".to_string());
        let err = update_project(&temp.0, &empty).unwrap_err();
        assert!(err.message.contains("name 不能为空"), "{}", err.message);
        assert_eq!(err.code, 2);

        let mut long = update_opts("edit_me");
        long.name = Some("x".repeat(MAX_NAME_CHARS + 1));
        let err = update_project(&temp.0, &long).unwrap_err();
        assert!(err.message.contains("长度"), "{}", err.message);
        assert_eq!(err.code, 2);
    }
}
