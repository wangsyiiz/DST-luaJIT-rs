//! 统一错误模型。注入器内所有失败都要可归因（`docs/03-injection.md` §6 失败路径），
//! 且要能被日志/报告共用，因此整体可 `serde` 序列化。
//!
//! 分类是**接缝契约**的一部分（见 `docs/08-seams.md`）：
//! 上层只依赖"错误属于哪一类"，不依赖具体实现 crate 的错误类型。

use serde::{Deserialize, Serialize};

/// 签名类失败：契约上只允许这三种归宿。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum SignatureError {
    /// 签名库里没有这个名字，或运行期解析不到。
    #[error("签名未找到: {0}")]
    NotFound(String),
    /// 同名候选多于一个，无法在不猜的情况下选定。
    #[error("签名歧义: {0}")]
    Ambiguous(String),
    /// 有候选，但 pattern/指纹校验失败。
    #[error("模式不匹配: {0}")]
    PatternMismatch(String),
    /// 尚未结构化的历史文本错误（过渡期兼容，新代码应归入上面的分类）。
    #[error("签名失败: {0}")]
    Other(String),
}

impl From<String> for SignatureError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl From<&str> for SignatureError {
    fn from(message: &str) -> Self {
        Self::Other(message.to_string())
    }
}

/// Hook 类失败：区分"补丁没写上"、"relay 分配/跳转失败"与"平台/目标不支持"。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum HookError {
    /// 入口字节写入/权限变更失败。
    #[error("hook 补丁失败: {0}")]
    Patch(String),
    /// 中继页分配或远跳失败。
    #[error("hook relay 失败: {0}")]
    Relay(String),
    /// 目标形态（短函数、对齐要求等）当前实现不支持。
    #[error("hook 不支持: {0}")]
    Unsupported(String),
}

/// 跨 crate 的统一错误。调用方按 variant 归因，不按字符串匹配。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "class", content = "detail", rename_all = "snake_case")]
pub enum Error {
    /// ELF 解析/导出枚举失败。
    #[error("ELF: {0}")]
    Elf(String),
    /// `.eh_frame` / FDE 解析失败。
    #[error("FDE: {0}")]
    Fde(String),
    /// 签名问题（找不到 / 歧义 / pattern 不匹配）。
    #[error("签名: {0}")]
    Signature(SignatureError),
    /// 钩安装/撤销问题。
    #[error("hook: {0}")]
    Hook(HookError),
    /// 配置键缺失、非法值或级联失败。
    #[error("配置: {0}")]
    Config(String),
    /// I/O 失败（保留 message，确保可序列化）。
    #[error("io: {0}")]
    Io(String),
    /// 当前阶段有意不实现的能力（stub 用 `todo:` 前缀）。
    #[error("未支持: {0}")]
    Unsupported(String),
    /// 过渡期保留的兜底分类；新代码不要新增 `Other`，应归入上面的分类。
    #[error("其他: {0}")]
    Other(String),
}

impl Error {
    /// 给 stub 用：统一表达"尚未实现"，绝不 panic。
    pub fn todo(what: &str) -> Self {
        Self::Unsupported(format!("todo: {what}"))
    }

    /// 签名错误便捷构造：结构化错误或历史文本都可直接传入。
    pub fn sig(e: impl Into<SignatureError>) -> Self {
        Self::Signature(e.into())
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_serde_roundtrip() {
        let cases = [
            Error::Elf("bad ehdr".into()),
            Error::Fde("cie".into()),
            Error::Signature(SignatureError::NotFound("lua_newstate".into())),
            Error::Signature(SignatureError::Ambiguous("lua_pcall".into())),
            Error::Signature(SignatureError::PatternMismatch("luaL_openlibs".into())),
            Error::Hook(HookError::Patch("mprotect".into())),
            Error::Hook(HookError::Relay("±2GB".into())),
            Error::Hook(HookError::Unsupported("short prologue".into())),
            Error::Config("LuaVmType".into()),
            Error::Io("enoent".into()),
            Error::Unsupported("todo: seam".into()),
            Error::Other("legacy".into()),
        ];
        for e in cases {
            let json = serde_json::to_string(&e).expect("serialize error");
            let back: Error = serde_json::from_str(&json).expect("deserialize error");
            assert_eq!(back, e, "roundtrip mismatch: {json}");
        }
    }
}
