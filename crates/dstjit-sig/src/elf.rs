//! ELF 解析：模块基址、导出枚举、`.eh_frame`(FDE) 边界。
//!
//! 上游在 Linux 上大量用 FDE 入口作签名锚（`plugin_debug_profiler/ProfilerSignatures.cpp:60/78/95`），
//! 所以这里必须解析 `.eh_frame`，不能只读 `.dynsym`。

use std::path::Path;

use dstjit_common::Error;

/// 已映射的模块范围。
#[derive(Debug, Clone, Copy)]
pub struct ModuleRange {
    pub start: u64,
    pub end: u64,
}

impl ModuleRange {
    pub fn contains(&self, addr: u64) -> bool {
        (self.start..self.end).contains(&addr)
    }
}

/// 一个导出符号（`lua_*` / `luaL_*` / `luaopen_*`）。
#[derive(Debug, Clone)]
pub struct Export {
    pub name: String,
    pub addr: u64,
    pub size: u64,
}

/// TODO: 用 goblin 解析，产出导出表 + FDE 区间。
pub fn list_exports(_path: &Path) -> Result<Vec<Export>, Error> {
    Err(Error::Other("elf::list_exports 尚未实现（下一步：goblin + .eh_frame）".into()))
}

/// TODO: 从 `/proc/self/maps` 找模块加载基址（运行期用）。
pub fn module_range_runtime(_name: &str) -> Option<ModuleRange> {
    None
}
