//! 共享类型、配置键与错误。设计见 `docs/01-architecture.md`、`docs/04-rust-port.md`。
pub mod config;
pub mod error;

pub use config::{GameLuaType, keys};
pub use error::{Error, Result};
