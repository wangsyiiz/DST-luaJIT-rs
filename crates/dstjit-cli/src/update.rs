//! `dstjit update`：自更新 CLI，可选同时更新 JIT so 到目标服务器目录。

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::install;
use crate::release::{self, Release};
use crate::util::{CliError, ServerPaths, default_dir, is_wrapper};

pub struct UpdateOptions {
    pub check: bool,
    pub jit: bool,
    pub tag: Option<String>,
    pub dir: Option<PathBuf>,
    pub yes: bool,
    pub force: bool,
    pub json: bool,
}

const JIT_REQUIRED: &[&str] = &[
    "libInjector.so",
    "libdstjit_host.so",
    "libluajit-p1a-p4-p6a.so",
    "signatures_server.json",
];

struct TempWorkDir(PathBuf);

impl TempWorkDir {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "dstjit-{label}-{}-{nanos}",
            std::process::id()
        ));
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempWorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn run(opts: UpdateOptions) -> Result<(), CliError> {
    let current = release::normalize_version(release::embedded_version()).to_string();
    let jit_target = if opts.jit && !opts.check {
        Some(validate_jit_target(&opts)?)
    } else {
        None
    };

    let rel = release::resolve_release(opts.tag.as_deref())?;
    let latest = rel.version.clone();
    let update_available = latest != current || opts.force;

    if opts.check {
        let jit_value = if opts.jit {
            Some(check_jit_cache(opts.tag.as_deref(), &latest)?)
        } else {
            None
        };
        emit_check(
            &current,
            &latest,
            &rel.tag,
            update_available,
            jit_value.as_ref(),
            opts.json,
        );
        return Ok(());
    }

    let exe_path = std::env::current_exe().map_err(|error| {
        CliError::new(6, format!("无法确定当前可执行文件路径: {error}"))
    })?;

    let mut cli_updated = false;
    if update_available {
        update_cli(&rel, &exe_path)?;
        cli_updated = true;
    }

    let jit_value = if opts.jit {
        let dir = jit_target.ok_or_else(|| CliError::new(6, "缺少 --jit 目标目录"))?;
        Some(update_jit(
            opts.tag.as_deref(),
            &rel,
            &dir,
            opts.yes,
            opts.force,
            opts.json,
        )?)
    } else {
        None
    };

    if opts.json {
        let mut value = json!({
            "current": current,
            "latest": latest,
            "updated": cli_updated,
            "path": exe_path.display().to_string(),
        });
        if let Some(jit) = jit_value {
            value["jit"] = jit;
        }
        println!("{}", serde_json::to_string(&value)?);
    } else {
        println!(
            "current={current} latest={latest} updated={cli_updated} path={}",
            exe_path.display()
        );
        if let Some(jit) = jit_value {
            println!(
                "jit_updated={} jit_installed={} jit_version={} dir={}",
                jit["updated"],
                jit["installed"],
                jit["version"].as_str().unwrap_or(""),
                jit["dir"].as_str().unwrap_or("")
            );
        }
    }
    Ok(())
}

fn emit_check(
    current: &str,
    latest: &str,
    tag: &str,
    update_available: bool,
    jit: Option<&Value>,
    json_output: bool,
) {
    if json_output {
        let value = json!({
            "current": current,
            "latest": latest,
            "tag": tag,
            "update_available": update_available,
            "jit": jit.cloned().unwrap_or(Value::Null),
        });
        println!("{value}");
        return;
    }
    println!("current={current}");
    println!("latest={latest}");
    println!("tag={tag}");
    println!("update_available={update_available}");
    if let Some(jit) = jit {
        println!(
            "jit_cached={} jit_version={} jit_differs={} jit_zip={}",
            jit["cached"],
            jit["version"].as_str().unwrap_or(""),
            jit["differs"],
            jit["zip"].as_str().unwrap_or("")
        );
    }
}

fn validate_jit_target(opts: &UpdateOptions) -> Result<PathBuf, CliError> {
    let dir = default_dir(opts.dir.clone());
    if !dir.is_dir() {
        return Err(CliError::install(format!(
            "服务器目录不存在: {}",
            dir.display()
        )));
    }
    let paths = ServerPaths::new(&dir);
    if !paths.entry.exists() {
        return Err(CliError::install(format!(
            "找不到服务器入口: {}",
            paths.entry.display()
        )));
    }
    let entry_is_wrapper = is_wrapper(&paths.entry);
    let backup = paths.backup();
    if entry_is_wrapper && !backup.exists() {
        return Err(CliError::install(format!(
            "入口已是 dstjit wrapper 但真身备份缺失: {}（先人工恢复或 uninstall）",
            backup.display()
        )));
    }
    if !entry_is_wrapper && backup.exists() && !opts.yes {
        return Err(CliError::usage(format!(
            "{} 不是 dstjit wrapper 且 {} 已存在；确认后加 --yes 覆盖入口（*_1 永不被覆盖）",
            paths.entry.display(),
            backup.display()
        )));
    }
    Ok(dir)
}

fn check_jit_cache(tag: Option<&str>, latest: &str) -> Result<Value, CliError> {
    let zip = release::jit_cache_path(tag)?;
    let cached = zip.is_file() && fs::metadata(&zip).map(|meta| meta.len() > 0).unwrap_or(false);
    let mut version = None;
    let mut commit = None;
    let mut differs = true;
    if cached
        && let Ok(Some(info)) = release::read_version_from_zip(&zip)
    {
        differs = release::normalize_version(&info.version) != latest;
        version = Some(info.version);
        commit = info.commit;
    }
    Ok(json!({
        "cached": cached,
        "zip": zip.display().to_string(),
        "version": version,
        "commit": commit,
        "latest": latest,
        "differs": differs,
    }))
}

fn update_cli(rel: &Release, exe_path: &Path) -> Result<(), CliError> {
    let zip_url = rel.asset_url(release::CLI_ZIP)?;
    let sums_url = rel.asset_url(release::SHA256SUMS)?;
    let work = TempWorkDir::new("cli-update");
    fs::create_dir_all(work.path()).map_err(|error| {
        CliError::new(6, format!("无法创建临时目录 {}: {error}", work.path().display()))
    })?;
    let zip_path = work.path().join(release::CLI_ZIP);

    let sums_bytes = release::fetch_text(&sums_url, "下载 SHA256SUMS")?;
    let sums_text = String::from_utf8_lossy(&sums_bytes);
    let expected = release::sha256_from_sums(&sums_text, release::CLI_ZIP)?;
    release::download_verified_zip_file(&zip_url, &expected, release::CLI_ZIP, &zip_path)?;

    let extracted = release::extract_zip(&zip_path, &["dstjit"], "cli-update-extract")?;
    let new_bin = extracted.path().join("dstjit");
    let bytes = fs::read(&new_bin)
        .map_err(|error| CliError::new(6, format!("读取新 CLI 失败 {}: {error}", new_bin.display())))?;
    replace_executable(exe_path, &bytes)?;
    Ok(())
}

fn replace_executable(exe_path: &Path, bytes: &[u8]) -> Result<(), CliError> {
    let parent = exe_path.parent().ok_or_else(|| {
        CliError::new(6, format!("可执行文件没有父目录: {}", exe_path.display()))
    })?;
    let name = exe_path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "dstjit".to_string());
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let tmp = parent.join(format!(".{name}.new.{}.{nanos}", std::process::id()));
    let result = (|| -> Result<(), CliError> {
        {
            let mut file = fs::File::create(&tmp).map_err(|error| {
                CliError::new(6, format!("创建临时文件 {} 失败: {error}", tmp.display()))
            })?;
            file.write_all(bytes).map_err(|error| {
                CliError::new(6, format!("写入临时文件 {} 失败: {error}", tmp.display()))
            })?;
            file.sync_all().ok();
        }
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755)).map_err(|error| {
            CliError::new(6, format!("设置权限 {} 失败: {error}", tmp.display()))
        })?;
        fs::rename(&tmp, exe_path).map_err(|error| {
            CliError::new(
                6,
                format!("替换可执行文件 {} 失败（已保留旧文件）: {error}", exe_path.display()),
            )
        })
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn update_jit(
    tag_arg: Option<&str>,
    rel: &Release,
    dir: &Path,
    yes: bool,
    force: bool,
    quiet: bool,
) -> Result<Value, CliError> {
    let cache = release::jit_cache_path(tag_arg)?;
    let cached_matches = !force
        && cache.is_file()
        && fs::metadata(&cache).map(|meta| meta.len() > 0).unwrap_or(false)
        && matches!(
            release::read_version_from_zip(&cache),
            Ok(Some(info))
                if release::normalize_version(&info.version) == rel.version
        );

    let downloaded = if cached_matches {
        false
    } else {
        let zip_url = rel.asset_url(release::JIT_ZIP)?;
        let sums_url = rel.asset_url(release::SHA256SUMS)?;
        release::download_verified_zip(&zip_url, &sums_url, release::JIT_ZIP, &cache)?;
        true
    };
    let source = if downloaded { "downloaded" } else { "cache" };
    let extracted = release::extract_zip(&cache, JIT_REQUIRED, "jit-update")?;
    let home = release::dstjit_home()?;
    let _ = release::persist_lua51ref(&home, extracted.path())?;
    let report = install::install_from_release_dir(
        dir,
        extracted.path(),
        None,
        yes,
        source,
        Some(&cache),
        quiet,
    )?;
    let updated = downloaded || report.changed;
    Ok(json!({
        "updated": updated,
        "version": rel.version,
        "installed": true,
        "dir": dir.display().to_string(),
        "source": source,
        "zip": cache.display().to_string(),
        "artifacts": report.artifacts,
    }))
}
