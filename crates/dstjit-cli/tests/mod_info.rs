//! 模组元数据沙箱：用真实 modinfo 结构验证 `dstjit mod info --json`。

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
            "dstjit-modinfo-{label}-{}-{stamp}",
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

fn ref_so() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("DSTJIT_REF_SO").map(PathBuf::from)
        && path.is_file()
    {
        return Some(path);
    }
    let candidates = [
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/liblua51ref-gcc9.so"),
        PathBuf::from(
            "/home/jerry/orca/workspaces/DST-luaJIT-rs/refbuild/artifacts/liblua51ref-gcc9.so",
        ),
    ];
    candidates.into_iter().find(|path| path.is_file())
}

fn write_mod(root: &Path, id: &str, body: &str) {
    let dir = root.join("mods").join(id);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("modinfo.lua"), body).unwrap();
}

fn run_info(root: &Path, args: &[&str]) -> Output {
    let lib = ref_so().expect("liblua51ref-gcc9.so missing");
    Command::new(env!("CARGO_BIN_EXE_dstjit"))
        .arg("mod")
        .arg("info")
        .args(args)
        .arg("--dir")
        .arg(root)
        .arg("--json")
        .arg("--ref-so")
        .arg(lib)
        .output()
        .expect("run dstjit mod info")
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

fn option_keys(info: &Value) -> Vec<String> {
    info["configuration_options"]
        .as_array()
        .expect("configuration_options")
        .iter()
        .map(|option| option["name"].as_str().unwrap_or_default().to_string())
        .collect()
}

#[test]
fn expression_options_follow_locale_branch() {
    if ref_so().is_none() {
        eprintln!("skip: liblua51ref-gcc9.so missing");
        return;
    }
    let temp = TempDir::new("locale");
    write_mod(
        &temp.0,
        "1001",
        r#"
local L = locale ~= "zh" and locale ~= "zhr"
name = L and "EN Branch" or "中文分支"
configuration_options = L and {
    { name = "en_only", label = "EN Only", default = 1,
      options = { { description = "One", data = 1 }, { description = "Two", data = 2 } } },
} or {
    { name = "zh_only", label = "仅中文", default = "a",
      options = { { description = "甲", data = "a" }, { description = "乙", data = "b" } } },
}
"#,
    );

    let en = json(&run_info(&temp.0, &["1001", "--locale", "en"]));
    assert_eq!(en["ok"], true, "{en}");
    assert_eq!(en["locale"], "en");
    assert_eq!(en["name"], "EN Branch");
    assert_eq!(option_keys(&en), ["en_only"]);

    let zh = json(&run_info(&temp.0, &["1001", "--locale", "zh"]));
    assert_eq!(zh["ok"], true, "{zh}");
    assert_eq!(zh["locale"], "zh");
    assert_eq!(zh["name"], "中文分支");
    assert_eq!(option_keys(&zh), ["zh_only"]);
}

#[test]
fn literal_options_with_description_and_data_are_converted() {
    if ref_so().is_none() {
        eprintln!("skip: liblua51ref-gcc9.so missing");
        return;
    }
    let temp = TempDir::new("literal");
    write_mod(
        &temp.0,
        "1002",
        r#"
name = "Literal Mod"
api_version = 10
dst_compatible = true
configuration_options =
{
    { name = "amount", label = "Amount", default = 2, options = { 1, 5, 10 } },
    { name = "mode", label = "Mode", default = "easy",
      options = { { description = "Easy", data = "easy" },
                  { description = "Hard", data = "hard" } } },
    { name = "fast", label = "Fast", default = false, options = { true, false } },
}
"#,
    );

    let info = json(&run_info(&temp.0, &["1002", "--locale", "en"]));
    assert_eq!(info["ok"], true, "{info}");
    assert_eq!(info["name"], "Literal Mod");
    assert_eq!(info["api_version"], 10);
    assert_eq!(info["dst_compatible"], true);
    let options = info["configuration_options"].as_array().unwrap();
    assert_eq!(options.len(), 3);
    assert_eq!(options[0]["name"], "amount");
    assert_eq!(options[1]["options"][0]["data"], "easy");
    assert_eq!(options[1]["options"][1]["description"], "Hard");
    assert_eq!(options[2]["default"], false);
}

#[test]
fn malicious_modinfo_is_blocked_and_isolated() {
    if ref_so().is_none() {
        eprintln!("skip: liblua51ref-gcc9.so missing");
        return;
    }
    let temp = TempDir::new("evil");
    let marker = temp.0.join("pwned");
    write_mod(
        &temp.0,
        "2001",
        &format!(
            "name = \"Evil\"\nos.execute(\"touch {}\")\n",
            marker.display()
        ),
    );
    write_mod(
        &temp.0,
        "2002",
        "name = \"Good\"\nconfiguration_options = {}\n",
    );
    write_mod(&temp.0, "2003", "name = \"Loop\"\nwhile true do end\n");

    let all = json(&run_info(&temp.0, &["--all"]));
    let mods = all["mods"].as_array().unwrap();
    let evil = mods.iter().find(|info| info["id"] == "2001").unwrap();
    assert_eq!(evil["ok"], false, "{evil}");
    assert!(
        evil["error"]
            .as_str()
            .is_some_and(|error| error.contains("'os'")),
        "{evil}"
    );
    let good = mods.iter().find(|info| info["id"] == "2002").unwrap();
    assert_eq!(good["ok"], true, "{good}");
    let looping = mods.iter().find(|info| info["id"] == "2003").unwrap();
    assert_eq!(looping["ok"], false, "{looping}");
    assert!(
        looping["error"]
            .as_str()
            .is_some_and(|error| error.contains("指令")),
        "{looping}"
    );
    assert!(!marker.exists(), "os.execute 被执行了");
}
