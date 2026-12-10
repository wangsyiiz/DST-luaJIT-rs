//! ELF 解析：模块基址、导出枚举、`.eh_frame`(FDE) 边界。
//!
//! 上游在 Linux 上大量用 FDE 入口作签名锚（`plugin_debug_profiler/ProfilerSignatures.cpp:60/78/95`），
//! 所以这里必须解析 `.eh_frame`，不能只读 `.dynsym`。

use std::collections::BTreeMap;
use std::path::Path;

use goblin::elf::Elf;
use goblin::elf::sym::{STB_GLOBAL, STB_LOCAL, STB_WEAK};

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
    /// 符号值本身（vaddr），不含加载基址。
    pub addr: u64,
    pub size: u64,
}

/// 导出符号的绑定方式。专服的动态导出通常全是 `GLOBAL`；出现 `LOCAL`
/// 说明命中的是 `.symtab` 里的内部符号（不可被动态链接器解析）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolBind {
    Global,
    Local,
}

impl SymbolBind {
    pub fn as_str(self) -> &'static str {
        match self {
            SymbolBind::Global => "GLOBAL",
            SymbolBind::Local => "LOCAL",
        }
    }
}

impl std::fmt::Display for SymbolBind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 一次解析同时产出导出表与绑定汇总，避免 CLI 重复读文件。
#[derive(Debug, Clone)]
pub struct ElfExports {
    pub exports: Vec<Export>,
    pub bind: SymbolBind,
}

/// 用 goblin 解析 ELF64，枚举 `.dynsym`（stripped 二进制唯一来源）与
/// `.symtab`（若有）里已定义、有名字的符号。`addr` 是符号值本身（vaddr）。
///
/// 非 ELF / 不存在的路径返回 `Err`，不 panic。
pub fn inspect_exports(path: &Path) -> Result<ElfExports, Error> {
    let bytes = std::fs::read(path)?;
    let elf = Elf::parse(&bytes)
        .map_err(|e| Error::Other(format!("不是有效的 ELF 文件 {}: {e}", path.display())))?;

    // 名字去重：dynsym 优先（它的值就是动态导出的地址），symtab 只补缺。
    let mut symbols: BTreeMap<String, Export> = BTreeMap::new();
    let mut has_global = false;
    let mut has_local = false;

    collect(&elf.dynsyms, &elf.dynstrtab, &mut symbols, &mut has_global, &mut has_local);
    collect(&elf.syms, &elf.strtab, &mut symbols, &mut has_global, &mut has_local);

    let bind = if has_global || !has_local {
        SymbolBind::Global
    } else {
        SymbolBind::Local
    };
    Ok(ElfExports { exports: symbols.into_values().collect(), bind })
}

/// 导出枚举（不含绑定信息）。`addr` 为符号值本身（vaddr），不加基址。
pub fn list_exports(path: &Path) -> Result<Vec<Export>, Error> {
    Ok(inspect_exports(path)?.exports)
}

fn collect<'a>(
    syms: &goblin::elf::sym::Symtab<'a>,
    strtab: &goblin::strtab::Strtab<'a>,
    out: &mut BTreeMap<String, Export>,
    has_global: &mut bool,
    has_local: &mut bool,
) {
    for sym in syms.iter() {
        // 未定义（导入）符号没有本地地址，跳过。
        if sym.is_import() || sym.st_shndx == 0 || sym.st_value == 0 {
            continue;
        }
        let Some(name) = strtab.get_at(sym.st_name) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        match sym.st_bind() {
            STB_GLOBAL | STB_WEAK if is_lua_api(name) => *has_global = true,
            STB_LOCAL if is_lua_api(name) => *has_local = true,
            _ => {}
        }
        out.entry(name.to_owned()).or_insert(Export {
            name: name.to_owned(),
            addr: sym.st_value,
            size: sym.st_size,
        });
    }
}

fn is_lua_api(name: &str) -> bool {
    name.starts_with("lua_") || name.starts_with("luaL_") || name.starts_with("luaopen_")
}

/// 从 `/proc/self/maps` 找模块的已映射范围（取所有匹配映射的最小 start /
/// 最大 end）。`name` 可以是文件名或路径后缀。找不到返回 `None`。
pub fn module_range_runtime(name: &str) -> Option<ModuleRange> {
    let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
    let mut range: Option<ModuleRange> = None;
    for line in maps.lines() {
        // 形如：7f00-7f10 r-xp 00001000 08:01 1234 /path/to/module
        let mut fields = line.splitn(6, ' ');
        let addr = fields.next()?;
        let _perms = fields.next()?;
        let _offset = fields.next()?;
        let _dev = fields.next()?;
        let _inode = fields.next()?;
        let path = fields.next()?.trim();
        let path = path.strip_suffix(" (deleted)").unwrap_or(path);
        if !path_matches(path, name) {
            continue;
        }
        let (start_s, end_s) = addr.split_once('-')?;
        let start = u64::from_str_radix(start_s, 16).ok()?;
        let end = u64::from_str_radix(end_s, 16).ok()?;
        range = Some(match range {
            Some(r) => ModuleRange { start: r.start.min(start), end: r.end.max(end) },
            None => ModuleRange { start, end },
        });
    }
    range
}

fn path_matches(path: &str, name: &str) -> bool {
    if path == name {
        return true;
    }
    let base = path.rsplit('/').next().unwrap_or(path);
    base == name
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn non_elf_file_returns_err() {
        let path = std::env::temp_dir().join(format!(
            "dstjit-not-elf-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        {
            let mut f = std::fs::File::create(&path).unwrap();
            f.write_all(b"definitely not an ELF file\n").unwrap();
        }
        let err = list_exports(&path);
        let _ = std::fs::remove_file(&path);
        assert!(err.is_err(), "非 ELF 文件必须返回 Err");
    }

    #[test]
    fn missing_path_returns_err() {
        let path = std::env::temp_dir().join("dstjit-does-not-exist-xyz");
        let _ = std::fs::remove_file(&path);
        assert!(list_exports(&path).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn parses_own_test_binary() {
        let exe = std::env::current_exe().unwrap();
        let exports = list_exports(&exe).expect("测试二进制本身应是可解析的 ELF");
        assert!(!exports.is_empty(), "未 stripped 的测试二进制应有符号");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn finds_own_module_range() {
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_string_lossy().into_owned();
        let range = module_range_runtime(&name).expect("当前进程必须映射自己的可执行文件");
        assert!(range.start < range.end);
        assert!(module_range_runtime("dstjit-no-such-module-xyz").is_none());
    }
}
