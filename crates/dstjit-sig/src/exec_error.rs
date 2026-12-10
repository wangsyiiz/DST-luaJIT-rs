//! `core.vm.execution_error`：从引擎的 `lua_setexecutionerror` 等价 helper
//! 里解码出两个 64 位存储槽（flag + 0x1000 字节消息块）。
//!
//! 与 `hotfixes` 共用 pattern/FDE 机制，但这里**不装钩**：helper 是只读
//! 的契约，我们只需要它引用的两个数据地址。解码规则与上游
//! `decode_execution_error_storage` 一致（fail-closed）：
//!
//! - 必须看到 `cmp [rip+flag], 0`；
//! - 必须看到 `mov [rip+flag], reg`，且 `reg` 的来源可回溯到 `lea` 目标；
//! - 必须看到 `0x1000` 立即数；
//! - flag 与 buffer 不能相同。

use std::path::Path;

use goblin::elf::Elf;
use iced_x86::{Decoder, DecoderOptions, Mnemonic, OpKind, Register};

use dstjit_common::Error;

use crate::db::{How, SignatureDb};
use crate::fde::FuncRanges;
use crate::hotfix::{
    file_offset_to_vaddr, parse_rva, signature_err, text_file_range, vaddr_to_file_offset,
};
use crate::pattern::Pattern;

/// 本任务实现的槽签名名。
pub const EXECUTION_ERROR: &str = "core.vm.execution_error";
/// 引擎消息块大小（上游 `LUA_EXECERROR_MESSAGE_SIZE`）。
pub const EXEC_ERROR_MESSAGE_SIZE: u64 = 0x1000;

/// 从 helper 函数体解出的两个 RVA。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecutionErrorStorage {
    /// 引擎 flag 槽 RVA（`const char*` 变量）。
    pub flag: u64,
    /// 引擎 0x1000 字节消息块 RVA。
    pub buffer: u64,
}

/// 运行期定位结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocatedExecutionError {
    pub stored_rva: u64,
    pub helper_rva: u64,
    pub site: u64,
    pub storage: ExecutionErrorStorage,
}

/// 按签名库的 `engine_slots["core.vm.execution_error"]` 定位并解码。
///
/// 未配置该条目返回 `Ok(None)`；配置了但 pattern/FDE/解码失败返回 Err，
/// 宿主据此打 warn 并保持写穿关闭（不猜地址）。
pub fn locate_execution_error(
    db: &SignatureDb,
    base: u64,
    exe: &Path,
) -> Result<Option<LocatedExecutionError>, Error> {
    let Some(slot) = db.engine_slot(EXECUTION_ERROR) else {
        return Ok(None);
    };
    if slot.how == How::Internal {
        return Ok(None);
    }
    let bytes = std::fs::read(exe)?;
    let elf = Elf::parse(&bytes)
        .map_err(|e| Error::Elf(format!("不是有效的 ELF 文件 {}: {e}", exe.display())))?;
    let ranges = FuncRanges::parse_elf(exe)?;
    let (text_start, text_end) = text_file_range(&elf, &bytes)?;
    let pattern = Pattern::parse(&slot.pattern)?;
    let hits = pattern.find_all(&bytes[text_start..text_end]);
    if hits.is_empty() {
        return Err(signature_err(format!("{EXECUTION_ERROR}: pattern 未命中")));
    }
    if hits.len() > 1 {
        return Err(signature_err(format!(
            "{EXECUTION_ERROR}: pattern 命中 {} 处（要求唯一）",
            hits.len()
        )));
    }
    let pattern_file = text_start + hits[0];
    let pattern_vaddr = file_offset_to_vaddr(&elf, pattern_file as u64)
        .ok_or_else(|| signature_err(format!("{EXECUTION_ERROR}: pattern 不在 PT_LOAD 内")))?;
    let helper_rva = pattern_vaddr
        .checked_sub(slot.pattern_offset)
        .ok_or_else(|| signature_err(format!("{EXECUTION_ERROR}: pattern_offset 越界")))?;
    let (range_start, range_end) = ranges.range_of(helper_rva).ok_or_else(|| {
        signature_err(format!(
            "{EXECUTION_ERROR}: 0x{helper_rva:x} 不在 FDE 范围内"
        ))
    })?;
    if range_start != helper_rva {
        return Err(signature_err(format!(
            "{EXECUTION_ERROR}: 0x{helper_rva:x} 不是 FDE 函数入口"
        )));
    }
    let func_file = vaddr_to_file_offset(&elf, helper_rva)
        .ok_or_else(|| signature_err(format!("{EXECUTION_ERROR}: helper 不在 PT_LOAD 内")))?;
    let func_len = usize::try_from(range_end - range_start)
        .map_err(|_| signature_err(format!("{EXECUTION_ERROR}: 函数范围过大")))?;
    let func = bytes
        .get(func_file..func_file + func_len)
        .ok_or_else(|| signature_err(format!("{EXECUTION_ERROR}: 函数范围越过文件末尾")))?;
    let storage = decode_execution_error_storage(func, helper_rva)?;
    let site = base
        .checked_add(helper_rva)
        .ok_or_else(|| signature_err(format!("{EXECUTION_ERROR}: base+rva 溢出")))?;
    Ok(Some(LocatedExecutionError {
        stored_rva: parse_rva(&slot.rva)?,
        helper_rva,
        site,
        storage,
    }))
}

/// 解码 helper 函数体；失败返回 fail-closed 错误。
pub fn decode_execution_error_storage(
    func: &[u8],
    helper_rva: u64,
) -> Result<ExecutionErrorStorage, Error> {
    let mut flag = 0u64;
    let mut buffer = 0u64;
    let mut size_seen = false;
    let mut store_seen = false;
    let mut lea_sources: Vec<(Register, u64)> = Vec::with_capacity(8);

    let forget = |sources: &mut Vec<(Register, u64)>, reg: Register| {
        sources.retain(|(r, _)| *r != reg);
    };
    let lookup = |sources: &Vec<(Register, u64)>, reg: Register| -> u64 {
        sources
            .iter()
            .find_map(|(r, target)| (*r == reg).then_some(*target))
            .unwrap_or(0)
    };

    let mut decoder = Decoder::with_ip(64, func, helper_rva, DecoderOptions::NONE);
    while decoder.can_decode() {
        let instr = decoder.decode();
        if immediate_value(&instr, instr.op0_kind()) == Some(EXEC_ERROR_MESSAGE_SIZE)
            || immediate_value(&instr, instr.op1_kind()) == Some(EXEC_ERROR_MESSAGE_SIZE)
        {
            size_seen = true;
        }

        if instr.mnemonic() == Mnemonic::Lea
            && instr.op0_kind() == OpKind::Register
            && instr.is_ip_rel_memory_operand()
        {
            let reg = instr.op0_register();
            let target = instr.ip_rel_memory_address();
            forget(&mut lea_sources, reg);
            if target != 0 && lea_sources.len() < 8 {
                lea_sources.push((reg, target));
            }
            continue;
        }
        if instr.mnemonic() == Mnemonic::Mov
            && instr.op0_kind() == OpKind::Register
            && instr.op1_kind() == OpKind::Register
        {
            let dst = instr.op0_register();
            let src = instr.op1_register();
            let target = lookup(&lea_sources, src);
            forget(&mut lea_sources, dst);
            if target != 0 && lea_sources.len() < 8 {
                lea_sources.push((dst, target));
            }
            continue;
        }

        if flag == 0
            && instr.mnemonic() == Mnemonic::Cmp
            && instr.op0_kind() == OpKind::Memory
            && immediate_value(&instr, instr.op1_kind()) == Some(0)
            && instr.is_ip_rel_memory_operand()
        {
            flag = instr.ip_rel_memory_address();
            continue;
        }

        if flag != 0
            && instr.mnemonic() == Mnemonic::Mov
            && instr.op0_kind() == OpKind::Memory
            && instr.op1_kind() == OpKind::Register
            && instr.is_ip_rel_memory_operand()
            && instr.ip_rel_memory_address() == flag
        {
            let block = lookup(&lea_sources, instr.op1_register());
            if block != 0 {
                buffer = block;
                store_seen = true;
            }
        }
    }

    if !size_seen {
        return Err(signature_err(format!(
            "{EXECUTION_ERROR}: helper 未引用 0x1000 消息块大小"
        )));
    }
    if flag == 0 {
        return Err(signature_err(format!(
            "{EXECUTION_ERROR}: 未找到 cmp [flag], 0"
        )));
    }
    if !store_seen || buffer == 0 {
        return Err(signature_err(format!(
            "{EXECUTION_ERROR}: 未从 mov [flag], reg 回溯到 buffer"
        )));
    }
    if flag == buffer {
        return Err(signature_err(format!(
            "{EXECUTION_ERROR}: flag 与 buffer 相同，拒绝"
        )));
    }
    Ok(ExecutionErrorStorage { flag, buffer })
}

fn immediate_value(instr: &iced_x86::Instruction, kind: OpKind) -> Option<u64> {
    Some(match kind {
        OpKind::Immediate8 => u64::from(instr.immediate8()),
        OpKind::Immediate8to16 => instr.immediate8to16() as u64,
        OpKind::Immediate8to32 => instr.immediate8to32() as u64,
        OpKind::Immediate8to64 => instr.immediate8to64() as u64,
        OpKind::Immediate16 => u64::from(instr.immediate16()),
        OpKind::Immediate32 => u64::from(instr.immediate32()),
        OpKind::Immediate32to64 => instr.immediate32to64() as u64,
        OpKind::Immediate64 => instr.immediate64(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target_exe() -> Option<std::path::PathBuf> {
        let p = std::path::Path::new(
            "/home/jerry/source/dst-server/bin64/dontstarve_dedicated_server_nullrenderer_x64",
        );
        p.exists().then(|| p.to_path_buf())
    }

    #[test]
    fn golden_execution_error_decodes_engine_slots() {
        let Some(exe) = target_exe() else {
            eprintln!("skip: target exe missing");
            return;
        };
        let dbpath = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../artifacts/signatures_server.json");
        if !dbpath.exists() {
            eprintln!("skip: signatures missing");
            return;
        }
        let db = SignatureDb::load_frozen(&dbpath).expect("load frozen db");
        let located = locate_execution_error(&db, 0x40_0000, &exe)
            .expect("locate")
            .expect("engine_slots entry present");
        assert_eq!(located.helper_rva, 0x423b30);
        assert_eq!(located.storage.flag, 0x5e6ae0);
        assert_eq!(located.storage.buffer, 0x5e6b00);
    }

    #[test]
    fn decode_rejects_zero_immediate_and_missing_store() {
        // 只有 endbr64 + ret 的空函数体。
        let func = [0xf3, 0x0f, 0x1e, 0xfa, 0xc3];
        let err = decode_execution_error_storage(&func, 0x1000).unwrap_err();
        assert!(format!("{err}").contains("0x1000"), "{err}");
    }
}
