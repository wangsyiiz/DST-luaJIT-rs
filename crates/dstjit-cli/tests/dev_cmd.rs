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

fn isolated_git_env(temp: &TempDir) -> Vec<(String, String)> {
    let home = temp.0.join("home");
    fs::create_dir_all(&home).unwrap();
    let global = temp.0.join("gitconfig");
    vec![
        ("HOME".to_string(), home.to_string_lossy().into_owned()),
        (
            "GIT_CONFIG_GLOBAL".to_string(),
            global.to_string_lossy().into_owned(),
        ),
        ("GIT_CONFIG_NOSYSTEM".to_string(), "1".to_string()),
    ]
}

fn dstjit_with_env(args: &[&str], envs: &[(String, String)]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_dstjit"));
    command.args(args);
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().expect("run dstjit")
}

fn git_in(dir: &Path, args: &[&str], envs: &[(String, String)]) -> Output {
    let mut command = Command::new("git");
    command.current_dir(dir).args(args);
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().expect("run git")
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

#[test]
fn dev_new_git_init_identity_no_git_and_apply_skip() {
    let temp = TempDir::new("git");
    let server = temp.0.join("server");
    fs::create_dir_all(&server).unwrap();
    let s = server.to_str().unwrap();
    let envs = isolated_git_env(&temp);

    // 默认：init + main + 本地钩子/接收配置 + 初始提交；无身份时仅提交兜底。
    let created = json(&dstjit_with_env(
        &["dev", "new", "mod_a", "--dir", s, "--json"],
        &envs,
    ));
    assert_eq!(created["git"]["initialized"], true, "{created}");
    assert_eq!(created["git"]["branch"], "main", "{created}");
    let commit = created["git"]["commit"].as_str().expect("commit sha");
    assert_eq!(commit.len(), 40, "{commit}");
    assert_eq!(created["git"]["local"], serde_json::json!({"name": "", "email": ""}));
    let project = server.join("dev_mods/mod_a");
    assert!(project.join(".git").is_dir());
    assert_eq!(
        String::from_utf8_lossy(
            &git_in(&project, &["rev-parse", "--abbrev-ref", "HEAD"], &envs).stdout
        )
        .trim(),
        "main"
    );
    assert_eq!(
        String::from_utf8_lossy(
            &git_in(&project, &["config", "--local", "--get", "http.receivepack"], &envs).stdout
        )
        .trim(),
        "true"
    );
    assert_eq!(
        String::from_utf8_lossy(
            &git_in(
                &project,
                &["config", "--local", "--get", "receive.denyCurrentBranch"],
                &envs
            )
            .stdout
        )
        .trim(),
        "updateInstead"
    );
    let rev = git_in(&project, &["rev-parse", "HEAD"], &envs);
    assert_eq!(String::from_utf8_lossy(&rev.stdout).trim(), commit);
    let log = git_in(&project, &["log", "--oneline"], &envs);
    assert!(String::from_utf8_lossy(&log.stdout).contains("init: mod_a"));
    let author = git_in(&project, &["log", "-1", "--format=%an <%ae>"], &envs);
    assert_eq!(
        String::from_utf8_lossy(&author.stdout).trim(),
        "dstjit <dstjit@local>"
    );
    let local_name = git_in(&project, &["config", "--local", "--get", "user.name"], &envs);
    assert!(!local_name.status.success(), "fallback must not be written");

    // 显式 --git-name / --git-email 写 repo-local。
    let custom = json(&dstjit_with_env(
        &[
            "dev",
            "new",
            "mod_b",
            "--dir",
            s,
            "--git-name",
            "Alice",
            "--git-email",
            "alice@example.test",
            "--json",
        ],
        &envs,
    ));
    assert_eq!(custom["git"]["initialized"], true, "{custom}");
    assert_eq!(
        custom["git"]["local"],
        serde_json::json!({"name": "Alice", "email": "alice@example.test"})
    );
    let project_b = server.join("dev_mods/mod_b");
    let author_b = git_in(&project_b, &["log", "-1", "--format=%an <%ae>"], &envs);
    assert_eq!(
        String::from_utf8_lossy(&author_b.stdout).trim(),
        "Alice <alice@example.test>"
    );

    // 继承 global 身份：local 为空，提交用 global。
    fs::write(
        temp.0.join("gitconfig"),
        "[user]\n\tname = Global User\n\temail = global@example.test\n",
    )
    .unwrap();
    let inherited = json(&dstjit_with_env(
        &["dev", "new", "mod_g", "--dir", s, "--json"],
        &envs,
    ));
    assert_eq!(inherited["git"]["local"], serde_json::json!({"name": "", "email": ""}));
    let project_g = server.join("dev_mods/mod_g");
    let author_g = git_in(&project_g, &["log", "-1", "--format=%an <%ae>"], &envs);
    assert_eq!(
        String::from_utf8_lossy(&author_g.stdout).trim(),
        "Global User <global@example.test>"
    );

    // --no-git：无 .git，JSON skipped。
    let no_git = json(&dstjit_with_env(
        &["dev", "new", "mod_c", "--dir", s, "--no-git", "--json"],
        &envs,
    ));
    assert_eq!(
        no_git["git"],
        serde_json::json!({"initialized": false, "skipped": true})
    );
    assert!(!server.join("dev_mods/mod_c/.git").exists());

    // dev files 不列 .git。
    let files = json(&dstjit_with_env(
        &["dev", "files", "mod_a", "--dir", s, "--json"],
        &envs,
    ));
    assert!(
        files["files"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| !entry["path"].as_str().unwrap().starts_with(".git")),
        "{files}"
    );

    // dev apply 跳过 .git 与 node_modules。
    fs::create_dir_all(project.join("node_modules/pkg")).unwrap();
    fs::write(project.join("node_modules/pkg/index.js"), "x").unwrap();
    let applied = json(&dstjit_with_env(
        &["dev", "apply", "mod_a", "--dir", s, "--json"],
        &envs,
    ));
    assert_eq!(applied["ok"], true, "{applied}");
    let target = server.join("mods/mod_a");
    assert!(target.join("modinfo.lua").is_file());
    assert!(!target.join(".git").exists(), "target must not contain .git");
    assert!(
        !target.join("node_modules").exists(),
        "target must not contain node_modules"
    );

    // 输入校验。
    let long_name = "x".repeat(101);
    let bad_name = dstjit_with_env(
        &["dev", "new", "mod_bad1", "--dir", s, "--git-name", &long_name],
        &envs,
    );
    assert_eq!(bad_name.status.code(), Some(2));
    let bad_email = dstjit_with_env(
        &[
            "dev",
            "new",
            "mod_bad2",
            "--dir",
            s,
            "--git-email",
            "a\nb",
        ],
        &envs,
    );
    assert_eq!(bad_email.status.code(), Some(2));
    assert!(!server.join("dev_mods/mod_bad1").exists());
    assert!(!server.join("dev_mods/mod_bad2").exists());
}

#[test]
fn dev_new_git_failure_keeps_generated_files() {
    let temp = TempDir::new("gitfail");
    let server = temp.0.join("server");
    fs::create_dir_all(&server).unwrap();
    let empty_path = temp.0.join("nobin");
    fs::create_dir_all(&empty_path).unwrap();
    let mut envs = isolated_git_env(&temp);
    envs.push((
        "PATH".to_string(),
        empty_path.to_string_lossy().into_owned(),
    ));
    let output = dstjit_with_env(
        &[
            "dev",
            "new",
            "broken_mod",
            "--dir",
            server.to_str().unwrap(),
            "--json",
        ],
        &envs,
    );
    assert!(!output.status.success(), "must fail without git");
    assert_ne!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let value: Value = serde_json::from_str(stdout.trim()).expect("json on failure");
    assert_eq!(value["ok"], false, "{value}");
    assert!(
        value["git"]["error"]
            .as_str()
            .is_some_and(|error| error.contains("git")),
        "{value}"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("git"), "{stderr}");
    let project = server.join("dev_mods/broken_mod");
    assert!(project.join("modinfo.lua").is_file());
    assert!(project.join("modmain.lua").is_file());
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

#[test]
fn dev_templates_lists_create_and_add_templates() {
    let output = dstjit(&["dev", "templates", "--json"]);
    let manifest = json(&output);
    let templates = manifest["templates"].as_array().expect("templates");
    let ids: Vec<&str> = templates
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        vec![
            "blank",
            "prefab",
            "hook",
            "recipe",
            "worldgen",
            "ui",
            "server",
            "character",
            "component",
            "widget"
        ]
    );
    let component = templates
        .iter()
        .find(|item| item["id"] == "component")
        .unwrap();
    assert_eq!(component["addable"], true);
    assert_eq!(component["creatable"], false);
    let blank = templates.iter().find(|item| item["id"] == "blank").unwrap();
    assert_eq!(blank["addable"], false);
    assert_eq!(blank["files"], serde_json::json!(["modinfo.lua", "modmain.lua"]));
}

#[test]
fn dev_new_supports_every_template_and_validates_extra_names() {
    let temp = TempDir::new("templates");
    let server = temp.0.join("server");
    fs::create_dir_all(&server).unwrap();
    let s = server.to_str().unwrap();

    let templates = [
        ("blank", vec!["modinfo.lua", "modmain.lua"]),
        (
            "prefab",
            vec!["modinfo.lua", "modmain.lua", "scripts/prefabs/prefab_mod.lua"],
        ),
        ("hook", vec!["modinfo.lua", "modmain.lua"]),
        ("recipe", vec!["modinfo.lua", "modmain.lua"]),
        (
            "worldgen",
            vec!["modinfo.lua", "modmain.lua", "modworldgenmain.lua"],
        ),
        (
            "ui",
            vec![
                "modinfo.lua",
                "modmain.lua",
                "scripts/widgets/ui_mod_widget.lua",
            ],
        ),
        ("server", vec!["modinfo.lua", "modmain.lua"]),
        (
            "character",
            vec![
                "modinfo.lua",
                "modmain.lua",
                "scripts/prefabs/character_mod.lua",
                "scripts/speech_character_mod.lua",
                "bigportraits/",
                "images/",
                "anim/",
            ],
        ),
    ];
    for (template, expected) in &templates {
        let folder = format!("{template}_mod");
        let created = json(&dstjit(&[
            "dev",
            "new",
            &folder,
            "--dir",
            s,
            "--template",
            template,
            "--json",
        ]));
        assert_eq!(created["ok"], true, "{template}: {created}");
        assert_eq!(created["template"], *template);
        assert_eq!(created["files"], serde_json::json!(expected), "{template}");
        let project = server.join("dev_mods").join(folder);
        for rel in expected {
            let path = project.join(rel);
            if rel.ends_with('/') {
                assert!(path.is_dir(), "{template}: missing dir {rel}");
            } else {
                assert!(path.is_file(), "{template}: missing file {rel}");
            }
        }
    }

    let listed = json(&dstjit(&["dev", "list", "--dir", s, "--json"]));
    let projects = listed["projects"].as_array().expect("projects");
    assert_eq!(projects.len(), 8);
    if ref_so_available() {
        for project in projects {
            assert_eq!(project["valid"], true, "{listed}");
        }
    }

    // 显式 prefab 名生成 scripts/prefabs/sword.lua 并登记 PrefabFiles。
    let sword = json(&dstjit(&[
        "dev",
        "new",
        "sword_mod",
        "--dir",
        s,
        "--template",
        "prefab",
        "--prefab-name",
        "sword",
        "--json",
    ]));
    assert_eq!(sword["prefab_name"], "sword", "{sword}");
    let sword_dir = server.join("dev_mods/sword_mod");
    assert!(sword_dir.join("scripts/prefabs/sword.lua").is_file());
    let modmain = fs::read_to_string(sword_dir.join("modmain.lua")).unwrap();
    assert!(modmain.contains("PrefabFiles"), "{modmain}");
    assert!(modmain.contains("\"sword\""), "{modmain}");

    let long_name = "x".repeat(65);
    let bad_cases: [(&str, &str); 3] = [
        ("--prefab-name", "bad/name"),
        ("--widget-name", "bad name"),
        ("--char-name", &long_name),
    ];
    for (flag, value) in bad_cases {
        let args = [
            "dev",
            "new",
            "bad_extra",
            "--dir",
            s,
            "--template",
            "blank",
            flag,
            value,
            "--json",
        ];
        let output = dstjit(&args);
        assert_eq!(output.status.code(), Some(2), "{flag}={value}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("必须匹配"), "{stderr}");
    }

    let unknown = dstjit(&[
        "dev", "new", "x_mod", "--dir", s, "--template", "bogus", "--json",
    ]);
    assert_eq!(unknown.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("未知模板"));
}

#[test]
fn dev_add_handles_all_templates_and_conflicts() {
    let temp = TempDir::new("add");
    let server = temp.0.join("server");
    fs::create_dir_all(&server).unwrap();
    let s = server.to_str().unwrap();

    let created = json(&dstjit(&["dev", "new", "add_demo", "--dir", s, "--json"]));
    assert_eq!(created["ok"], true);
    let project = server.join("dev_mods/add_demo");

    let prefab = json(&dstjit(&[
        "dev", "add", "add_demo", "prefab", "--dir", s, "--name", "sword", "--json",
    ]));
    assert_eq!(prefab["open"], "scripts/prefabs/sword.lua");
    assert!(project.join("scripts/prefabs/sword.lua").is_file());
    let modmain = fs::read_to_string(project.join("modmain.lua")).unwrap();
    assert!(modmain.contains("PrefabFiles"), "{modmain}");
    assert!(modmain.contains("\"sword\""), "{modmain}");

    let component = json(&dstjit(&[
        "dev", "add", "add_demo", "component", "--dir", s, "--json",
    ]));
    assert_eq!(component["name"], "add_demo");
    assert!(project.join("scripts/components/add_demo.lua").is_file());

    let widget = json(&dstjit(&[
        "dev", "add", "add_demo", "widget", "--dir", s, "--json",
    ]));
    assert_eq!(widget["name"], "add_demo_widget");
    assert!(project.join("scripts/widgets/add_demo_widget.lua").is_file());

    let character = json(&dstjit(&[
        "dev", "add", "add_demo", "character", "--dir", s, "--name", "hero", "--json",
    ]));
    assert_eq!(character["name"], "hero");
    assert!(project.join("scripts/prefabs/hero.lua").is_file());
    assert!(project.join("scripts/speech_hero.lua").is_file());

    let worldgen = json(&dstjit(&[
        "dev", "add", "add_demo", "worldgen", "--dir", s, "--json",
    ]));
    assert_eq!(worldgen["open"], "modworldgenmain.lua");
    assert!(project.join("modworldgenmain.lua").is_file());

    for template in ["recipe", "hook", "server"] {
        let added = json(&dstjit(&[
            "dev", "add", "add_demo", template, "--dir", s, "--json",
        ]));
        assert_eq!(added["ok"], true, "{template}: {added}");
    }
    let modmain = fs::read_to_string(project.join("modmain.lua")).unwrap();
    for marker in [
        "-- [dstjit template: recipe] begin",
        "-- [dstjit template: hook] begin",
        "-- [dstjit template: server] begin",
    ] {
        assert!(modmain.contains(marker), "{modmain}");
    }

    // 冲突全部返回 2 且不修改文件。
    for args in [
        vec!["dev", "add", "add_demo", "prefab", "--dir", s, "--name", "sword", "--json"],
        vec!["dev", "add", "add_demo", "component", "--dir", s, "--json"],
        vec!["dev", "add", "add_demo", "widget", "--dir", s, "--json"],
        vec!["dev", "add", "add_demo", "character", "--dir", s, "--name", "hero", "--json"],
        vec!["dev", "add", "add_demo", "worldgen", "--dir", s, "--json"],
        vec!["dev", "add", "add_demo", "recipe", "--dir", s, "--json"],
        vec!["dev", "add", "add_demo", "hook", "--dir", s, "--json"],
        vec!["dev", "add", "add_demo", "server", "--dir", s, "--json"],
    ] {
        let output = dstjit(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("已存在"),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(
        fs::read_to_string(project.join("modmain.lua")).unwrap(),
        modmain
    );

    let listed = json(&dstjit(&["dev", "list", "--dir", s, "--json"]));
    let projects = listed["projects"].as_array().expect("projects");
    assert_eq!(projects.len(), 1);
    if ref_so_available() {
        assert_eq!(projects[0]["valid"], true, "{listed}");
    }
}

#[test]
fn dev_mkdir_creates_dirs_and_files_lists_empty_dirs() {
    let temp = TempDir::new("mkdir");
    let server = temp.0.join("server");
    fs::create_dir_all(&server).unwrap();
    let s = server.to_str().unwrap();

    let created = json(&dstjit(&["dev", "new", "dir_demo", "--dir", s, "--json"]));
    assert_eq!(created["ok"], true);
    let project = server.join("dev_mods/dir_demo");

    let maps = json(&dstjit(&[
        "dev", "mkdir", "dir_demo", "maps", "--dir", s, "--json",
    ]));
    assert_eq!(maps, serde_json::json!({"ok": true, "path": "maps"}));
    assert!(project.join("maps").is_dir());

    let nested = json(&dstjit(&[
        "dev", "mkdir", "dir_demo", "a/b", "--dir", s, "--json",
    ]));
    assert_eq!(nested["path"], "a/b");
    assert!(project.join("a/b").is_dir());

    let files = json(&dstjit(&["dev", "files", "dir_demo", "--dir", s, "--json"]));
    let entries = files["files"].as_array().expect("files");
    let maps_entry = entries
        .iter()
        .find(|entry| entry["path"] == "maps")
        .expect("empty dir listed");
    assert_eq!(maps_entry["type"], "dir");
    assert!(
        entries.iter().any(|entry| entry["path"] == "a/b"),
        "{files}"
    );

    let duplicate = dstjit(&[
        "dev", "mkdir", "dir_demo", "maps", "--dir", s, "--json",
    ]);
    assert_eq!(duplicate.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&duplicate.stderr).contains("已存在"));

    for bad in ["../x", "/etc/passwd", "a/../b", "a//b", ""] {
        let output = dstjit(&[
            "dev", "mkdir", "dir_demo", bad, "--dir", s, "--json",
        ]);
        assert_eq!(output.status.code(), Some(2), "bad path {bad:?}");
    }

    let missing = dstjit(&["dev", "mkdir", "missing_mod", "maps", "--dir", s, "--json"]);
    assert_eq!(missing.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("不存在"));
}
