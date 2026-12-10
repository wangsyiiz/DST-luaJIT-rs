//! 冒烟被测进程：打印 pid → `mkdir("../data")` → `chdir("../data")` → 正常退出 0。
//!
//! 用 `DSTJIT_SMOKE_DIR` 指定沙箱根目录；默认放到系统临时目录。
//! 本程序不认识注入器，只依赖 `LD_PRELOAD` 的壳去接管 `chdir`。

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process;

fn main() {
    println!("pid={}", process::id());

    let base = env::var_os("DSTJIT_SMOKE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| env::temp_dir().join(format!("dstjit-smoke-{}", process::id())));
    let work = base.join("work");

    if let Err(e) = run(&work) {
        eprintln!("smoke_exe: {e}");
        process::exit(2);
    }
}

fn run(work: &Path) -> std::io::Result<()> {
    fs::create_dir_all(work)?;
    env::set_current_dir(work)?;

    // 这两步就是验收要求的 mkdir("../data") + chdir("../data")；
    // 后者会命中注入器的 chdir 钩子。
    fs::create_dir_all("../data")?;
    env::set_current_dir("../data")?;

    println!("cwd={}", env::current_dir()?.display());
    Ok(())
}
