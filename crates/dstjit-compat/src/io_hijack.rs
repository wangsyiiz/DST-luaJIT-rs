//! IO 劫持：让引擎从散文件/工坊目录读脚本，并处理 `scripts.zip`。
//!
//! 上游：`plugins/plugin_core_vm/io/gameio.cpp`（431 行）+ `DisableScriptZip()`
//! （把 `"DEV=databundles/scripts.zip"` 就地改成 `script1.zip`，`DontStarveInjector.cpp:253-262`）。

use std::path::{Path, PathBuf};

/// 工坊目录解析优先级：`-ugc_directory` → UGC 回调 → `workshop/content/322330`。
pub fn workshop_content_dir(game_root: &Path) -> PathBuf {
    game_root.join("workshop").join("content").join("322330")
}

/// TODO: 装 file interface 钩子（上游替换 `wFile_interface` / `file_interface`）。
pub fn install_file_hijack(_game_root: &Path) -> Result<(), String> {
    Err("io_hijack::install_file_hijack 尚未实现".into())
}
