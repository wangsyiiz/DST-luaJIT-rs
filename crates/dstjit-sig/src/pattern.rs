//! 通配模式：`48 8b 05 ?? ?? ?? ?? e9`。纯 Rust 实现，不依赖反汇编器。
//!
//! TODO(签名自产)：只用裸字节做主键在 Klei 更新后极脆弱；下一步要加"函数指纹"
//! （prologue + 调用图邻接 + FDE 边界），见 `docs/04-rust-port.md` 风险 #1。

use dstjit_common::{Error, SignatureError};

#[derive(Debug, Clone)]
pub struct Pattern {
    bytes: Vec<Option<u8>>,
}

impl Pattern {
    pub fn parse(text: &str) -> Result<Self, Error> {
        let mut bytes = Vec::new();
        for tok in text.split_whitespace() {
            if tok == "?" || tok == "??" {
                bytes.push(None);
            } else {
                let v = u8::from_str_radix(tok, 16).map_err(|e| {
                    Error::Signature(SignatureError::PatternMismatch(format!(
                        "非法字节 {tok}: {e}"
                    )))
                })?;
                bytes.push(Some(v));
            }
        }
        if bytes.is_empty() {
            return Err(Error::Signature(SignatureError::PatternMismatch(
                "空模式".into(),
            )));
        }
        Ok(Self { bytes })
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// 在 `hay` 中找全部匹配位置（允许重叠）。
    pub fn find_all(&self, hay: &[u8]) -> Vec<usize> {
        if self.len() > hay.len() {
            return Vec::new();
        }
        (0..=hay.len() - self.len())
            .filter(|&off| {
                self.bytes
                    .iter()
                    .zip(&hay[off..off + self.len()])
                    .all(|(pat, b)| pat.is_none_or(|p| p == *b))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_with_wildcards() {
        let p = Pattern::parse("48 8b ?? 05").unwrap();
        let hay = [0x90, 0x48, 0x8b, 0x7f, 0x05, 0x00];
        assert_eq!(p.find_all(&hay), vec![1]);
    }

    #[test]
    fn rejects_bad_hex() {
        assert!(Pattern::parse("zz").is_err());
    }
}
