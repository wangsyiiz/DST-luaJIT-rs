//! `dstjit mod`：add / list / info / remove / search。
//!
//! 文件统一放在 `<install>/mods/<modid>/`，并在
//! `<install>/mods/dedicated_server_mods_setup.lua` 登记；只有 `--enable` 才写
//! `<cluster>/<shard>/modoverrides.lua`。

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;

use serde_json::{Value, json};

use crate::cluster;
use crate::log::CliLog;
use crate::lua_value::{LuaTable, LuaValue};
use crate::mod_info::PucLua;
use crate::steam;
use crate::util::{CliError, ServerPaths, default_dir};

pub struct AddOptions {
    pub modid: String,
    pub dir: Option<PathBuf>,
    pub cluster: Option<String>,
    pub enable: bool,
    pub shard: Option<String>,
    pub steamcmd: Option<PathBuf>,
    /// 输出单行 JSON（`dstjit serve` 等程序调用时使用）。
    pub json: bool,
    /// stdout 每行一个 JSON 事件（下载/更新队列使用）。
    pub json_events: bool,
    /// 下载后让 steamcmd 校验文件（`mod update` 使用）。
    pub validate: bool,
}

pub struct ListOptions {
    pub dir: Option<PathBuf>,
    pub cluster: Option<String>,
    pub json: bool,
}

pub struct RemoveOptions {
    pub modid: String,
    pub dir: Option<PathBuf>,
    pub cluster: Option<String>,
    pub purge_overrides: bool,
    pub shard: Option<String>,
    pub json: bool,
}

pub struct SearchOptions {
    pub keyword: String,
    pub dir: Option<PathBuf>,
    pub local_only: bool,
    pub api_key: Option<String>,
    pub json: bool,
}

pub fn run_add(opts: AddOptions) -> Result<(), CliError> {
    let raw = opts.modid.clone();
    let modid = match parse_modid(&raw) {
        Ok(modid) => modid,
        Err(error) => {
            if opts.json_events {
                emit_event(json!({
                    "event": "error",
                    "id": raw,
                    "error": error.message,
                }));
            }
            return Err(error);
        }
    };
    if opts.json_events {
        emit_event(json!({ "event": "start", "id": modid }));
    }
    match run_add_inner(&modid, &opts) {
        Ok(report) => {
            if opts.json_events {
                emit_event(json!({
                    "event": "done",
                    "id": modid,
                    "files": report.files,
                    "size_kb": report.size.div_ceil(1024),
                }));
            }
            Ok(())
        }
        Err(error) => {
            if opts.json_events {
                emit_event(json!({
                    "event": "error",
                    "id": modid,
                    "error": error.message,
                }));
            }
            Err(error)
        }
    }
}

struct AddReport {
    size: u64,
    files: u64,
}

fn run_add_inner(modid: &str, opts: &AddOptions) -> Result<AddReport, CliError> {
    let quiet = opts.json || opts.json_events;
    let dir = default_dir(opts.dir.clone());
    let mods = dir.join("mods");
    fs::create_dir_all(&mods)
        .map_err(|e| CliError::install(format!("无法创建 mod 目录 {}: {e}", mods.display())))?;
    let log = open_log(&dir)?;
    log.line(
        "INFO",
        "mod",
        "MOD_ADD_BEGIN",
        &format!("modid={modid} dir={}", dir.display()),
    );

    let enable_targets = if opts.enable {
        let cluster = cluster::resolve(&dir, opts.cluster.as_deref())?;
        let selector = opts.shard.as_deref().unwrap_or("all");
        Some(
            cluster::select_shards(&cluster, Some(selector))?
                .into_iter()
                .cloned()
                .collect::<Vec<_>>(),
        )
    } else {
        None
    };

    // `mod update` 必须重新问 steamcmd 拿最新版本，不能回落到旧本地缓存。
    let source = if opts.validate {
        None
    } else {
        find_local_content(&dir, modid)
    };
    let mut download = "none";
    let mut download_staging: Option<PathBuf> = None;
    let installed = if let Some(source) = source {
        download = "local-cache";
        if !quiet {
            println!("download=local-cache source={}", source.display());
        }
        if opts.json_events {
            emit_event(json!({ "event": "staged" }));
        }
        install_content(&source, &mods.join(modid), modid)?;
        true
    } else if let Some(steamcmd) = steam::resolve_steamcmd(opts.steamcmd.as_deref()) {
        download = "steamcmd";
        if !quiet {
            println!("download=steamcmd path={}", steamcmd.display());
        }
        let staging = mods.join(format!(".download-{modid}-{}", std::process::id()));
        let source = download_with_steamcmd(
            &dir,
            modid,
            &steamcmd,
            &staging,
            &log,
            opts.validate,
            opts.json_events,
        )?;
        if opts.json_events {
            emit_event(json!({ "event": "staged" }));
        }
        install_content(&source, &mods.join(modid), modid)?;
        sync_downloaded_acf(&dir, &staging, modid, &log);
        download_staging = Some(staging);
        true
    } else {
        if opts.steamcmd.is_some() {
            return Err(CliError::install("指定的 steamcmd 不存在或不可执行"));
        }
        if opts.json_events {
            log.line(
                "WARN",
                "mod",
                "MOD_NO_STEAMCMD",
                &format!("modid={modid} registered only"),
            );
            return Err(CliError::steam("steamcmd 不存在或不可执行，未完成下载"));
        }
        if !quiet {
            println!(
                "WARN steamcmd 不可用：只登记 dedicated_server_mods_setup.lua，由服务端自行下载"
            );
        }
        log.line(
            "WARN",
            "mod",
            "MOD_NO_STEAMCMD",
            &format!("modid={modid} registered only"),
        );
        false
    };

    if installed {
        let installed_dir = mods.join(modid);
        if !installed_dir.join("modinfo.lua").is_file() {
            return Err(CliError::install(format!(
                "下载内容缺 modinfo.lua，保留现场: {}",
                installed_dir.display()
            )));
        }
    }

    update_setup(&mods, modid, true)?;
    if let Some(staging) = download_staging {
        let _ = fs::remove_dir_all(&staging);
    }
    let mut enabled = Vec::new();
    if let Some(targets) = enable_targets {
        for shard in targets {
            write_override(&shard.dir, modid)?;
            enabled.push(shard.name);
        }
    }

    let installed_dir = mods.join(modid);
    let name = load_name(&installed_dir, modid);
    let size = dir_size(&installed_dir);
    let files = count_files(&installed_dir);
    if opts.json && !opts.json_events {
        println!(
            "{}",
            json!({
                "modid": modid,
                "name": name,
                "size": size,
                "dir": installed_dir.to_string_lossy(),
                "setup": setup_path(&mods).to_string_lossy(),
                "installed": installed,
                "download": download,
                "enabled": enabled,
            })
        );
    } else if !quiet {
        println!(
            "mod={modid} name={name} size={size} dir={} setup={} installed={installed} enabled={}",
            installed_dir.display(),
            setup_path(&mods).display(),
            if enabled.is_empty() {
                "none".to_string()
            } else {
                enabled.join(",")
            }
        );
    }
    log.line(
        "INFO",
        "mod",
        "MOD_ADD_OK",
        &format!(
            "modid={modid} installed={installed} enabled={}",
            enabled.join(",")
        ),
    );
    Ok(AddReport { size, files })
}

fn emit_event(event: Value) {
    println!("{event}");
}

/// 把 steamcmd 在暂存目录写下的 `appworkshop_322330.acf` 条目同步回服务器：
/// 始终写入 `<dir>/steamapps/workshop/appworkshop_322330.acf`，并镜像到
/// `<dir>/ugc_mods/*/*/appworkshop_322330.acf` 中已经登记该 mod 的清单。
fn sync_downloaded_acf(dir: &Path, staging: &Path, modid: &str, log: &CliLog) {
    let source = staging.join("steamapps/workshop/appworkshop_322330.acf");
    if !source.is_file() {
        log.line(
            "WARN",
            "mod",
            "MOD_ACF_MISSING",
            &format!("staging={} modid={modid}", source.display()),
        );
        return;
    }
    let central = dir.join("steamapps/workshop/appworkshop_322330.acf");
    match crate::acf::merge_workshop_item(&source, &central, modid) {
        Ok(true) => log.line(
            "INFO",
            "mod",
            "MOD_ACF_SYNC",
            &format!("path={} modid={modid}", central.display()),
        ),
        Ok(false) => log.line(
            "WARN",
            "mod",
            "MOD_ACF_MISS",
            &format!("source={} modid={modid}", source.display()),
        ),
        Err(error) => log.line(
            "WARN",
            "mod",
            "MOD_ACF_SYNC_FAIL",
            &format!("path={} modid={modid} err={error}", central.display()),
        ),
    }
    let ugc_root = dir.join("ugc_mods");
    let Ok(clusters) = fs::read_dir(&ugc_root) else {
        return;
    };
    for cluster in clusters.flatten() {
        let Ok(shards) = fs::read_dir(cluster.path()) else {
            continue;
        };
        for shard in shards.flatten() {
            let dest = shard.path().join("appworkshop_322330.acf");
            if !dest.is_file() || !crate::acf::has_workshop_item(&dest, modid) {
                continue;
            }
            match crate::acf::merge_workshop_item(&source, &dest, modid) {
                Ok(true) => log.line(
                    "INFO",
                    "mod",
                    "MOD_ACF_SYNC",
                    &format!("path={} modid={modid}", dest.display()),
                ),
                Ok(false) => {}
                Err(error) => log.line(
                    "WARN",
                    "mod",
                    "MOD_ACF_SYNC_FAIL",
                    &format!("path={} modid={modid} err={error}", dest.display()),
                ),
            }
        }
    }
}

pub fn run_list(opts: ListOptions) -> Result<(), CliError> {
    let dir = default_dir(opts.dir);
    let mods = dir.join("mods");
    let log = open_log(&dir)?;
    let (shards, locale) = match cluster::resolve(&dir, opts.cluster.as_deref()) {
        Ok(cluster) => {
            let locale = cluster::language(&cluster.root);
            (cluster.shards, locale)
        }
        Err(e) if opts.cluster.is_none() && !dir.join("DoNotStarveTogether").is_dir() => {
            if opts.json {
                eprintln!("WARN 未找到 cluster（{}），只列文件", e.message);
            } else {
                println!("WARN 未找到 cluster（{}），只列文件", e.message);
            }
            (Vec::new(), "en".to_string())
        }
        Err(e) => return Err(e),
    };
    let modids = list_modids(&mods)?;
    let puc = PucLua::load_with_dir(None, Some(dir.as_path())).ok();

    if opts.json {
        let setup = setup_ids(&mods);
        let mut ids = modids.clone();
        for id in &setup {
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
        ids.sort();
        let mut records = Vec::new();
        for modid in &ids {
            let mod_dir = mods.join(modid);
            let installed = mod_dir.join("modinfo.lua").is_file();
            let name = if installed {
                puc.as_ref()
                    .map(|puc| puc.read(&mod_dir, modid, &locale))
                    .and_then(|info| info.ok.then_some(info.name.unwrap_or_default()))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            let size_kb = dir_size(&mod_dir).div_ceil(1024);
            let mut enabled = serde_json::Map::new();
            let mut options = serde_json::Map::new();
            for shard in &shards {
                enabled.insert(
                    shard.name.clone(),
                    json!(override_enabled(&shard.dir, modid)),
                );
                options.insert(shard.name.clone(), override_options(&shard.dir, modid));
            }
            records.push(json!({
                "id": modid,
                "name": name,
                "installed": installed,
                "size_kb": size_kb,
                "enabled": enabled,
                "configuration_options": options,
            }));
        }
        println!("{}", json!({ "mods": records, "setup": setup }));
        log.line(
            "INFO",
            "mod",
            "MOD_LIST",
            &format!("mods={} shards={}", ids.len(), shards.len()),
        );
        return Ok(());
    }

    for modid in &modids {
        let mod_dir = mods.join(modid);
        let name = puc
            .as_ref()
            .map(|puc| puc.read(&mod_dir, modid, "en"))
            .and_then(|info| info.ok.then_some(info.name.unwrap_or_default()))
            .unwrap_or_default();
        let size = dir_size(&mod_dir);
        let mut text_states = Vec::new();
        for shard in &shards {
            let enabled = override_enabled(&shard.dir, modid);
            text_states.push(format!("{}={}", shard.name, enabled));
        }
        println!(
            "modid={modid} name={name} size={size} shards={}",
            if text_states.is_empty() {
                "n/a".to_string()
            } else {
                text_states.join(",")
            }
        );
    }
    log.line(
        "INFO",
        "mod",
        "MOD_LIST",
        &format!("mods={} shards={}", modids.len(), shards.len()),
    );
    Ok(())
}

pub fn run_remove(opts: RemoveOptions) -> Result<(), CliError> {
    let modid = parse_modid(&opts.modid)?;
    let dir = default_dir(opts.dir);
    let mods = dir.join("mods");
    let log = open_log(&dir)?;
    let targets = if opts.purge_overrides {
        let cluster = cluster::resolve(&dir, opts.cluster.as_deref())?;
        let selector = opts.shard.as_deref().unwrap_or("all");
        Some(
            cluster::select_shards(&cluster, Some(selector))?
                .into_iter()
                .cloned()
                .collect::<Vec<_>>(),
        )
    } else {
        None
    };

    let mod_dir = mods.join(&modid);
    let had_files = mod_dir.exists();
    let had_setup = setup_ids(&mods).iter().any(|known| known == &modid);
    let mut overrides_removed = serde_json::Map::new();
    let mut errors = Vec::new();
    if mod_dir.exists() {
        fs::remove_dir_all(&mod_dir)
            .map_err(|e| CliError::install(format!("删除 {} 失败: {e}", mod_dir.display())))?;
        if !opts.json {
            println!("removed={}", mod_dir.display());
        }
    } else if !opts.json {
        println!("removed=n/a (not present)");
    }
    update_setup(&mods, &modid, false)?;
    if !opts.json {
        println!("setup_updated={}", setup_path(&mods).display());
    }
    let setup_removed = had_setup && !setup_ids(&mods).iter().any(|known| known == &modid);

    if let Some(targets) = targets {
        for shard in targets {
            let present = override_present(&shard.dir, &modid);
            match remove_override(&shard.dir, &modid) {
                Ok(()) => {
                    if opts.json {
                        overrides_removed.insert(shard.name.clone(), json!(present));
                    } else {
                        println!("purged_override shard={}", shard.name);
                    }
                }
                Err(error) => {
                    if opts.json {
                        errors.push(json!({
                            "shard": shard.name,
                            "error": error.message,
                        }));
                    } else {
                        return Err(error);
                    }
                }
            }
        }
    } else if !opts.json {
        println!("WARN modoverrides 未清理（未指定 --purge-overrides）；条目仍指向已删除的 mod");
    }

    if opts.json {
        println!(
            "{}",
            json!({
                "id": modid,
                "removed_files": had_files,
                "setup_removed": setup_removed,
                "overrides_removed": overrides_removed,
                "purge_overrides": opts.purge_overrides,
                "errors": errors,
            })
        );
        if !errors.is_empty() {
            return Err(CliError::new(5, ""));
        }
    }
    log.line("INFO", "mod", "MOD_REMOVE", &format!("modid={modid}"));
    Ok(())
}

pub fn run_search(opts: SearchOptions) -> Result<(), CliError> {
    let dir = default_dir(opts.dir);
    let mods = dir.join("mods");
    let keyword = opts.keyword.trim().to_ascii_lowercase();
    let puc = PucLua::load_with_dir(None, Some(dir.as_path())).ok();
    let mut local = Vec::new();
    let mut local_records = Vec::new();
    for modid in list_modids(&mods)? {
        let mod_dir = mods.join(&modid);
        let name = puc
            .as_ref()
            .map(|puc| puc.read(&mod_dir, &modid, "en"))
            .and_then(|info| info.ok.then_some(info.name.unwrap_or_default()))
            .unwrap_or_default();
        if modid.to_ascii_lowercase().starts_with(&keyword)
            || name.to_ascii_lowercase().contains(&keyword)
        {
            if opts.json {
                local_records.push(json!({ "id": modid, "name": name }));
            } else {
                println!("source=local modid={modid} name={name}");
            }
            local.push(modid);
        }
    }

    let api_key = opts
        .api_key
        .or_else(|| std::env::var("STEAM_API_KEY").ok())
        .filter(|key| !key.trim().is_empty());
    let Some(key) = api_key.filter(|_| !opts.local_only) else {
        let reason = if opts.local_only {
            "local only"
        } else {
            "no api key"
        };
        if opts.json {
            println!(
                "{}",
                json!({ "local": local_records, "workshop": null, "reason": reason })
            );
        } else {
            println!("只能搜本地（未提供 STEAM_API_KEY）");
        }
        return Ok(());
    };
    let output = Command::new("curl")
        .arg("-fsS")
        .arg("--get")
        .arg("https://api.steampowered.com/IPublishedFileService/QueryFiles/v1/")
        .arg("--data-urlencode")
        .arg(format!("key={key}"))
        .arg("--data-urlencode")
        .arg("appid=322330")
        .arg("--data-urlencode")
        .arg(format!("search_text={}", opts.keyword))
        .arg("--data-urlencode")
        .arg("numperpage=20")
        .arg("--data-urlencode")
        .arg("return_short_description=false")
        .output();
    let output = match output {
        Ok(output) if output.status.success() => output,
        Ok(output) => {
            let reason = String::from_utf8_lossy(&output.stderr).trim().to_string();
            if opts.json {
                println!(
                    "{}",
                    json!({
                        "local": local_records,
                        "workshop": null,
                        "reason": if reason.is_empty() { "steam api failed" } else { &reason },
                    })
                );
            } else {
                eprintln!("steam API failed: {reason}");
            }
            return Err(CliError::new(3, ""));
        }
        Err(e) => {
            if opts.json {
                let reason = format!("steam api failed: {e}");
                println!(
                    "{}",
                    json!({ "local": local_records, "workshop": null, "reason": reason })
                );
            } else {
                eprintln!("steam API failed: {e}");
            }
            return Err(CliError::new(3, ""));
        }
    };
    let value: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| CliError::new(3, format!("steam API JSON 非法: {e}")))?;
    let items = value
        .pointer("/response/publishedfiledetails")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut workshop = Vec::new();
    for item in items {
        let id = item
            .get("publishedfileid")
            .and_then(|v| v.as_str())
            .unwrap_or("n/a");
        if local.iter().any(|local| local == id) {
            continue;
        }
        let name = item.get("title").and_then(|v| v.as_str()).unwrap_or("n/a");
        if opts.json {
            workshop.push(json!({ "id": id, "name": name }));
        } else {
            println!("source=steam modid={id} name={name}");
        }
    }
    if opts.json {
        println!(
            "{}",
            json!({ "local": local_records, "workshop": workshop, "reason": null })
        );
    }
    Ok(())
}

fn open_log(dir: &Path) -> Result<CliLog, CliError> {
    let lib = ServerPaths::new(dir).lib;
    CliLog::open(&lib)
        .map_err(|e| CliError::install(format!("无法创建日志目录 {}: {e}", lib.display())))
}

pub(crate) fn parse_modid(raw: &str) -> Result<String, CliError> {
    let raw = raw.trim();
    if !raw.is_empty() && raw.chars().all(|c| c.is_ascii_digit()) {
        return Ok(raw.to_string());
    }
    if let Some(digits) = raw.strip_prefix("workshop-")
        && !digits.is_empty()
        && digits.chars().all(|c| c.is_ascii_digit())
    {
        return Ok(digits.to_string());
    }
    for marker in ["?id=", "&id="] {
        if let Some(pos) = raw.find(marker) {
            let digits: String = raw[pos + marker.len()..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if !digits.is_empty() {
                return Ok(digits);
            }
        }
    }
    Err(CliError::usage(format!("非法 modid 或创意工坊 URL: {raw}")))
}

pub(crate) fn setup_path(mods: &Path) -> PathBuf {
    mods.join("dedicated_server_mods_setup.lua")
}

pub(crate) fn update_setup(mods: &Path, modid: &str, add: bool) -> Result<(), CliError> {
    fs::create_dir_all(mods)?;
    let path = setup_path(mods);
    let text = fs::read_to_string(&path).unwrap_or_default();
    let mut lines: Vec<String> = text.lines().map(ToString::to_string).collect();
    let is_entry = |line: &str| {
        let line = line.trim();
        line.contains(&format!("\"{modid}\""))
            && (line.contains("ServerModSetup")
                || line.contains("ServerModCollectionSetup")
                || line.contains("workshop_download_item"))
    };
    if add {
        if !lines.iter().any(|line| is_entry(line)) {
            lines.push(format!("ServerModSetup(\"{modid}\")"));
        }
    } else {
        lines.retain(|line| !is_entry(line));
    }
    let mut text = lines.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    write_atomic(&path, text.as_bytes())?;
    Ok(())
}

fn find_local_content(dir: &Path, modid: &str) -> Option<PathBuf> {
    local_content_candidates(dir, modid)
        .into_iter()
        .find(|path| path.is_dir())
}

fn local_content_candidates(dir: &Path, modid: &str) -> Vec<PathBuf> {
    let mut candidates = vec![dir.join("steamapps/workshop/content/322330").join(modid)];
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        candidates.push(home.join(format!(
            ".steam/steam/steamapps/workshop/content/322330/{modid}"
        )));
        candidates.push(home.join(format!("Steam/steamapps/workshop/content/322330/{modid}")));
    }
    candidates
}

fn download_with_steamcmd(
    dir: &Path,
    modid: &str,
    steamcmd: &Path,
    staging: &Path,
    log: &CliLog,
    validate: bool,
    json_events: bool,
) -> Result<PathBuf, CliError> {
    let _ = fs::remove_dir_all(staging);
    fs::create_dir_all(staging).map_err(|e| {
        CliError::install(format!("无法创建下载暂存目录 {}: {e}", staging.display()))
    })?;
    let mut command = Command::new(steamcmd);
    command
        .arg("+force_install_dir")
        .arg(staging)
        .arg("+login")
        .arg("anonymous")
        .arg("+workshop_download_item")
        .arg("322330")
        .arg(modid);
    if validate {
        command.arg("validate");
    }
    command
        .arg("+quit")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|e| CliError::steam(format!("无法启动 steamcmd {}: {e}", steamcmd.display())))?;

    // steamcmd 的进度行用 `\r` 刷新，必须按 `\r`/`\n` 一起切行。
    let (tx, rx) = mpsc::channel::<(bool, String)>();
    let mut readers = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        readers.push(spawn_line_reader(stdout, false, tx.clone()));
    }
    if let Some(stderr) = child.stderr.take() {
        readers.push(spawn_line_reader(stderr, true, tx.clone()));
    }
    drop(tx);

    let mut full = String::new();
    drain_lines(&rx, |is_stderr, line| {
        if json_events
            && !is_stderr
            && let Some(progress) = parse_steam_progress(line)
        {
            emit_event(json!({
                "event": "progress",
                "id": modid,
                "percent": progress.percent,
                "bytes": progress.bytes,
                "total": progress.total,
            }));
        }
        full.push_str(line);
        full.push('\n');
    });
    for reader in readers {
        let _ = reader.join();
    }
    let status = child
        .wait()
        .map_err(|e| CliError::steam(format!("等待 steamcmd 退出失败: {e}")))?;
    log.steam_raw(&full);
    if !status.success() {
        return Err(CliError::steam(format!(
            "steamcmd workshop_download_item {modid} 失败（exit={:?}）",
            status.code()
        )));
    }
    // steamcmd 实际布局：正常落在 <force_install_dir>/steamapps/workshop/content/322330/<id>；
    // 部分版本/参数下会直接落在 <force_install_dir>/<id>。最后再兼容已有本地缓存。
    let mut candidates = vec![
        staging
            .join("steamapps/workshop/content/322330")
            .join(modid),
        staging.join(modid),
    ];
    candidates.extend(local_content_candidates(dir, modid));
    if let Some(found) = candidates.into_iter().find(|path| path.is_dir()) {
        return Ok(found);
    }
    Err(CliError::install(format!(
        "steamcmd 报告成功但找不到 322330/{modid} 的下载内容，staging={}",
        staging.display()
    )))
}

fn spawn_line_reader<R: Read + Send + 'static>(
    mut reader: R,
    is_stderr: bool,
    tx: mpsc::Sender<(bool, String)>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut buf = [0u8; 4096];
        let mut pending = Vec::new();
        loop {
            let count = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(count) => count,
                Err(_) => break,
            };
            for byte in &buf[..count] {
                if *byte == b'\n' || *byte == b'\r' {
                    if !pending.is_empty() {
                        let line = String::from_utf8_lossy(&pending).trim().to_string();
                        pending.clear();
                        if !line.is_empty() && tx.send((is_stderr, line)).is_err() {
                            return;
                        }
                    }
                } else {
                    pending.push(*byte);
                }
            }
        }
        if !pending.is_empty() {
            let line = String::from_utf8_lossy(&pending).trim().to_string();
            if !line.is_empty() {
                let _ = tx.send((is_stderr, line));
            }
        }
    })
}

fn drain_lines(rx: &mpsc::Receiver<(bool, String)>, mut handle: impl FnMut(bool, &str)) {
    while let Ok((is_stderr, line)) = rx.recv() {
        handle(is_stderr, &line);
    }
}

struct SteamProgress {
    percent: Option<f64>,
    bytes: Option<u64>,
    total: Option<u64>,
}

fn parse_steam_progress(line: &str) -> Option<SteamProgress> {
    let pos = line.find("progress:")?;
    let rest = line[pos + "progress:".len()..].trim();
    let token = rest.split_whitespace().next()?;
    let raw_percent = token
        .trim_end_matches('%')
        .replace(',', "")
        .parse::<f64>()
        .ok();

    let mut bytes = None;
    let mut total = None;
    if let Some(start) = rest.find('(')
        && let Some(end) = rest[start + 1..].find(')')
    {
        let numbers = &rest[start + 1..start + 1 + end];
        let mut parts = numbers.split('/').map(str::trim);
        if let Some(first) = parts.next() {
            bytes = parse_count(first);
        }
        if let Some(second) = parts.next() {
            total = parse_count(second);
        }
    }

    let percent = match total {
        Some(total) if total > 0 => raw_percent
            .or_else(|| bytes.and_then(|bytes| Some(bytes as f64 * 100.0 / total as f64))),
        _ => None,
    };
    Some(SteamProgress {
        percent,
        bytes,
        total,
    })
}

fn parse_count(text: &str) -> Option<u64> {
    text.replace(',', "").parse::<u64>().ok()
}

fn install_content(source: &Path, dest: &Path, modid: &str) -> Result<(), CliError> {
    if source == dest {
        return Ok(());
    }
    let parent = dest
        .parent()
        .ok_or_else(|| CliError::install(format!("目标路径没有父目录: {}", dest.display())))?;
    let dest_name = dest
        .file_name()
        .ok_or_else(|| CliError::install(format!("目标路径没有文件名: {}", dest.display())))?;
    fs::create_dir_all(parent)?;
    let staging = parent.join(format!(
        ".staging-{}-{}",
        dest_name.to_string_lossy(),
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&staging);
    copy_dir_all(source, &staging).map_err(|e| {
        CliError::install(format!(
            "复制 mod 内容 {} -> {} 失败: {e}",
            source.display(),
            staging.display()
        ))
    })?;
    if !staging.join("modinfo.lua").is_file() {
        if has_legacy_bin(&staging) {
            return Err(CliError::install(format!(
                "该工坊条目是 legacy 单文件包，当前不支持自动安装（需解包/手动处理）: id={modid} staging={}",
                staging.display()
            )));
        }
        return Err(CliError::install(format!(
            "下载内容缺 modinfo.lua，保留现场: {}",
            staging.display()
        )));
    }
    if dest.exists() {
        let old = parent.join(format!(
            ".old-{}-{}",
            dest_name.to_string_lossy(),
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&old);
        fs::rename(dest, &old)?;
        if let Err(e) = fs::rename(&staging, dest) {
            let _ = fs::rename(&old, dest);
            return Err(e.into());
        }
        let _ = fs::remove_dir_all(&old);
    } else {
        fs::rename(&staging, dest)?;
    }
    Ok(())
}

fn has_legacy_bin(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries
        .flatten()
        .any(|entry| entry.file_name().to_string_lossy().ends_with("_legacy.bin"))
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

pub(crate) fn write_override(shard_dir: &Path, modid: &str) -> Result<(), CliError> {
    let path = shard_dir.join("modoverrides.lua");
    let text = fs::read_to_string(&path).unwrap_or_default();
    let needle = format!("[\"{modid}\"]");
    if text.contains(&needle) {
        return Ok(());
    }
    backup(&path)?;
    let entry = format!("  {needle} = {{ enabled = true, configuration_options = {{}} }},\n");
    let text = if let Some(pos) = text.rfind('}') {
        let before = &text[..pos];
        let trimmed = before.trim_end();
        let comma = if trimmed.is_empty() || trimmed.ends_with('{') || trimmed.ends_with(',') {
            ""
        } else {
            ","
        };
        format!("{before}{comma}\n{entry}{}", &text[pos..])
    } else {
        format!("return {{\n{entry}}}\n")
    };
    write_atomic(&path, text.as_bytes())?;
    Ok(())
}

pub(crate) fn remove_override(shard_dir: &Path, modid: &str) -> Result<(), CliError> {
    let path = shard_dir.join("modoverrides.lua");
    if !path.is_file() {
        return Ok(());
    }
    let needle = format!("[\"{modid}\"]");
    let text = fs::read_to_string(&path)?;
    if !text.contains(&needle) {
        return Ok(());
    }
    backup(&path)?;
    let kept: Vec<&str> = text
        .lines()
        .filter(|line| !line.contains(&needle))
        .collect();
    let mut out = kept.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    write_atomic(&path, out.as_bytes())?;
    Ok(())
}

fn backup(path: &Path) -> Result<(), CliError> {
    if path.is_file() {
        let bak = PathBuf::from(format!("{}.bak", path.display()));
        fs::copy(path, &bak)?;
    }
    Ok(())
}

pub(crate) fn override_enabled(shard_dir: &Path, modid: &str) -> bool {
    let Ok(text) = fs::read_to_string(shard_dir.join("modoverrides.lua")) else {
        return false;
    };
    let needle = format!("[\"{modid}\"]");
    let Some(pos) = text.find(&needle) else {
        return false;
    };
    let tail = &text[pos..];
    let block = tail.split('}').next().unwrap_or(tail);
    block.contains("enabled")
        && !block.contains("enabled = false")
        && !block.contains("enabled=false")
}

/// `modoverrides.lua` 里该 mod 当前的 `configuration_options` 值。
fn override_options(shard_dir: &Path, modid: &str) -> serde_json::Value {
    let Ok(text) = fs::read_to_string(shard_dir.join("modoverrides.lua")) else {
        return json!({});
    };
    let Ok(table) = crate::lua_value::parse_return_table(&text) else {
        return json!({});
    };
    let options = table
        .get(modid)
        .and_then(LuaValue::as_table)
        .and_then(|entry: &LuaTable| entry.get("configuration_options"))
        .and_then(LuaValue::as_table);
    match options.map(LuaTable::to_json) {
        Some(serde_json::Value::Object(map)) => serde_json::Value::Object(map),
        _ => json!({}),
    }
}

fn override_present(shard_dir: &Path, modid: &str) -> bool {
    fs::read_to_string(shard_dir.join("modoverrides.lua"))
        .map(|text| text.contains(&format!("[\"{modid}\"]")))
        .unwrap_or(false)
}

pub(crate) fn list_modids(mods: &Path) -> Result<Vec<String>, CliError> {
    let entries = match fs::read_dir(mods) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(CliError::install(format!(
                "读取 {} 失败: {e}",
                mods.display()
            )));
        }
    };
    let mut ids = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if path.is_dir() && name.chars().all(|c| c.is_ascii_digit()) {
            ids.push(name.to_string());
        }
    }
    ids.sort();
    Ok(ids)
}

fn load_name(mod_dir: &Path, id: &str) -> String {
    let server_dir = mod_dir.parent().and_then(Path::parent);
    PucLua::load_with_dir(None, server_dir)
        .ok()
        .map(|puc| puc.read(mod_dir, id, "en"))
        .and_then(|info| info.ok.then_some(info.name.unwrap_or_default()))
        .unwrap_or_default()
}

pub(crate) fn dir_size(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if let Ok(meta) = entry.metadata() {
            if meta.is_dir() {
                total += dir_size(&path);
            } else {
                total += meta.len();
            }
        }
    }
    total
}

fn count_files(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if let Ok(meta) = entry.metadata() {
            if meta.is_dir() {
                total += count_files(&path);
            } else {
                total += 1;
            }
        }
    }
    total
}

/// `dedicated_server_mods_setup.lua` 里登记的 modid（尚未下载的也会列出）。
pub(crate) fn setup_ids(mods_dir: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(setup_path(mods_dir)) else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if !(line.contains("ServerModSetup(")
            || line.contains("ServerModCollectionSetup(")
            || line.contains("workshop_download_item"))
        {
            continue;
        }
        let Some(start) = line.find('"') else {
            continue;
        };
        let digits: String = line[start + 1..]
            .chars()
            .take_while(|ch| ch.is_ascii_digit())
            .collect();
        if !digits.is_empty() {
            ids.push(digits);
        }
    }
    ids
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), CliError> {
    let parent = path
        .parent()
        .ok_or_else(|| CliError::install(format!("路径没有父目录: {}", path.display())))?;
    let name = path
        .file_name()
        .ok_or_else(|| CliError::install(format!("路径没有文件名: {}", path.display())))?;
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".{}.tmp.{}",
        name.to_string_lossy(),
        std::process::id()
    ));
    {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all().ok();
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::parse_modid;

    #[test]
    fn parse_modid_accepts_plain_numbers() {
        assert_eq!(parse_modid("123").unwrap(), "123");
    }

    #[test]
    fn parse_modid_accepts_workshop_prefix() {
        assert_eq!(parse_modid("workshop-123").unwrap(), "123");
    }

    #[test]
    fn parse_modid_accepts_workshop_url() {
        assert_eq!(
            parse_modid("https://steamcommunity.com/sharedfiles/filedetails/?id=123").unwrap(),
            "123"
        );
    }

    #[test]
    fn parse_modid_rejects_non_numeric_workshop_key() {
        assert!(parse_modid("workshop-abc").is_err());
    }
}
