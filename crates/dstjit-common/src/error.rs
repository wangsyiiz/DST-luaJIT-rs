//! 统一错误类型。注入器内所有失败都要可归因（`docs/03-injection.md` §6 失败路径）。

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("模块未找到: {0}")]
    ModuleNotFound(String),
    #[error("符号未找到: {0}")]
    SymbolNotFound(String),
    #[error("签名解析失败: {0}")]
    Signature(String),
    #[error("hook 安装失败: {0}")]
    Hook(String),
    #[error("VM 初始化失败: {0}")]
    Vm(String),
    #[error("配置错误: {0}")]
    Config(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, Error>;
