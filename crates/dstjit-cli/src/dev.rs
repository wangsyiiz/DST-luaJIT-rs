//! `dstjit dev`：本地模组开发工程（`<server>/dev_mods/<folder>/`）。
//!
//! 与 `dstjit mod` 隔离：开发工程不写入 `mods/`，也不进 `mod list`；只有显式
//! `dev apply` 才把工程同步到 `mods/<folder>/`，并可把启用条目合并进
//! `modoverrides.lua`。

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::cluster;
use crate::mod_info::PucLua;
use crate::util::{CliError, default_dir};

pub const MAX_NAME_CHARS: usize = 128;
pub const MAX_DESCRIPTION_CHARS: usize = 1024;
pub const MAX_AUTHOR_CHARS: usize = 128;
pub const MAX_VERSION_CHARS: usize = 32;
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
}
