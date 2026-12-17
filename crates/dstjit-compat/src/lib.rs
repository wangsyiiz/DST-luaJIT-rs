//! 兼容层：让"换了 VM 也不炸 mod"。见 `docs/00-positioning.md` 承诺 B。
//!
//! 四块（按上线顺序）：
//! 1. `puc51_dump` —— `string.dump` 仍返回 PUC 5.1 字节码（加密 mod 的命门）
//! 2. `reader`    —— `load(reader)` 首调 EOF 时 reader 要再被调一次（PUC 行为）
//! 3. `authz`     —— `GLOBAL.jit/ffi/bit` 默认 scrub，声明 `luajit_compatible` 才发
//! 4. `io_hijack` —— 散文件/工坊目录/scripts.zip 的读路径
pub mod authz;
pub mod io_hijack;
pub mod io_redirect;
pub mod modguard;
pub mod puc51_dump;
pub mod reader;
