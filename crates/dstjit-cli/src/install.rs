//! `dstjit install` / `dstjit uninstall`：产物落位、wrapper 与一键恢复（幂等）。

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::log::CliLog;
use crate::util::{
    CliError, ServerPaths, WRAPPER_MARKER, absolutize, build_id_sha16, is_wrapper, sha256_bytes,
    sha256_file,
};

pub struct InstallOptions {
    pub dir: PathBuf,
    pub from: Option<PathBuf>,
    pub vm: Option<String>,
    pub yes: bool,
}

struct Release {
    shim: PathBuf,
    host: PathBuf,
    luajit: PathBuf,
    signatures: PathBuf,
    config: Option<PathBuf>,
}

pub fn run_install(opts: InstallOptions) -> Result<(), CliError> {
    let paths = ServerPaths::new(&opts.dir);
    fs::create_dir_all(&paths.root).map_err(|e| {
        CliError::install(format!(
            "无法创建或访问服务器目录 {}: {e}",
            paths.root.display()
        ))
    })?;
    if !paths.root.is_dir() {
        return Err(CliError::install(format!(
            "不是目录: {}",
            paths.root.display()
        )));
    }
    let log = CliLog::open(&paths.lib)
        .map_err(|e| CliError::install(format!("无法创建日志目录 {}: {e}", paths.lib.display())))?;
    log.line(
        "INFO",
        "install",
        "INSTALL_BEGIN",
        &format!(
            "dir={} from={:?} vm={:?}",
            paths.root.display(),
            opts.from,
            opts.vm
        ),
    );

    let release = resolve_release(opts.from.as_deref())?;
    let signature_build = load_signature_build_id(&release.signatures)?;

    let entry = paths.entry.clone();
    let backup = paths.backup();
    let entry_is_wrapper = is_wrapper(&entry);
    if entry_is_wrapper && !backup.exists() {
        return Err(CliError::install(format!(
            "入口已是 dstjit wrapper 但真身备份缺失: {}（先人工恢复或 uninstall）",
            backup.display()
        )));
    }
    if !entry.exists() {
        return Err(CliError::install(format!(
            "找不到服务器入口: {}",
            entry.display()
        )));
    }
    if !entry_is_wrapper && backup.exists() && !opts.yes {
        return Err(CliError::usage(format!(
            "{} 不是 dstjit wrapper 且 {} 已存在；确认后加 --yes 覆盖入口（*_1 永不被覆盖）",
            entry.display(),
            backup.display()
        )));
    }

    let mut artifacts = BTreeMap::new();
    for (label, src, dest) in [
        ("shim", &release.shim, paths.lib.join("libInjector.so")),
        ("host", &release.host, paths.lib.join("libdstjit_host.so")),
        (
            "libluajit",
            &release.luajit,
            paths.lib.join(
                release
                    .luajit
                    .file_name()
                    .map(|n| n.to_os_string())
                    .unwrap_or_else(|| "libluajit.so".into()),
            ),
        ),
        (
            "signatures",
            &release.signatures,
            paths.lib.join("signatures_server.json"),
        ),
    ] {
        let (hash, action) = copy_artifact(src, &dest)?;
        artifacts.insert(
            dest.file_name().unwrap().to_string_lossy().into_owned(),
            hash.clone(),
        );
        println!(
            "artifact={label} src={} dst={} sha256={hash} status={action}",
            src.display(),
            dest.display()
        );
        log.line(
            "INFO",
            "install",
            "INSTALL_ARTIFACT",
            &format!(
                "name={label} src={} dst={} sha256={hash} status={action}",
                src.display(),
                dest.display()
            ),
        );
    }

    let config_path = paths.lib.join("dstjit.json");
    let config_action = ensure_config(&config_path, &release.config, opts.vm.as_deref(), &paths)?;
    println!(
        "artifact=config dst={} status={config_action}",
        config_path.display()
    );
    log.line(
        "INFO",
        "install",
        "INSTALL_CONFIG",
        &format!("dst={} status={config_action}", config_path.display()),
    );

    // wrapper 是最后一步：先备份真身，再切换入口。
    if !entry_is_wrapper {
        fs::rename(&entry, &backup).map_err(|e| {
            CliError::install(format!(
                "备份真身失败 {} -> {}: {e}",
                entry.display(),
                backup.display()
            ))
        })?;
        println!("backup={}", backup.display());
    } else {
        println!("backup={} (existing)", backup.display());
    }

    let wrapper = render_wrapper(&paths, &backup);
    let wrapper_action = match write_if_changed(&entry, wrapper.as_bytes(), 0o755) {
        Ok(action) => action,
        Err(e) if !entry_is_wrapper => {
            // 切换后失败要回滚，保证原可执行文件仍在入口。
            let _ = fs::rename(&backup, &entry);
            return Err(CliError::install(format!("{e}；已回滚入口")));
        }
        Err(e) => return Err(e),
    };
    println!("wrapper={} status={wrapper_action}", entry.display());
    log.line(
        "INFO",
        "install",
        "INSTALL_WRAPPER",
        &format!("path={} status={wrapper_action}", entry.display()),
    );

    let real = if is_wrapper(&entry) {
        backup.clone()
    } else {
        entry.clone()
    };
    let real_build = build_id_sha16(&real)
        .map_err(|e| CliError::install(format!("无法计算真身 build_id {}: {e}", real.display())))?;
    if real_build != signature_build {
        println!(
            "WARN build_id mismatch real={real_build} signatures={signature_build} (不阻止安装；更新后重签)"
        );
        log.line(
            "WARN",
            "install",
            "SIGNATURE_STALE",
            &format!("real={real_build} signatures={signature_build}"),
        );
    }

    let vm = opts.vm.as_deref().unwrap_or("jit");
    let install_id = build_install_id(&artifacts, &real_build);
    let marker = json!({
        "install_id": install_id,
        "dstjit_version": env!("CARGO_PKG_VERSION"),
        "vm": vm,
        "backup": backup.display().to_string(),
        "real_build_id": real_build,
        "signature_build_id": signature_build,
        "artifacts": artifacts,
    });
    write_atomic(
        &paths.lib.join("install.json"),
        serde_json::to_string_pretty(&marker).unwrap().as_bytes(),
        0o644,
    )?;
    println!("install_id={install_id}");
    log.line(
        "INFO",
        "install",
        "INSTALL_OK",
        &format!("install_id={install_id} vm={vm} real_build={real_build}"),
    );
    Ok(())
}

pub fn run_uninstall(dir: &Path) -> Result<(), CliError> {
    let paths = ServerPaths::new(dir);
    let entry = paths.entry.clone();
    let backup = paths.backup();

    let mut log = None;
    if paths.lib.is_dir() {
        log = CliLog::open(&paths.lib).ok();
        if let Some(log) = &log {
            log.line(
                "INFO",
                "uninstall",
                "UNINSTALL_BEGIN",
                &format!("dir={}", paths.root.display()),
            );
        }
    }

    let entry_is_wrapper = is_wrapper(&entry);
    if entry_is_wrapper {
        if !backup.exists() {
            return Err(CliError::install(format!(
                "入口是 dstjit wrapper 但真身备份缺失: {}",
                backup.display()
            )));
        }
        fs::remove_file(&entry).map_err(|e| {
            CliError::install(format!("删除 wrapper 失败 {}: {e}", entry.display()))
        })?;
        fs::rename(&backup, &entry).map_err(|e| {
            CliError::install(format!(
                "恢复真身失败 {} -> {}: {e}",
                backup.display(),
                entry.display()
            ))
        })?;
        println!("restored={}", entry.display());
    } else if backup.exists() {
        return Err(CliError::install(format!(
            "入口不是 dstjit wrapper，但存在备份 {}；不猜测真身，拒绝删除任何文件",
            backup.display()
        )));
    } else {
        println!("uninstall: already clean ({})", paths.root.display());
    }

    if paths.lib.exists() {
        fs::remove_dir_all(&paths.lib)
            .map_err(|e| CliError::install(format!("删除 {} 失败: {e}", paths.lib.display())))?;
        println!("removed={}", paths.lib.display());
    }
    if let Some(log) = &log {
        log.line("INFO", "uninstall", "UNINSTALL_OK", "done");
    }
    Ok(())
}

fn resolve_release(explicit: Option<&Path>) -> Result<Release, CliError> {
    let mut candidates = Vec::new();
    if let Some(dir) = explicit {
        candidates.push(absolutize(dir));
    } else {
        if let Some(dir) = std::env::var_os("DSTJIT_RELEASE_DIR") {
            candidates.push(absolutize(Path::new(&dir)));
        }
        candidates.push(PathBuf::from("/usr/local/lib/dstjit/release"));
        if let Ok(exe) = std::env::current_exe()
            && let Some(parent) = exe.parent()
        {
            candidates.push(parent.join("release"));
        }
        candidates.push(absolutize(Path::new(".")));
    }

    let mut tried = Vec::new();
    for dir in candidates {
        tried.push(dir.display().to_string());
        if let Some(release) = inspect_release(&dir) {
            println!("release={}", dir.display());
            return Ok(release);
        }
    }
    Err(CliError::install(format!(
        "发布目录不完整（需要 shim/host/libluajit）；已尝试: {}",
        tried.join(", ")
    )))
}

fn inspect_release(dir: &Path) -> Option<Release> {
    if !dir.is_dir() {
        return None;
    }
    let shim = find_shim(dir)?;
    let host = find_named(dir, &["libdstjit_host.so"], "libdstjit_host")?;
    let luajit = find_luajit(dir)?;
    let signatures = dir.join("signatures_server.json");
    let config = [
        dir.join("dstjit.json"),
        PathBuf::from("/config/dstjit.json"),
    ]
    .into_iter()
    .find(|p| p.is_file());
    Some(Release {
        shim,
        host,
        luajit,
        signatures,
        config,
    })
}

fn find_shim(dir: &Path) -> Option<PathBuf> {
    find_named(
        dir,
        &["libInjector.so", "libdstjit_shim.so"],
        "libdstjit_shim",
    )
    .or_else(|| find_named(dir, &["libInjector.so"], "libInjector"))
}

fn find_luajit(dir: &Path) -> Option<PathBuf> {
    for exact in ["libluajit-5.1.so.2", "libluajit.so"] {
        let path = dir.join(exact);
        if path.is_file() {
            return Some(path);
        }
    }
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).ok()? {
        let path = entry.ok()?.path();
        if !path.is_file() {
            continue;
        }
        let name = path.file_name()?.to_string_lossy().into_owned();
        if (name.starts_with("libluajit") || name.starts_with("liblua51")) && name.contains(".so") {
            found.push(path);
        }
    }
    found.sort();
    found.into_iter().next()
}

fn find_named(dir: &Path, exact: &[&str], prefix: &str) -> Option<PathBuf> {
    for name in exact {
        let path = dir.join(name);
        if path.is_file() {
            return Some(path);
        }
    }
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).ok()? {
        let path = entry.ok()?.path();
        if !path.is_file() {
            continue;
        }
        let name = path.file_name()?.to_string_lossy().into_owned();
        if name.starts_with(prefix) && name.contains(".so") {
            found.push(path);
        }
    }
    found.sort();
    found.into_iter().next()
}

fn load_signature_build_id(path: &Path) -> Result<String, CliError> {
    if !path.is_file() {
        return Err(CliError::signature(format!(
            "签名文件缺失: {}",
            path.display()
        )));
    }
    let db = dstjit_sig::SignatureDb::load_frozen(path)
        .map_err(|e| CliError::signature(format!("签名文件无法解析 {}: {e}", path.display())))?;
    if db.build_id.sha16.is_empty() {
        return Err(CliError::signature(format!(
            "签名文件缺 build_id: {}",
            path.display()
        )));
    }
    Ok(db.build_id.sha16)
}

fn copy_artifact(src: &Path, dest: &Path) -> Result<(String, &'static str), CliError> {
    let bytes = fs::read(src)
        .map_err(|e| CliError::install(format!("读取产物 {} 失败: {e}", src.display())))?;
    let hash = sha256_bytes(&bytes);
    if dest.is_file()
        && let Ok(existing) = sha256_file(dest)
        && existing == hash
    {
        return Ok((hash, "unchanged"));
    }
    let mode = fs::metadata(src)
        .map(|m| m.permissions().mode() & 0o777)
        .unwrap_or(0o755);
    write_atomic(dest, &bytes, mode)?;
    Ok((hash, "copied"))
}

fn ensure_config(
    dest: &Path,
    source: &Option<PathBuf>,
    vm: Option<&str>,
    paths: &ServerPaths,
) -> Result<&'static str, CliError> {
    if dest.is_file() {
        if let Some(vm) = vm {
            patch_config_vm(dest, vm)?;
            return Ok("updated-vm");
        }
        return Ok("kept");
    }

    let vm = vm.unwrap_or("jit");
    let text = match source {
        Some(src) => fs::read(src)
            .map_err(|e| CliError::install(format!("读取配置模板 {} 失败: {e}", src.display())))?,
        None => builtin_config(vm, paths).into_bytes(),
    };
    write_atomic(dest, &text, 0o644)?;
    Ok("copied")
}

fn builtin_config(vm: &str, paths: &ServerPaths) -> String {
    let game = if vm == "puc" { "game" } else { "jit" };
    let signatures = paths.lib.join("signatures_server.json");
    let value = json!({
        // dstjit-common / CLI 读取的键
        "LuaVmType": game,
        "DisableJITWhenServer": false,
        "FailSafePolicy": "RunGameAndLogError",
        "EnabledGenGC": true,
        "log_level": "info",
        // dstjit-host 读取的键（snake_case）
        "lua_vm_type": game,
        "disable_jit_when_server": false,
        "fail_safe": "run_game_and_log_error",
        "signatures": signatures.display().to_string(),
        "sentinel_dir": paths.lib.display().to_string(),
    });
    format!("{}\n", serde_json::to_string_pretty(&value).unwrap())
}

fn patch_config_vm(path: &Path, vm: &str) -> Result<(), CliError> {
    let text = fs::read_to_string(path)
        .map_err(|e| CliError::install(format!("读取 {} 失败: {e}", path.display())))?;
    let mut value: Value = serde_json::from_str(&text)
        .map_err(|e| CliError::install(format!("配置 JSON 非法 {}: {e}", path.display())))?;
    let game = if vm == "puc" { "game" } else { "jit" };
    let Some(obj) = value.as_object_mut() else {
        return Err(CliError::install(format!(
            "配置顶层不是对象: {}",
            path.display()
        )));
    };
    obj.insert("LuaVmType".into(), json!(game));
    obj.insert("lua_vm_type".into(), json!(game));
    obj.insert("DisableJITWhenServer".into(), json!(false));
    obj.insert("disable_jit_when_server".into(), json!(false));
    let text = format!("{}\n", serde_json::to_string_pretty(&value).unwrap());
    write_atomic(path, text.as_bytes(), 0o644)
}

fn render_wrapper(paths: &ServerPaths, backup: &Path) -> String {
    let lib = shell_quote(&paths.lib.to_string_lossy());
    let bin_lib = shell_quote(&paths.bin64.join("lib64").to_string_lossy());
    let shim = shell_quote(&paths.lib.join("libInjector.so").to_string_lossy());
    let backup = shell_quote(&backup.to_string_lossy());
    format!(
        "#!/bin/sh\n{WRAPPER_MARKER}\n\
         if [ ! -e {backup} ]; then\n\
         \x20 echo \"dstjit: real server binary missing: \"{backup} >&2\n\
         \x20 exit 5\n\
         fi\n\
         export LD_PRELOAD={shim}\n\
         export LD_LIBRARY_PATH={lib}:{bin_lib}\n\
         exec {backup} \"$@\"\n"
    )
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn write_if_changed(path: &Path, bytes: &[u8], mode: u32) -> Result<&'static str, CliError> {
    if let Ok(existing) = fs::read(path)
        && existing == bytes
    {
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
        return Ok("unchanged");
    }
    write_atomic(path, bytes, mode).map(|()| "written")
}

fn write_atomic(path: &Path, bytes: &[u8], mode: u32) -> Result<(), CliError> {
    let parent = path
        .parent()
        .ok_or_else(|| CliError::install(format!("路径没有父目录: {}", path.display())))?;
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".{}.tmp.{}",
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "dstjit".into()),
        std::process::id()
    ));
    {
        let mut file = fs::File::create(&tmp)
            .map_err(|e| CliError::install(format!("创建临时文件 {} 失败: {e}", tmp.display())))?;
        file.write_all(bytes)
            .map_err(|e| CliError::install(format!("写入临时文件 {} 失败: {e}", tmp.display())))?;
        file.sync_all().ok();
    }
    fs::set_permissions(&tmp, fs::Permissions::from_mode(mode))
        .map_err(|e| CliError::install(format!("设置权限 {} 失败: {e}", tmp.display())))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        CliError::install(format!("替换 {} 失败: {e}", path.display()))
    })?;
    Ok(())
}

fn build_install_id(artifacts: &BTreeMap<String, String>, real_build: &str) -> String {
    let mut seed = String::new();
    for (name, hash) in artifacts {
        seed.push_str(name);
        seed.push(':');
        seed.push_str(hash);
        seed.push(';');
    }
    seed.push_str("real:");
    seed.push_str(real_build);
    sha256_bytes(seed.as_bytes())[..16].to_string()
}
