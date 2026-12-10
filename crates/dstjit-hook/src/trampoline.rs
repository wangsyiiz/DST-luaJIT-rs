//! trampoline：让"要调原生"的路径绕过我们自己的替换。
//!
//! 做法：
//! 1. 从 `target` 起用 iced-x86 解码，累加到 >= 5 字节，记录指令边界；
//! 2. 在目标 ±2GB 内申请可执行页，用 `BlockEncoder` 把被搬走的指令重定位到新 IP；
//! 3. 末尾追加 `FF 25 + addr64` 绝对跳回 `target + displaced_len`；
//! 4. 生成的 trampoline 直接可当原函数调用。

use iced_x86::{
    BlockEncoder, BlockEncoderOptions, Decoder, DecoderError, DecoderOptions, IcedError,
    Instruction, InstructionBlock, Mnemonic,
};

use crate::HookError;
use crate::relay;

/// 已生成的 trampoline；`Drop` 会释放可执行页。
pub struct Trampoline {
    pub entry: usize,
    pub displaced_len: usize,
    page: relay::ExecPage,
}

impl Trampoline {
    /// 交出所有权（防止 `Drop` 立即释放页）。
    pub fn into_parts(self) -> (usize, usize, usize, usize) {
        let this = std::mem::ManuallyDrop::new(self);
        (
            this.entry,
            this.displaced_len,
            this.page.base,
            this.page.len,
        )
    }
}

impl Drop for Trampoline {
    fn drop(&mut self) {
        relay::free_page(self.page);
    }
}

/// 只解码、不安装：返回 `(指令条数, 搬走字节数)`，供 golden 二进制干跑/报告用。
pub fn decode_len(target: usize) -> Result<(usize, usize), HookError> {
    decode(target).map(|d| (d.instructions.len(), d.displaced_len))
}

/// 生成 trampoline（可执行页在 `target` 附近，写完后为 RX）。
pub(crate) fn build(target: usize) -> Result<Trampoline, HookError> {
    let decoded = decode(target)?;
    let page = relay::alloc_exec_page_near(target)?;

    let encoded = match BlockEncoder::encode(
        64,
        InstructionBlock::new(&decoded.instructions, page.base as u64),
        BlockEncoderOptions::RETURN_RELOC_INFOS,
    ) {
        Ok(result) => result,
        Err(e) => {
            relay::free_page(page);
            return Err(map_encoder_error(e));
        }
    };

    // 非空 reloc_infos 表示 BlockEncoder 为了远分支追加了指针数据；这种分支
    // 已经超出 rel32，按契约直接拒绝，避免把数据区当成可执行指令。
    if !encoded.reloc_infos.is_empty() {
        relay::free_page(page);
        return Err(HookError::RelocateOutOfRange);
    }

    let mut code = encoded.code_buffer;
    code.extend_from_slice(&relay::abs_jump_bytes(target + decoded.displaced_len));
    if code.len() > page.len {
        relay::free_page(page);
        return Err(HookError::Encode("trampoline 超出可执行页".into()));
    }
    if let Err(e) = relay::write_rx(page.base, &code) {
        relay::free_page(page);
        return Err(e);
    }

    Ok(Trampoline {
        entry: page.base,
        displaced_len: decoded.displaced_len,
        page,
    })
}

struct Decoded {
    instructions: Vec<Instruction>,
    displaced_len: usize,
}

fn decode(target: usize) -> Result<Decoded, HookError> {
    let mut instructions = Vec::new();
    let mut displaced_len = 0usize;

    while displaced_len < 5 {
        let addr = target
            .checked_add(displaced_len)
            .ok_or(HookError::ShortFunction)?;
        // 只读当前页内最多 15 字节，避免跨页读到未映射内存。
        let avail = 15.min(4096 - (addr & 0xFFF));
        let bytes = unsafe { std::slice::from_raw_parts(addr as *const u8, avail) };
        let mut decoder = Decoder::with_ip(64, bytes, addr as u64, DecoderOptions::NONE);
        if !decoder.can_decode() {
            return Err(HookError::ShortFunction);
        }
        let instruction = decoder.decode();
        if decoder.last_error() != DecoderError::None || instruction.is_invalid() {
            return Err(HookError::ShortFunction);
        }

        let len = instruction.len();
        if len == 0 {
            return Err(HookError::ShortFunction);
        }
        let terminates = matches!(
            instruction.mnemonic(),
            Mnemonic::Ret | Mnemonic::Retf | Mnemonic::Iret | Mnemonic::Jmp
        );

        displaced_len = displaced_len
            .checked_add(len)
            .ok_or(HookError::ShortFunction)?;
        instructions.push(instruction);

        if displaced_len < 5 && terminates {
            return Err(HookError::ShortFunction);
        }
    }

    Ok(Decoded {
        instructions,
        displaced_len,
    })
}

fn map_encoder_error(e: IcedError) -> HookError {
    let msg = e.to_string();
    let lower = msg.to_ascii_lowercase();
    if lower.contains("too far") || lower.contains("out of range") || lower.contains("too big") {
        HookError::RelocateOutOfRange
    } else {
        HookError::Encode(msg)
    }
}
