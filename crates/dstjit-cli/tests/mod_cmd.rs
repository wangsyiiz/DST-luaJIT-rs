//! 15c：mod add/list/remove/search。

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const CLUSTER: &str = "MyCluster";
const SHARDS: [(&str, bool); 3] = [("Master", true), ("Caves", false), ("CustomWorld", false)];
const MODID: &str = "123456";

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "dstjit-mod15c-{label}-{}-{stamp}",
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

fn dstjit(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dstjit"))
        .args(args)
        .env_remove("STEAM_API_KEY")
        .output()
        .expect("run dstjit")
}

fn dstjit_env(args: &[&str], envs: &[(&str, &str)]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dstjit"))
        .args(args)
        .env_remove("STEAM_API_KEY")
        .envs(envs.iter().copied())
        .output()
        .expect("run dstjit")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn code(out: &Output) -> i32 {
    out.status.code().unwrap_or(-1)
}

fn fixture(temp: &TempDir) -> PathBuf {
    let server = temp.0.join("server");
    let cluster = server.join("DoNotStarveTogether").join(CLUSTER);
    fs::create_dir_all(&cluster).unwrap();
    fs::write(cluster.join("cluster.ini"), "[SHARD]\n").unwrap();
    for (name, master) in SHARDS {
        let dir = cluster.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("server.ini"),
            format!(
                "[SHARD]\nis_master = {}\n",
                if master { "true" } else { "false" }
            ),
        )
        .unwrap();
    }
    fs::create_dir_all(server.join("mods")).unwrap();
    server
}

fn cached_content(server: &Path, with_modinfo: bool) {
    let dir = server.join("steamapps/workshop/content/322330").join(MODID);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("data.txt"), "hello mod\n").unwrap();
    if with_modinfo {
        fs::write(dir.join("modinfo.lua"), "name = \"Test Mod\"\n").unwrap();
    }
}

fn fake_steamcmd(root: &Path) -> PathBuf {
    let path = root.join("fake-steamcmd");
    let body = r#"dir=""
id=""
while [ $# -gt 0 ]; do
  case "$1" in
    +force_install_dir) dir="$2"; shift 2 ;;
    +workshop_download_item) id="$3"; shift 3 ;;
    *) shift ;;
  esac
done
case "$FAKE_LAYOUT" in
  steamapps)
    mkdir -p "$dir/steamapps/workshop/content/322330/$id"
    printf 'name = "Steamapps Mod"\n' > "$dir/steamapps/workshop/content/322330/$id/modinfo.lua"
    ;;
  staging)
    mkdir -p "$dir/$id"
    printf 'name = "Staging Mod"\n' > "$dir/$id/modinfo.lua"
    ;;
  legacy)
    mkdir -p "$dir/steamapps/workshop/content/322330/$id"
    printf 'legacy-bin\n' > "$dir/steamapps/workshop/content/322330/$id/54375840184674892_legacy.bin"
    ;;
esac
"#;
    fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn progress_steamcmd(root: &Path) -> PathBuf {
    let path = root.join("progress-steamcmd");
    let body = r#"dir=""
id=""
printf '%s\n' "$@" > "$ARGS_LOG"
while [ $# -gt 0 ]; do
  case "$1" in
    +force_install_dir) dir="$2"; shift 2 ;;
    +workshop_download_item) id="$3"; shift 3 ;;
    *) shift ;;
  esac
done
printf 'Update state (0x61) downloading, progress: 12.3 (1234567 / 9876543)\n'
printf 'Update state (0x61) downloading, progress: 100.0 (9876543 / 9876543)\r'
mkdir -p "$dir/steamapps/workshop/content/322330/$id"
printf 'name = "Progress Mod"\n' > "$dir/steamapps/workshop/content/322330/$id/modinfo.lua"
printf 'data\n' > "$dir/steamapps/workshop/content/322330/$id/data.txt"
"#;
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn hidden_entries(dir: &Path, prefix: &str) -> Vec<String> {
    fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(prefix))
        .collect()
}

fn shard_override(server: &Path, shard: &str) -> PathBuf {
    server
        .join("DoNotStarveTogether")
        .join(CLUSTER)
        .join(shard)
        .join("modoverrides.lua")
}

fn setup(server: &Path) -> String {
    fs::read_to_string(server.join("mods/dedicated_server_mods_setup.lua")).unwrap_or_default()
}

#[test]
fn add_enable_list_remove_purge() {
    let temp = TempDir::new("flow");
    let server = fixture(&temp);
    cached_content(&server, true);

    let out = dstjit(&["mod", "add", MODID, "--dir", server.to_str().unwrap()]);
    assert_eq!(
        code(&out),
        0,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    assert!(
        server
            .join("mods")
            .join(MODID)
            .join("modinfo.lua")
            .is_file()
    );
    assert_eq!(setup(&server), format!("ServerModSetup(\"{MODID}\")\n"));
    for (name, _) in SHARDS {
        assert!(
            !shard_override(&server, name).exists(),
            "unexpected override {name}"
        );
    }

    let out = dstjit(&[
        "mod",
        "add",
        MODID,
        "--dir",
        server.to_str().unwrap(),
        "--enable",
        "--shard",
        "Caves",
    ]);
    assert_eq!(
        code(&out),
        0,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    assert_eq!(
        setup(&server).matches(MODID).count(),
        1,
        "setup not deduplicated: {}",
        setup(&server)
    );
    let caves = fs::read_to_string(shard_override(&server, "Caves")).unwrap();
    assert!(caves.contains(&format!("[\"{MODID}\"]")), "caves={caves}");
    assert!(caves.contains("enabled = true"), "caves={caves}");
    assert!(!shard_override(&server, "Master").exists());
    assert!(!shard_override(&server, "CustomWorld").exists());

    let out = dstjit(&["mod", "list", "--dir", server.to_str().unwrap()]);
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains(&format!("modid={MODID}")), "text={text}");
    assert!(text.contains("Caves=true"), "text={text}");
    assert!(text.contains("Master=false"), "text={text}");
    assert!(text.contains("CustomWorld=false"), "text={text}");

    let out = dstjit(&["mod", "list", "--dir", server.to_str().unwrap(), "--json"]);
    assert_eq!(code(&out), 0);
    let value: serde_json::Value =
        serde_json::from_str(stdout(&out).trim()).expect("mod list json");
    let mods = value["mods"].as_array().expect("mods array");
    let listed = mods
        .iter()
        .find(|item| item["id"] == MODID)
        .expect("listed mod");
    assert_eq!(listed["name"], "Test Mod");
    assert_eq!(listed["installed"], true);
    assert!(listed["size_kb"].is_number(), "entry={listed}");
    assert_eq!(listed["enabled"]["Caves"], true);
    assert_eq!(listed["enabled"]["Master"], false);
    assert_eq!(listed["enabled"]["CustomWorld"], false);
    assert_eq!(
        listed["configuration_options"]["Caves"],
        serde_json::json!({})
    );
    assert!(
        value["setup"]
            .as_array()
            .expect("setup array")
            .iter()
            .any(|id| id == MODID),
        "value={value}"
    );

    let out = dstjit(&[
        "mod",
        "remove",
        MODID,
        "--dir",
        server.to_str().unwrap(),
        "--purge-overrides",
        "--shard",
        "all",
    ]);
    assert_eq!(
        code(&out),
        0,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    assert!(!server.join("mods").join(MODID).exists());
    assert!(!setup(&server).contains(MODID), "setup={}", setup(&server));
    let caves = fs::read_to_string(shard_override(&server, "Caves")).unwrap();
    assert!(!caves.contains(&format!("[\"{MODID}\"]")), "caves={caves}");
    assert!(
        PathBuf::from(format!(
            "{}.bak",
            shard_override(&server, "Caves").display()
        ))
        .is_file()
    );

    let out = dstjit(&["mod", "remove", MODID, "--dir", server.to_str().unwrap()]);
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));
}

#[test]
fn add_missing_modinfo_keeps_files_and_exits_5() {
    let temp = TempDir::new("nomodinfo");
    let server = fixture(&temp);
    cached_content(&server, false);
    let out = dstjit(&["mod", "add", MODID, "--dir", server.to_str().unwrap()]);
    assert_eq!(
        code(&out),
        5,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    let kept = fs::read_dir(server.join("mods"))
        .unwrap()
        .flatten()
        .any(|entry| entry.file_name().to_string_lossy().starts_with(".staging-"));
    assert!(kept, "staging content was not preserved");
}

#[test]
fn invalid_modid_is_2_and_url_is_accepted() {
    let temp = TempDir::new("url");
    let server = fixture(&temp);
    cached_content(&server, true);
    let out = dstjit(&["mod", "add", "not-a-mod", "--dir", server.to_str().unwrap()]);
    assert_eq!(
        code(&out),
        2,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );

    let url = "https://steamcommunity.com/sharedfiles/filedetails/?id=123456";
    let out = dstjit(&["mod", "add", url, "--dir", server.to_str().unwrap()]);
    assert_eq!(
        code(&out),
        0,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    assert!(
        server
            .join("mods")
            .join(MODID)
            .join("modinfo.lua")
            .is_file()
    );
}

#[test]
fn search_without_key_says_local_only() {
    let temp = TempDir::new("search");
    let server = fixture(&temp);
    cached_content(&server, true);
    let out = dstjit(&["mod", "add", MODID, "--dir", server.to_str().unwrap()]);
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));
    let out = dstjit(&["mod", "search", "test", "--dir", server.to_str().unwrap()]);
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));
    let text = stdout(&out);
    assert!(
        text.contains(&format!("source=local modid={MODID}")),
        "text={text}"
    );
    assert!(
        text.contains("只能搜本地（未提供 STEAM_API_KEY）"),
        "text={text}"
    );
}

#[test]
fn add_json_prints_one_structured_result() {
    let temp = TempDir::new("addjson");
    let server = fixture(&temp);
    cached_content(&server, true);
    let out = dstjit(&[
        "mod",
        "add",
        MODID,
        "--dir",
        server.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(
        code(&out),
        0,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = stdout(&out);
    assert_eq!(text.lines().count(), 1, "stdout={text}");
    let value: serde_json::Value = serde_json::from_str(text.trim()).expect("json result");
    assert_eq!(value["modid"], MODID);
    assert_eq!(value["installed"], true);
    assert_eq!(value["download"], "local-cache");
    assert_eq!(value["name"], "Test Mod");
}

#[test]
fn add_installs_steamapps_layout_under_force_install_dir() {
    let temp = TempDir::new("steamapps-layout");
    let server = fixture(&temp);
    let steamcmd = fake_steamcmd(&temp.0);
    let home = temp.0.join("home");
    fs::create_dir_all(&home).unwrap();

    let out = dstjit_env(
        &[
            "mod",
            "add",
            MODID,
            "--dir",
            server.to_str().unwrap(),
            "--steamcmd",
            steamcmd.to_str().unwrap(),
        ],
        &[
            ("FAKE_LAYOUT", "steamapps"),
            ("HOME", home.to_str().unwrap()),
        ],
    );
    assert_eq!(
        code(&out),
        0,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    let installed = server.join("mods").join(MODID);
    assert!(
        installed.join("modinfo.lua").is_file(),
        "installed={installed:?}"
    );
    assert!(
        fs::read_to_string(installed.join("modinfo.lua"))
            .unwrap()
            .contains("Steamapps Mod")
    );
    assert!(
        hidden_entries(&server.join("mods"), ".download-").is_empty(),
        "download staging was not cleaned up"
    );
}

#[test]
fn add_installs_legacy_staging_layout() {
    let temp = TempDir::new("staging-layout");
    let server = fixture(&temp);
    let steamcmd = fake_steamcmd(&temp.0);
    let home = temp.0.join("home");
    fs::create_dir_all(&home).unwrap();

    let out = dstjit_env(
        &[
            "mod",
            "add",
            MODID,
            "--dir",
            server.to_str().unwrap(),
            "--steamcmd",
            steamcmd.to_str().unwrap(),
        ],
        &[("FAKE_LAYOUT", "staging"), ("HOME", home.to_str().unwrap())],
    );
    assert_eq!(
        code(&out),
        0,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    let installed = server.join("mods").join(MODID);
    assert!(
        installed.join("modinfo.lua").is_file(),
        "installed={installed:?}"
    );
    assert!(
        fs::read_to_string(installed.join("modinfo.lua"))
            .unwrap()
            .contains("Staging Mod")
    );
    assert!(
        hidden_entries(&server.join("mods"), ".download-").is_empty(),
        "download staging was not cleaned up"
    );
}

#[test]
fn add_legacy_bin_fails_with_explicit_message_and_keeps_staging() {
    let temp = TempDir::new("legacy-bin");
    let server = fixture(&temp);
    let steamcmd = fake_steamcmd(&temp.0);
    let home = temp.0.join("home");
    fs::create_dir_all(&home).unwrap();

    let out = dstjit_env(
        &[
            "mod",
            "add",
            MODID,
            "--dir",
            server.to_str().unwrap(),
            "--steamcmd",
            steamcmd.to_str().unwrap(),
        ],
        &[("FAKE_LAYOUT", "legacy"), ("HOME", home.to_str().unwrap())],
    );
    assert_eq!(
        code(&out),
        5,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    let err = stderr(&out);
    assert!(err.contains("legacy"), "stderr={err}");
    assert!(err.contains(MODID), "stderr={err}");
    assert!(err.contains(".staging-"), "stderr={err}");
    assert!(!server.join("mods").join(MODID).exists());
    assert!(
        !hidden_entries(&server.join("mods"), ".staging-").is_empty(),
        "staging content was not preserved"
    );
}

#[test]
fn list_json_uses_cluster_locale_and_modoverride_values() {
    let temp = TempDir::new("listjson");
    let server = fixture(&temp);
    let cluster = server.join("DoNotStarveTogether").join(CLUSTER);
    fs::write(
        cluster.join("cluster.ini"),
        "[NETWORK]\ncluster_language = zh\n",
    )
    .unwrap();

    let mod_dir = server.join("mods").join(MODID);
    fs::create_dir_all(&mod_dir).unwrap();
    fs::write(
        mod_dir.join("modinfo.lua"),
        "name = \"Test Mod\"\n\
         if locale == \"zh\" then name = \"测试模组\" end\n\
         configuration_options = { { name = \"Title\", default = \"\" } }\n",
    )
    .unwrap();
    fs::write(
        server.join("mods/dedicated_server_mods_setup.lua"),
        format!("ServerModSetup(\"{MODID}\")\nServerModSetup(\"999999\")\n"),
    )
    .unwrap();
    fs::write(
        shard_override(&server, "Master"),
        format!(
            "return {{\n  [\"{MODID}\"] = {{ enabled = true, configuration_options = {{ Title = \"标题\", count = 3 }} }},\n}}\n"
        ),
    )
    .unwrap();
    fs::write(
        shard_override(&server, "Caves"),
        format!(
            "return {{\n  [\"{MODID}\"] = {{ enabled = false, configuration_options = {{}} }},\n}}\n"
        ),
    )
    .unwrap();

    let out = dstjit(&["mod", "list", "--dir", server.to_str().unwrap(), "--json"]);
    assert_eq!(
        code(&out),
        0,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    let value: serde_json::Value =
        serde_json::from_str(stdout(&out).trim()).expect("mod list json");
    let mods = value["mods"].as_array().expect("mods array");
    assert_eq!(mods.len(), 2, "setup-only mod must be listed: {value}");

    let installed = mods
        .iter()
        .find(|item| item["id"] == MODID)
        .expect("installed mod");
    assert_eq!(installed["name"], "测试模组");
    assert_eq!(installed["installed"], true);
    assert_eq!(installed["enabled"]["Master"], true);
    assert_eq!(installed["enabled"]["Caves"], false);
    assert_eq!(
        installed["configuration_options"]["Master"]["Title"],
        "标题"
    );
    assert_eq!(installed["configuration_options"]["Master"]["count"], 3);
    assert_eq!(
        installed["configuration_options"]["Caves"],
        serde_json::json!({})
    );
    assert_eq!(
        installed["configuration_options"]["CustomWorld"],
        serde_json::json!({})
    );

    let setup_only = mods
        .iter()
        .find(|item| item["id"] == "999999")
        .expect("setup-only mod");
    assert_eq!(setup_only["installed"], false);
    assert_eq!(setup_only["name"], "");
    assert_eq!(setup_only["size_kb"], 0);

    assert_eq!(
        value["setup"],
        serde_json::json!([MODID, "999999"]),
        "value={value}"
    );
}

#[test]
fn remove_json_reports_files_setup_and_overrides() {
    let temp = TempDir::new("removejson");
    let server = fixture(&temp);
    cached_content(&server, true);
    let out = dstjit(&[
        "mod",
        "add",
        MODID,
        "--dir",
        server.to_str().unwrap(),
        "--enable",
        "--shard",
        "Master",
    ]);
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));

    let out = dstjit(&[
        "mod",
        "remove",
        MODID,
        "--dir",
        server.to_str().unwrap(),
        "--purge-overrides",
        "--shard",
        "all",
        "--json",
    ]);
    assert_eq!(
        code(&out),
        0,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    let value: serde_json::Value =
        serde_json::from_str(stdout(&out).trim()).expect("mod remove json");
    assert_eq!(value["id"], MODID);
    assert_eq!(value["removed_files"], true);
    assert_eq!(value["setup_removed"], true);
    assert_eq!(value["purge_overrides"], true);
    assert_eq!(value["overrides_removed"]["Master"], true);
    assert_eq!(value["overrides_removed"]["Caves"], false);
    assert_eq!(value["overrides_removed"]["CustomWorld"], false);
    assert_eq!(value["errors"], serde_json::json!([]));
    assert!(!server.join("mods").join(MODID).exists());
    assert!(!setup(&server).contains(MODID));
}

#[test]
fn search_json_reports_local_and_missing_key_reason() {
    let temp = TempDir::new("searchjson");
    let server = fixture(&temp);
    cached_content(&server, true);
    let out = dstjit(&["mod", "add", MODID, "--dir", server.to_str().unwrap()]);
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));

    let out = dstjit(&[
        "mod",
        "search",
        "test",
        "--dir",
        server.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(
        code(&out),
        0,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    let value: serde_json::Value =
        serde_json::from_str(stdout(&out).trim()).expect("mod search json");
    let local = value["local"].as_array().expect("local array");
    assert_eq!(local.len(), 1, "value={value}");
    assert_eq!(local[0]["id"], MODID);
    assert_eq!(local[0]["name"], "Test Mod");
    assert_eq!(value["workshop"], serde_json::Value::Null);
    assert_eq!(value["reason"], "no api key");
}

#[test]
fn add_json_events_reports_progress_and_done() {
    let temp = TempDir::new("events");
    let server = fixture(&temp);
    let fake = progress_steamcmd(&temp.0);
    let args_log = temp.0.join("steamcmd-args.log");
    let out = dstjit_env(
        &[
            "mod",
            "add",
            MODID,
            "--dir",
            server.to_str().unwrap(),
            "--steamcmd",
            fake.to_str().unwrap(),
            "--json-events",
        ],
        &[("ARGS_LOG", args_log.to_str().unwrap())],
    );
    assert_eq!(
        code(&out),
        0,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );

    let events: Vec<serde_json::Value> = stdout(&out)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("event json"))
        .collect();
    assert_eq!(events[0]["event"], "start");
    assert_eq!(events[0]["id"], MODID);
    let progress: Vec<&serde_json::Value> = events
        .iter()
        .filter(|event| event["event"] == "progress")
        .collect();
    assert_eq!(progress.len(), 2, "events={events:?}");
    assert_eq!(progress[0]["percent"], 12.3);
    assert_eq!(progress[0]["bytes"], 1234567);
    assert_eq!(progress[0]["total"], 9876543);
    assert!(events.iter().any(|event| event["event"] == "staged"));
    let done = events
        .iter()
        .find(|event| event["event"] == "done")
        .expect("done event");
    assert_eq!(done["id"], MODID);
    assert_eq!(done["files"], 2);
    assert!(done["size_kb"].as_u64().is_some());
    assert!(
        server
            .join("mods")
            .join(MODID)
            .join("modinfo.lua")
            .is_file()
    );
    let args = fs::read_to_string(&args_log).unwrap();
    assert!(!args.lines().any(|line| line == "validate"), "{args}");
}

#[test]
fn update_json_events_passes_validate_and_is_rerunnable() {
    let temp = TempDir::new("update");
    let server = fixture(&temp);
    let fake = progress_steamcmd(&temp.0);
    let args_log = temp.0.join("steamcmd-args.log");
    for run in 0..2 {
        let out = dstjit_env(
            &[
                "mod",
                "update",
                MODID,
                "--dir",
                server.to_str().unwrap(),
                "--steamcmd",
                fake.to_str().unwrap(),
                "--json-events",
            ],
            &[("ARGS_LOG", args_log.to_str().unwrap())],
        );
        assert_eq!(
            code(&out),
            0,
            "run={run} stdout={}\nstderr={}",
            stdout(&out),
            stderr(&out)
        );
        assert!(
            stdout(&out)
                .lines()
                .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                .any(|event| event["event"] == "done"),
            "stdout={}",
            stdout(&out)
        );
    }
    let args = fs::read_to_string(&args_log).unwrap();
    assert!(args.lines().any(|line| line == "validate"), "{args}");
}

#[test]
fn progress_without_total_has_null_percent() {
    let temp = TempDir::new("nototal");
    let server = fixture(&temp);
    let fake = temp.0.join("no-total-steamcmd");
    let body = r#"dir=""
id=""
while [ $# -gt 0 ]; do
  case "$1" in
    +force_install_dir) dir="$2"; shift 2 ;;
    +workshop_download_item) id="$3"; shift 3 ;;
    *) shift ;;
  esac
done
printf 'Update state downloading, progress: 42.0 (1234 / unknown)\n'
mkdir -p "$dir/steamapps/workshop/content/322330/$id"
printf 'name = "No Total"\n' > "$dir/steamapps/workshop/content/322330/$id/modinfo.lua"
"#;
    fs::write(&fake, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let out = dstjit(&[
        "mod",
        "add",
        MODID,
        "--dir",
        server.to_str().unwrap(),
        "--steamcmd",
        fake.to_str().unwrap(),
        "--json-events",
    ]);
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));
    let progress = stdout(&out)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|event| event["event"] == "progress")
        .expect("progress event");
    assert_eq!(progress["percent"], serde_json::Value::Null);
    assert_eq!(progress["bytes"], 1234);
    assert_eq!(progress["total"], serde_json::Value::Null);
}

fn write_workshop_acf(path: &Path, entries: &[(&str, &str, u64)]) {
    let mut body = String::from("\"AppWorkshop\"\n{\n\t\"appid\"\t\t\"322330\"\n\t\"WorkshopItemsInstalled\"\n\t{\n");
    for (id, manifest, timeupdated) in entries {
        body.push_str(&format!(
            "\t\t\"{id}\"\n\t\t{{\n\t\t\t\"size\"\t\t\"1\"\n\t\t\t\"timeupdated\"\t\t\"{timeupdated}\"\n\t\t\t\"manifest\"\t\t\"{manifest}\"\n\t\t}}\n"
        ));
    }
    body.push_str("\t}\n}\n");
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, body).unwrap();
}

fn steam_server(responses: Vec<String>, delay_ms: u64) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        for body in responses {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut request = Vec::new();
            let mut buf = [0u8; 8192];
            loop {
                match stream.read(&mut buf) {
                    Ok(0) => break,
                    Ok(count) => {
                        request.extend_from_slice(&buf[..count]);
                        if let Some(pos) = request.windows(4).position(|window| window == b"\r\n\r\n")
                        {
                            let head = String::from_utf8_lossy(&request[..pos]).to_ascii_lowercase();
                            let length = head
                                .lines()
                                .find_map(|line| line.strip_prefix("content-length:"))
                                .and_then(|value| value.trim().parse::<usize>().ok())
                                .unwrap_or(0);
                            if request.len() >= pos + 4 + length {
                                break;
                            }
                        }
                    }
                    Err(_) => break,
                }
            }
            if delay_ms > 0 {
                thread::sleep(Duration::from_millis(delay_ms));
            }
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (format!("http://{addr}/"), handle)
}

fn steam_details(id: &str, manifest: &str, time_updated: u64) -> String {
    format!(
        r#"{{"response":{{"result":1,"resultcount":1,"publishedfiledetails":[{{"publishedfileid":"{id}","result":1,"hcontent_file":"{manifest}","time_updated":{time_updated}}}]}}}}"#
    )
}

#[test]
fn check_updates_compares_local_manifest_and_falls_back_to_timestamp() {
    let temp = TempDir::new("checkupdates");
    let server = fixture(&temp);
    let master_acf = server.join("ugc_mods/MyCluster/Master/appworkshop_322330.acf");
    let caves_acf = server.join("ugc_mods/MyCluster/Caves/appworkshop_322330.acf");
    write_workshop_acf(&master_acf, &[(MODID, "111", 100)]);
    write_workshop_acf(&caves_acf, &[(MODID, "000", 50)]);
    write_workshop_acf(
        &server.join("steamapps/workshop/appworkshop_322330.acf"),
        &[(MODID, "111", 100)],
    );

    let (url, handle) = steam_server(
        vec![
            steam_details(MODID, "222", 200),
            steam_details(MODID, "222", 200),
            steam_details(MODID, "", 300),
        ],
        0,
    );
    let run_check = |cluster: &str| {
        dstjit_env(
            &[
                "mod",
                "check-updates",
                "--dir",
                server.to_str().unwrap(),
                "--cluster",
                cluster,
                "--json",
            ],
            &[("DSTJIT_STEAM_DETAILS_URL", &url)],
        )
    };

    let out = run_check("MyCluster");
    assert_eq!(code(&out), 0, "stdout={}\nstderr={}", stdout(&out), stderr(&out));
    let value: serde_json::Value = serde_json::from_str(stdout(&out).trim()).unwrap();
    assert!(value["checked_at"].as_u64().is_some(), "value={value}");
    let mods = value["mods"].as_array().unwrap();
    assert_eq!(mods.len(), 1, "value={value}");
    assert_eq!(mods[0]["id"], MODID);
    assert_eq!(mods[0]["installed_manifest"], "111");
    assert_eq!(mods[0]["latest_manifest"], "222");
    assert_eq!(mods[0]["latest_time_updated"], 200);
    assert_eq!(mods[0]["update_available"], true);

    write_workshop_acf(&master_acf, &[(MODID, "222", 200)]);
    let out = run_check("MyCluster");
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));
    let value: serde_json::Value = serde_json::from_str(stdout(&out).trim()).unwrap();
    assert_eq!(value["mods"][0]["update_available"], false, "value={value}");

    // 远端没有 hcontent_file（legacy）时退回 time_updated > timeupdated。
    write_workshop_acf(&master_acf, &[(MODID, "-1", 200)]);
    let out = run_check("MyCluster");
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));
    let value: serde_json::Value = serde_json::from_str(stdout(&out).trim()).unwrap();
    assert_eq!(value["mods"][0]["update_available"], true, "value={value}");
    let _ = handle.join();
}

#[test]
fn check_updates_reports_network_errors_and_missing_dir() {
    let temp = TempDir::new("checkerr");
    let server = fixture(&temp);
    write_workshop_acf(
        &server.join("ugc_mods/MyCluster/Master/appworkshop_322330.acf"),
        &[(MODID, "111", 100)],
    );
    let (url, handle) = steam_server(vec![steam_details(MODID, "222", 200)], 800);
    let out = dstjit_env(
        &[
            "mod",
            "check-updates",
            "--dir",
            server.to_str().unwrap(),
            "--cluster",
            "MyCluster",
            "--json",
        ],
        &[
            ("DSTJIT_STEAM_DETAILS_URL", &url),
            ("DSTJIT_STEAM_TIMEOUT_MS", "200"),
        ],
    );
    assert_eq!(code(&out), 3, "stdout={}\nstderr={}", stdout(&out), stderr(&out));
    assert!(
        stderr(&out).contains("Steam API"),
        "stderr={}",
        stderr(&out)
    );
    let _ = handle.join();

    let missing = temp.0.join("no-such-dir");
    let out = dstjit(&[
        "mod",
        "check-updates",
        "--dir",
        missing.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(code(&out), 5, "stderr={}", stderr(&out));
    assert!(!stderr(&out).is_empty(), "stderr should explain failure");
}

#[test]
fn update_syncs_downloaded_appworkshop_acf() {
    let temp = TempDir::new("acfsync");
    let server = fixture(&temp);
    let master_acf = server.join("ugc_mods/MyCluster/Master/appworkshop_322330.acf");
    write_workshop_acf(&master_acf, &[(MODID, "111", 100), ("999", "555", 50)]);

    let fake = temp.0.join("acf-steamcmd");
    let body = r#"dir=""
id=""
while [ $# -gt 0 ]; do
  case "$1" in
    +force_install_dir) dir="$2"; shift 2 ;;
    +workshop_download_item) id="$3"; shift 3 ;;
    *) shift ;;
  esac
done
mkdir -p "$dir/steamapps/workshop/content/322330/$id" "$dir/steamapps/workshop"
printf 'name = "ACF Mod"\n' > "$dir/steamapps/workshop/content/322330/$id/modinfo.lua"
cat > "$dir/steamapps/workshop/appworkshop_322330.acf" <<EOF
"AppWorkshop"
{
	"appid"		"322330"
	"WorkshopItemsInstalled"
	{
		"$id"
		{
			"size"		"42"
			"timeupdated"		"200"
			"manifest"		"222"
		}
	}
}
EOF
"#;
    fs::write(&fake, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();

    let out = dstjit(&[
        "mod",
        "update",
        MODID,
        "--dir",
        server.to_str().unwrap(),
        "--steamcmd",
        fake.to_str().unwrap(),
        "--json-events",
    ]);
    assert_eq!(code(&out), 0, "stdout={}\nstderr={}", stdout(&out), stderr(&out));

    let central = fs::read_to_string(server.join("steamapps/workshop/appworkshop_322330.acf"))
        .expect("central acf");
    assert!(central.contains("\"222\""), "central={central}");
    assert!(central.contains(&format!("\"{MODID}\"")), "central={central}");
    let cluster = fs::read_to_string(&master_acf).unwrap();
    assert!(cluster.contains("\"222\""), "cluster={cluster}");
    assert!(cluster.contains("\"555\""), "other entries must be kept: {cluster}");
}
