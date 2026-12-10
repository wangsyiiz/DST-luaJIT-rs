//! 共享类型、配置键与错误。设计见 `docs/01-architecture.md`、`docs/04-rust-port.md`。
//! 接缝契约见 `docs/08-seams.md`。
pub mod config;
pub mod error;

pub use config::{BuildId, Config, FailSafePolicy, GameLuaType, LogLevel, LuaVmType, keys};
pub use error::{Error, HookError, Result, SignatureError};
