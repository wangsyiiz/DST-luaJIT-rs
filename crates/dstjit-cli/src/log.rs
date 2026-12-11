//! `dstjit-cli.log` 追加日志。格式：
//! `<UTC RFC3339> <level> step=<name> code=<CODE> msg=<...>`。

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::util::{rfc3339_utc, unix_now};

pub struct CliLog {
    path: PathBuf,
}

impl CliLog {
    /// 打开（必要时创建）日志目录。目录不可写时返回错误，调用方以 5 退出。
    pub fn open(lib_dir: &Path) -> std::io::Result<Self> {
        std::fs::create_dir_all(lib_dir)?;
        let path = lib_dir.join("dstjit-cli.log");
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)?;
        Ok(Self { path })
    }

    pub fn line(&self, level: &str, step: &str, code: &str, msg: &str) {
        let msg = msg.replace('\n', "\\n").replace('\r', "");
        let line = format!(
            "{} {level} step={step} code={code} msg={msg}\n",
            rfc3339_utc(unix_now())
        );
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            let _ = file.write_all(line.as_bytes());
        }
    }

    /// steamcmd 原始输出全文，一行一条，带 `steamcmd:` 前缀。
    pub fn steam_raw(&self, text: &str) {
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            for line in text.lines() {
                let _ = writeln!(
                    file,
                    "{} INFO step=steam code=STEAMCMD msg=steamcmd: {line}",
                    rfc3339_utc(unix_now())
                );
            }
        }
    }
}
