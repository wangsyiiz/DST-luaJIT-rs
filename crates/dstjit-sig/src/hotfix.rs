//! 引擎侧 hotfix 的识别：pattern 定位函数入口 + 三条 landmark 同时成立。
//!
//! 与 API 符号不同，hotfix 的目标不是 Lua C API，而是引擎自己写死的
//! layout helper（第一处是 `engine.register_debug_getsize`）。这些函数
//! 不能用"写死 RVA"识别：Klei 每次构建都会挪地址。这里用
//!
//! 1. 签名库里的字节 pattern 找到函数入口；
//! 2. 用 iced-x86 解码函数体，验证三条 landmark：
//!    a) 引用了字符串 `"debug"` 与 `"getsize"`；
//!    b) 以 `LUA_GLOBALSINDEX`（-10002）作为 `lua_getfield` 的第 2 实参；
//!    c) 末尾调用 `lua_pushcclosure`，随后调用 `lua_setfield`；
//! 3. `rva` 从 pattern 命中位置反推，构建期存的 `rva` 只做交叉核对。

use std::path::Path;

use goblin::elf::Elf;
use goblin::elf::program_header::PT_LOAD;
use iced_x86::{Decoder, DecoderOptions, Mnemonic, OpKind, Register};

use dstjit_common::{Error, SignatureError};

use crate::db::{How, SignatureDb};
use crate::fde::FuncRanges;
use crate::pattern::Pattern;

/// `LUA_GLOBALSINDEX`（Lua 5.1 伪索引）。
pub const LUA_GLOBALSINDEX: i32 = -10002;

/// 本任务实现的唯一 hotfix 名字。
pub const REGISTER_DEBUG_GETSIZE: &str = "engine.register_debug_getsize";

/// 识别一条 hotfix 所需的 API RVA（全部来自签名库的 `symbols`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApiRvas {
    pub lua_getfield: u64,
    pub lua_pushcclosure: u64,
    pub lua_setfield: u64,
}

/// 从 RVA 读文件字节的最小抽象：生产用 ELF 的 PT_LOAD 映射，单测可用
/// `file offset == vaddr` 的平坦映射。
pub trait VaddrImage {
    fn bytes_at(&self, vaddr: u64, len: usize) -> Option<&[u8]>;
}

/// ELF 文件 + PT_LOAD 映射。
pub struct ElfImage<'a> {
    pub image: &'a [u8],
    pub elf: &'a Elf<'a>,
}

impl VaddrImage for ElfImage<'_> {
    fn bytes_at(&self, vaddr: u64, len: usize) -> Option<&[u8]> {
        let file = vaddr_to_file_offset(self.elf, vaddr)?;
        self.image.get(file..file.checked_add(len)?)
    }
}

impl ApiRvas {
    pub fn from_db(db: &SignatureDb) -> Result<Self, Error> {
        Ok(Self {
            lua_getfield: symbol_rva(db, "lua_getfield")?,
            lua_pushcclosure: symbol_rva(db, "lua_pushcclosure")?,
            lua_setfield: symbol_rva(db, "lua_setfield")?,
        })
    }
}

/// 三条 landmark 的命中位置（相对函数入口的字节偏移），供日志/报告使用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandmarkReport {
    pub debug_string_rva: u64,
    pub getsize_string_rva: u64,
    pub globals_index_offset: usize,
    pub getfield_call_offset: usize,
    pub pushcclosure_call_offset: usize,
    pub setfield_call_offset: usize,
}

/// 运行期定位结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocatedHotfix {
    /// 签名库里的名字。
    pub name: String,
    /// 构建期参考 RVA（来自签名库）。
    pub stored_rva: u64,
    /// 从 pattern 命中位置反推的 RVA。
    pub rva: u64,
    /// `module_base + rva`。
    pub site: u64,
    /// landmark 细节（仅 landmark hotfix）。
    pub landmarks: Option<LandmarkReport>,
}

/// 按签名库的 `hotfixes` 逐条定位；任何一条缺失/歧义/landmark 不成立
/// 都返回 Err（调用方据此回退 game）。
pub fn locate_hotfixes(
    db: &SignatureDb,
    base: u64,
    exe: &Path,
) -> Result<Vec<LocatedHotfix>, Error> {
    if db.hotfixes.is_empty() {
        return Ok(Vec::new());
    }
    let bytes = std::fs::read(exe)?;
    let elf = Elf::parse(&bytes)
        .map_err(|e| Error::Elf(format!("不是有效的 ELF 文件 {}: {e}", exe.display())))?;
    let ranges = FuncRanges::parse_elf(exe)?;
    let api = ApiRvas::from_db(db)?;
    let (text_start, text_end) = text_file_range(&elf, &bytes)?;

    let mut located = Vec::new();
    for (name, hf) in &db.hotfixes {
        if hf.how == How::Internal {
            continue;
        }
        if name != REGISTER_DEBUG_GETSIZE {
            // 10c S1 先让 io_hijack 的 hotfix（scripts_zip / require / kleiloadlua）
            // 入库；它们的运行期识别/装钩属于后续步骤。本阶段只识别已实现的
            // debug.getsize，其余条目跳过，避免 S1 的签名数据变成 mode=jit
            // 的启动故障（mode=jit 仍按已实现项 fail-closed）。
            continue;
        }
        let pattern = Pattern::parse(&hf.pattern)?;
        let hits = pattern.find_all(&bytes[text_start..text_end]);
        if hits.is_empty() {
            return Err(signature_err(format!("{name}: pattern 未命中")));
        }
        if hits.len() > 1 {
            return Err(signature_err(format!(
                "{name}: pattern 命中 {} 处（要求唯一）",
                hits.len()
            )));
        }
        let pattern_file = text_start + hits[0];
        let pattern_vaddr = file_offset_to_vaddr(&elf, pattern_file as u64)
            .ok_or_else(|| signature_err(format!("{name}: pattern 命中不在任何 PT_LOAD 段内")))?;
        let func_rva = pattern_vaddr
            .checked_sub(hf.pattern_offset)
            .ok_or_else(|| signature_err(format!("{name}: pattern_offset 超出命中地址")))?;
        let stored_rva = parse_rva(&hf.rva)?;
        let (range_start, range_end) = ranges
            .range_of(func_rva)
            .ok_or_else(|| signature_err(format!("{name}: 0x{func_rva:x} 不在任何 FDE 范围内")))?;
        if range_start != func_rva {
            return Err(signature_err(format!(
                "{name}: 0x{func_rva:x} 不是 FDE 函数入口（入口 0x{range_start:x}）"
            )));
        }
        let func_file = vaddr_to_file_offset(&elf, func_rva)
            .ok_or_else(|| signature_err(format!("{name}: 函数入口不在 PT_LOAD 内")))?;
        let func_len = usize::try_from(range_end - range_start)
            .map_err(|_| signature_err(format!("{name}: 函数范围过大")))?;
        let func = bytes
            .get(func_file..func_file + func_len)
            .ok_or_else(|| signature_err(format!("{name}: 函数范围越过文件末尾")))?;
        let image = ElfImage {
            image: &bytes,
            elf: &elf,
        };
        let landmarks =
            verify_register_debug_getsize(func, func_rva, &image, &api).map_err(|e| match e {
                Error::Signature(SignatureError::PatternMismatch(msg)) => {
                    signature_err(format!("{name}: {msg}"))
                }
                other => other,
            })?;
        let site = base
            .checked_add(func_rva)
            .ok_or_else(|| signature_err(format!("{name}: base+rva 溢出")))?;
        located.push(LocatedHotfix {
            name: name.clone(),
            stored_rva,
            rva: func_rva,
            site,
            landmarks: Some(landmarks),
        });
    }
    Ok(located)
}

/// 校验 `engine.register_debug_getsize` 的三条 landmark。
///
/// `func` 是函数体字节，`func_rva` 是它的 RVA；`image` 是完整 exe 文件，
/// 用于读取 `"debug"` / `"getsize"` 字符串目标。
pub fn verify_register_debug_getsize(
    func: &[u8],
    func_rva: u64,
    image: &dyn VaddrImage,
    api: &ApiRvas,
) -> Result<LandmarkReport, Error> {
    let mut debug_lea = None;
    let mut getsize_lea = None;
    let mut globals_index = None;
    let mut getfield_call = None;
    let mut pushcclosure_call = None;
    let mut setfield_call = None;

    let mut decoder = Decoder::with_ip(64, func, func_rva, DecoderOptions::NONE);
    while decoder.can_decode() {
        let instr = decoder.decode();
        let offset = (instr.ip() - func_rva) as usize;
        if instr.mnemonic() == Mnemonic::Lea && instr.is_ip_rel_memory_operand() {
            let target = instr.ip_rel_memory_address();
            if debug_lea.is_none() && target_bytes_eq(image, target, b"debug\0") {
                debug_lea = Some(offset);
            }
            if getsize_lea.is_none() && target_bytes_eq(image, target, b"getsize\0") {
                getsize_lea = Some(offset);
            }
        } else if instr.mnemonic() == Mnemonic::Mov
            && instr.op0_kind() == OpKind::Register
            && instr.op0_register() == Register::ESI
            && instr.op1_kind() == OpKind::Immediate32
            && instr.immediate32() as i32 == LUA_GLOBALSINDEX
        {
            globals_index = Some(offset);
        } else if instr.mnemonic() == Mnemonic::Call && instr.op0_kind() == OpKind::NearBranch64 {
            let target = instr.near_branch64();
            if target == api.lua_getfield {
                getfield_call = Some(offset);
            } else if target == api.lua_pushcclosure {
                pushcclosure_call = Some(offset);
            } else if target == api.lua_setfield {
                setfield_call = Some(offset);
            }
        }
    }

    let debug_lea =
        debug_lea.ok_or_else(|| signature_err("landmark ①: 未引用字符串 \"debug\"".into()))?;
    let getsize_lea =
        getsize_lea.ok_or_else(|| signature_err("landmark ①: 未引用字符串 \"getsize\"".into()))?;
    let globals_index = globals_index.ok_or_else(|| {
        signature_err(format!(
            "landmark ②: 未把 LUA_GLOBALSINDEX({LUA_GLOBALSINDEX}) 作为 lua_getfield 第 2 实参"
        ))
    })?;
    let getfield_call =
        getfield_call.ok_or_else(|| signature_err("landmark ②: 未调用 lua_getfield".into()))?;
    if globals_index > getfield_call || getfield_call - globals_index > 32 {
        return Err(signature_err(
            "landmark ②: LUA_GLOBALSINDEX 不在 lua_getfield 调用前 32 字节内".into(),
        ));
    }
    if debug_lea > getfield_call || getfield_call - debug_lea > 32 {
        return Err(signature_err(
            "landmark ②: \"debug\" 引用不在 lua_getfield 调用前 32 字节内".into(),
        ));
    }
    let pushcclosure_call = pushcclosure_call
        .ok_or_else(|| signature_err("landmark ③: 未调用 lua_pushcclosure".into()))?;
    let setfield_call =
        setfield_call.ok_or_else(|| signature_err("landmark ③: 未调用 lua_setfield".into()))?;
    if pushcclosure_call >= setfield_call {
        return Err(signature_err(
            "landmark ③: lua_pushcclosure 不在 lua_setfield 之前".into(),
        ));
    }
    let debug_string_rva = lea_target_rva(func, func_rva, debug_lea)?;
    let getsize_string_rva = lea_target_rva(func, func_rva, getsize_lea)?;

    Ok(LandmarkReport {
        debug_string_rva,
        getsize_string_rva,
        globals_index_offset: globals_index,
        getfield_call_offset: getfield_call,
        pushcclosure_call_offset: pushcclosure_call,
        setfield_call_offset: setfield_call,
    })
}

fn lea_target_rva(func: &[u8], func_rva: u64, offset: usize) -> Result<u64, Error> {
    let mut decoder = Decoder::with_ip(64, func, func_rva, DecoderOptions::NONE);
    while decoder.can_decode() {
        let instr = decoder.decode();
        if (instr.ip() - func_rva) as usize == offset {
            return Ok(instr.ip_rel_memory_address());
        }
    }
    Err(signature_err(format!("找不到偏移 0x{offset:x} 的指令")))
}

fn target_bytes_eq(image: &dyn VaddrImage, vaddr: u64, want: &[u8]) -> bool {
    image
        .bytes_at(vaddr, want.len())
        .is_some_and(|got| got == want)
}

fn symbol_rva(db: &SignatureDb, name: &str) -> Result<u64, Error> {
    let sym = db
        .symbols
        .get(name)
        .ok_or_else(|| Error::Signature(SignatureError::NotFound(name.into())))?;
    parse_rva(&sym.rva)
}

pub(crate) fn parse_rva(text: &str) -> Result<u64, Error> {
    let trimmed = text.trim();
    let hex = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .ok_or_else(|| Error::Config(format!("RVA 必须是 0x 前缀十六进制: `{text}`")))?;
    u64::from_str_radix(&hex.replace('_', ""), 16)
        .map_err(|e| Error::Config(format!("非法 RVA `{text}`: {e}")))
}

pub(crate) fn signature_err(msg: String) -> Error {
    Error::Signature(SignatureError::PatternMismatch(msg))
}

pub(crate) fn text_file_range(elf: &Elf<'_>, image: &[u8]) -> Result<(usize, usize), Error> {
    for sh in &elf.section_headers {
        let Some(name) = elf.shdr_strtab.get_at(sh.sh_name) else {
            continue;
        };
        if name != ".text" {
            continue;
        }
        let start = sh.sh_offset as usize;
        let end = start
            .checked_add(sh.sh_size as usize)
            .filter(|&end| end <= image.len())
            .ok_or_else(|| Error::Elf(".text 越界".into()))?;
        return Ok((start, end));
    }
    Err(Error::Elf(".text 段缺失".into()))
}

pub(crate) fn vaddr_to_file_offset(elf: &Elf<'_>, vaddr: u64) -> Option<usize> {
    for ph in &elf.program_headers {
        if ph.p_type != PT_LOAD {
            continue;
        }
        let end = ph.p_vaddr.checked_add(ph.p_filesz)?;
        if vaddr >= ph.p_vaddr && vaddr < end {
            return usize::try_from(ph.p_offset + (vaddr - ph.p_vaddr)).ok();
        }
    }
    None
}

pub(crate) fn file_offset_to_vaddr(elf: &Elf<'_>, offset: u64) -> Option<u64> {
    for ph in &elf.program_headers {
        if ph.p_type != PT_LOAD {
            continue;
        }
        let end = ph.p_offset.checked_add(ph.p_filesz)?;
        if offset >= ph.p_offset && offset < end {
            return Some(ph.p_vaddr + (offset - ph.p_offset));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const GETFIELD: u64 = 0x1000;
    const PUSHCCLOSURE: u64 = 0x1100;
    const SETFIELD: u64 = 0x1200;

    /// 合成一段函数体：两条 lea 分别指向字符串区，`mov esi,-10002` +
    /// `call lua_getfield`，最后 `call lua_pushcclosure` / `call lua_setfield`。
    fn synthetic() -> (Vec<u8>, Vec<u8>, u64, u64) {
        // 函数体放在 vaddr 0x4000；字符串放在 0x5000 / 0x5010。
        let func_rva = 0x4000u64;
        let debug_rva = 0x5000u64;
        let getsize_rva = 0x5010u64;
        let mut image = vec![0u8; 0x6000];
        image[0x5000..0x5000 + 6].copy_from_slice(b"debug\0");
        image[0x5010..0x5010 + 8].copy_from_slice(b"getsize\0");

        let mut func = Vec::new();
        // lea rdx, [rip + (debug_rva - (func_rva+7))]
        {
            let end = func_rva + func.len() as u64 + 7;
            func.extend_from_slice(&[0x48, 0x8d, 0x15]);
            func.extend_from_slice(&((debug_rva as i64 - end as i64) as i32).to_le_bytes());
        }
        // mov esi, -10002
        func.extend_from_slice(&[0xbe]);
        func.extend_from_slice(&LUA_GLOBALSINDEX.to_le_bytes());
        // call lua_getfield
        {
            let end = func_rva + func.len() as u64 + 5;
            func.push(0xe8);
            func.extend_from_slice(&((GETFIELD as i64 - end as i64) as i32).to_le_bytes());
        }
        // lea rsi, [rip + (getsize_rva - ...)]  (getsize 字符串引用)
        {
            let end = func_rva + func.len() as u64 + 7;
            func.extend_from_slice(&[0x48, 0x8d, 0x35]);
            func.extend_from_slice(&((getsize_rva as i64 - end as i64) as i32).to_le_bytes());
        }
        // call lua_pushcclosure
        {
            let end = func_rva + func.len() as u64 + 5;
            func.push(0xe8);
            func.extend_from_slice(&((PUSHCCLOSURE as i64 - end as i64) as i32).to_le_bytes());
        }
        // call lua_setfield
        {
            let end = func_rva + func.len() as u64 + 5;
            func.push(0xe8);
            func.extend_from_slice(&((SETFIELD as i64 - end as i64) as i32).to_le_bytes());
        }
        func.extend_from_slice(&[0xc3]);
        image[0x4000..0x4000 + func.len()].copy_from_slice(&func);
        (image, func, func_rva, func_rva)
    }

    fn api() -> ApiRvas {
        ApiRvas {
            lua_getfield: GETFIELD,
            lua_pushcclosure: PUSHCCLOSURE,
            lua_setfield: SETFIELD,
        }
    }

    struct Flat<'a>(&'a [u8]);

    impl VaddrImage for Flat<'_> {
        fn bytes_at(&self, vaddr: u64, len: usize) -> Option<&[u8]> {
            let start = usize::try_from(vaddr).ok()?;
            self.0.get(start..start.checked_add(len)?)
        }
    }

    #[test]
    fn three_landmarks_pass_on_synthetic_body() {
        let (image, func, func_rva, _) = synthetic();
        let report = verify_register_debug_getsize(&func, func_rva, &Flat(&image), &api())
            .expect("all three landmarks");
        assert!(report.globals_index_offset < report.getfield_call_offset);
        assert!(report.pushcclosure_call_offset < report.setfield_call_offset);
    }

    #[test]
    fn missing_globals_index_is_rejected() {
        let (image, mut func, func_rva, _) = synthetic();
        // 把 -10002 改成 -10003。
        let pos = func
            .windows(5)
            .position(|w| w == [0xbe, 0xee, 0xd8, 0xff, 0xff])
            .expect("mov esi");
        func[pos + 1] = 0xed;
        let err = verify_register_debug_getsize(&func, func_rva, &Flat(&image), &api())
            .expect_err("landmark ② must fail");
        assert!(format!("{err}").contains("landmark ②"), "{err}");
    }

    #[test]
    fn missing_pushcclosure_order_is_rejected() {
        let (image, mut func, func_rva, _) = synthetic();
        // 交换 pushcclosure / setfield 两个 call 的 rel32 目标。
        let call_sites: Vec<usize> = func
            .iter()
            .enumerate()
            .filter(|(_, b)| **b == 0xe8)
            .map(|(i, _)| i)
            .collect();
        assert_eq!(call_sites.len(), 3);
        let (a, b) = (call_sites[1], call_sites[2]);
        let a_disp = func[a + 1..a + 5].to_vec();
        let b_disp = func[b + 1..b + 5].to_vec();
        func[a + 1..a + 5].copy_from_slice(&b_disp);
        func[b + 1..b + 5].copy_from_slice(&a_disp);
        let err = verify_register_debug_getsize(&func, func_rva, &Flat(&image), &api())
            .expect_err("landmark ③ must fail");
        assert!(format!("{err}").contains("landmark ③"), "{err}");
    }
}
