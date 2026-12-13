//! 15c：mod add/list/remove/search。

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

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
