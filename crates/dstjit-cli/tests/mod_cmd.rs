//! 15c：mod add/list/remove/search。

use std::fs;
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
    let json = stdout(&out);
    assert!(
        json.contains(&format!("\"modid\": \"{MODID}\"")),
        "json={json}"
    );
    assert!(json.contains("\"Caves\": true"), "json={json}");
    assert!(json.contains("\"Master\": false"), "json={json}");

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
