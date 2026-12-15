//! `dstjit dev`：new / list / apply 的 CLI 契约与隔离验证。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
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
