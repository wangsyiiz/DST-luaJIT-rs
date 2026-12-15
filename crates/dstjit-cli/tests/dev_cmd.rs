//! `dstjit dev`：new / list / apply 的 CLI 契约与隔离验证。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "dstjit-devcmd-{label}-{}-{stamp}",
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
        .output()
        .expect("run dstjit")
}

fn dstjit_with_stdin(args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_dstjit"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn dstjit");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input)
        .expect("write stdin");
    child.wait_with_output().expect("wait dstjit")
}

fn json(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("json output")
}

fn ref_so_available() -> bool {
    if let Some(path) = std::env::var_os("DSTJIT_REF_SO").map(PathBuf::from)
        && path.is_file()
    {
        return true;
    }
    [
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/liblua51ref-gcc9.so"),
        PathBuf::from(
            "/home/jerry/orca/workspaces/DST-luaJIT-rs/refbuild/artifacts/liblua51ref-gcc9.so",
        ),
    ]
    .iter()
    .any(|path| path.is_file())
}

fn write_cluster(server: &Path) {
    let cluster = server.join("DoNotStarveTogether/Cluster_13");
    fs::create_dir_all(&cluster).unwrap();
    fs::write(cluster.join("cluster.ini"), "[NETWORK]\ncluster_name = Test\n").unwrap();
    for (name, master) in [("Master", true), ("Caves", false)] {
        let dir = cluster.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("server.ini"),
            format!("[SHARD]\nis_master = {master}\n"),
        )
        .unwrap();
    }
    fs::write(
        cluster.join("Master/modoverrides.lua"),
        "return {\n  [\"workshop-999\"] = { enabled = true, configuration_options = { keep = true } },\n}\n",
    )
    .unwrap();
}

#[test]
fn dev_new_list_apply_keeps_mod_list_isolated() {
    let temp = TempDir::new("flow");
    let server = temp.0.join("server");
    fs::create_dir_all(&server).unwrap();
    write_cluster(&server);
    let s = server.to_str().unwrap();

    let created = json(&dstjit(&[
        "dev",
        "new",
        "sample_mod",
        "--dir",
        s,
        "--name",
        "Sample \"Quoted\" Mod",
        "--description",
        "desc",
        "--author",
        "Alice",
        "--version",
        "0.4.0",
        "--server-only",
        "--json",
    ]));
    assert_eq!(created["ok"], true, "{created}");
    assert_eq!(created["folder"], "sample_mod");
    assert_eq!(
        created["files"],
        serde_json::json!(["modinfo.lua", "modmain.lua"])
    );
    let project = server.join("dev_mods/sample_mod");
    assert_eq!(created["path"], project.to_string_lossy().as_ref());
    assert!(project.join("modinfo.lua").is_file());
    assert!(project.join("modmain.lua").is_file());
    let modinfo = fs::read_to_string(project.join("modinfo.lua")).unwrap();
    assert!(modinfo.contains(r#"name = "Sample \"Quoted\" Mod""#));
    assert!(modinfo.contains("api_version = 10"));
    assert!(modinfo.contains("client_only_mod = false"));
    assert!(modinfo.contains("all_clients_require_mod = false"));

    let duplicate = dstjit(&["dev", "new", "sample_mod", "--dir", s, "--json"]);
    assert_eq!(duplicate.status.code(), Some(2));
    let bad = dstjit(&["dev", "new", "workshop-123", "--dir", s, "--json"]);
    assert_eq!(bad.status.code(), Some(2));

    let listed = json(&dstjit(&["dev", "list", "--dir", s, "--json"]));
    let projects = listed["projects"].as_array().expect("projects");
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0]["folder"], "sample_mod");
    if ref_so_available() {
        assert_eq!(projects[0]["valid"], true, "{listed}");
        assert_eq!(projects[0]["name"], "Sample \"Quoted\" Mod");
        assert_eq!(projects[0]["api_version"], 10);
        assert_eq!(projects[0]["all_clients_require_mod"], false);
    }

    let mods_before = json(&dstjit(&["mod", "list", "--dir", s, "--json"]));
    assert!(
        !mods_before.to_string().contains("sample_mod"),
        "{mods_before}"
    );

    let applied = json(&dstjit(&[
        "dev",
        "apply",
        "sample_mod",
        "--dir",
        s,
        "--cluster",
        "Cluster_13",
        "--shard",
        "all",
        "--json",
    ]));
    assert_eq!(applied["ok"], true, "{applied}");
    assert_eq!(applied["overrides"], serde_json::json!(["Caves", "Master"]));
    let target = server.join("mods/sample_mod");
    assert_eq!(
        fs::read_to_string(target.join("modinfo.lua")).unwrap(),
        modinfo
    );
    assert!(target.join("modmain.lua").is_file());

    for shard in ["Master", "Caves"] {
        let overrides = fs::read_to_string(
            server
                .join("DoNotStarveTogether/Cluster_13")
                .join(shard)
                .join("modoverrides.lua"),
        )
        .unwrap();
        assert!(
            overrides.contains(
                "[\"sample_mod\"] = { enabled = true, configuration_options = {} }"
            ),
            "{shard}: {overrides}"
        );
        if shard == "Master" {
            assert!(overrides.contains("[\"workshop-999\"]"), "{overrides}");
            assert!(overrides.contains("keep = true"), "{overrides}");
        }
    }

    let mods_after = json(&dstjit(&["mod", "list", "--dir", s, "--json"]));
    assert!(
        !mods_after.to_string().contains("sample_mod"),
        "{mods_after}"
    );
}

#[test]
fn dev_files_read_write_and_path_validation() {
    let temp = TempDir::new("files");
    let server = temp.0.join("server");
    fs::create_dir_all(&server).unwrap();
    let s = server.to_str().unwrap();

    let created = json(&dstjit(&["dev", "new", "editor_demo", "--dir", s, "--json"]));
    assert_eq!(created["ok"], true);
    let project = server.join("dev_mods/editor_demo");
    fs::create_dir_all(project.join("scripts/prefabs")).unwrap();
    fs::write(project.join("scripts/prefabs/demo.lua"), "-- demo\n").unwrap();
    fs::create_dir_all(project.join(".git")).unwrap();
    fs::write(project.join(".git/HEAD"), "ref\n").unwrap();

    let listed = json(&dstjit(&["dev", "files", "editor_demo", "--dir", s, "--json"]));
    let files = listed["files"].as_array().expect("files");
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
    assert!(!listed.to_string().contains(".git"));

    let read = json(&dstjit(&[
        "dev",
        "read",
        "editor_demo",
        "modinfo.lua",
        "--dir",
        s,
        "--json",
    ]));
    let original = read["content"].as_str().unwrap().to_string();
    assert!(original.contains("api_version = 10"), "{read}");

    let updated = format!("{original}-- edited by test\n");
    let written = json(&dstjit_with_stdin(
        &[
            "dev",
            "write",
            "editor_demo",
            "modinfo.lua",
            "--dir",
            s,
            "--content-file",
            "-",
            "--json",
        ],
        updated.as_bytes(),
    ));
    assert_eq!(written["ok"], true);
    assert_eq!(written["path"], "modinfo.lua");
    assert_eq!(written["size"], updated.len());

    let read_back = json(&dstjit(&[
        "dev",
        "read",
        "editor_demo",
        "modinfo.lua",
        "--dir",
        s,
        "--json",
    ]));
    assert_eq!(read_back["content"], updated);

    for bad in ["../x", "/etc/passwd", "a/../../b"] {
        let output = dstjit(&["dev", "read", "editor_demo", bad, "--dir", s, "--json"]);
        assert_eq!(output.status.code(), Some(2), "bad path {bad}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("dstjit:"), "{stderr}");
    }

    fs::write(project.join("binary.bin"), b"abc\0def").unwrap();
    let binary = dstjit(&[
        "dev",
        "read",
        "editor_demo",
        "binary.bin",
        "--dir",
        s,
        "--json",
    ]);
    assert_eq!(binary.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&binary.stderr).contains("NUL"));

    let big = vec![b'a'; 512 * 1024 + 1];
    fs::write(project.join("big.lua"), &big).unwrap();
    let big_read = dstjit(&[
        "dev",
        "read",
        "editor_demo",
        "big.lua",
        "--dir",
        s,
        "--json",
    ]);
    assert_eq!(big_read.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&big_read.stderr).contains("512KB"));

    let unknown = dstjit(&["dev", "files", "missing_mod", "--dir", s, "--json"]);
    assert_eq!(unknown.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("不存在"));
}

#[test]
fn dev_update_rewrites_modinfo_and_preserves_configuration_options() {
    let temp = TempDir::new("update");
    let server = temp.0.join("server");
    fs::create_dir_all(&server).unwrap();
    let s = server.to_str().unwrap();

    let created = json(&dstjit(&["dev", "new", "edit_demo", "--dir", s, "--json"]));
    assert_eq!(created["ok"], true);
    let project = server.join("dev_mods/edit_demo");
    fs::write(
        project.join("modinfo.lua"),
        concat!(
            "-- keep header comment\n",
            "name = \"Old\"\n",
            "description = \"old\"\n",
            "author = \"Old Author\"\n",
            "version = \"0.1.0\"\n",
            "api_version = 10\n",
            "client_only_mod = false\n",
            "all_clients_require_mod = true\n",
            "-- keep config comment\n",
            "configuration_options = {\n",
            "  { name = \"mode\", label = \"Mode\", default = 1, options = { { description = \"A\", data = 1 } } },\n",
            "}\n",
        ),
    )
    .unwrap();

    let updated = json(&dstjit(&[
        "dev",
        "update",
        "edit_demo",
        "--dir",
        s,
        "--name",
        "New \"Name\"",
        "--description",
        "new description",
        "--author",
        "Alice",
        "--version",
        "3.1.4",
        "--server-only",
        "--json",
    ]));
    assert_eq!(updated["ok"], true, "{updated}");
    assert_eq!(updated["folder"], "edit_demo");
    assert_eq!(updated["name"], "New \"Name\"");
    assert_eq!(updated["description"], "new description");
    assert_eq!(updated["author"], "Alice");
    assert_eq!(updated["version"], "3.1.4");
    assert_eq!(updated["client_only_mod"], false);
    assert_eq!(updated["all_clients_require_mod"], false);

    let modinfo = fs::read_to_string(project.join("modinfo.lua")).unwrap();
    assert!(modinfo.contains("-- keep header comment"), "{modinfo}");
    assert!(modinfo.contains("-- keep config comment"), "{modinfo}");
    assert!(modinfo.contains("name = \"New \\\"Name\\\"\""), "{modinfo}");
    assert!(modinfo.contains("configuration_options = {"), "{modinfo}");
    assert!(modinfo.contains("name = \"mode\""), "{modinfo}");
    assert!(modinfo.contains("description = \"A\""), "{modinfo}");
    assert!(modinfo.contains("client_only_mod = false"), "{modinfo}");
    assert!(modinfo.contains("all_clients_require_mod = false"), "{modinfo}");

    // Directory name never follows the display name.
    assert!(project.is_dir());
    assert!(!server.join("dev_mods/New \"Name\"").exists());

    let switched = json(&dstjit(&[
        "dev",
        "update",
        "edit_demo",
        "--dir",
        s,
        "--all-clients",
        "--json",
    ]));
    assert_eq!(switched["all_clients_require_mod"], true, "{switched}");
    assert_eq!(switched["client_only_mod"], false, "{switched}");

    let listed = json(&dstjit(&["dev", "list", "--dir", s, "--json"]));
    let projects = listed["projects"].as_array().expect("projects");
    assert_eq!(projects.len(), 1);
    if ref_so_available() {
        assert_eq!(projects[0]["valid"], true, "{listed}");
        assert_eq!(projects[0]["name"], "New \"Name\"");
        assert_eq!(projects[0]["description"], "new description");
        assert_eq!(projects[0]["author"], "Alice");
        assert_eq!(projects[0]["version"], "3.1.4");
        assert_eq!(projects[0]["all_clients_require_mod"], true);
    }

    let unknown = dstjit(&["dev", "update", "missing", "--dir", s, "--name", "X", "--json"]);
    assert_eq!(unknown.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("不存在"));

    let empty = dstjit(&["dev", "update", "edit_demo", "--dir", s, "--name=", "--json"]);
    assert_eq!(empty.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&empty.stderr).contains("name 不能为空"));

    let long_name = "x".repeat(129);
    let too_long = dstjit(&[
        "dev",
        "update",
        "edit_demo",
        "--dir",
        s,
        "--name",
        &long_name,
        "--json",
    ]);
    assert_eq!(too_long.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&too_long.stderr).contains("长度"));
}
