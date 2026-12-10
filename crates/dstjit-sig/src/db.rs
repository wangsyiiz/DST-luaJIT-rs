//! 签名库：`{ module, build_id, symbols: { name -> rva } }`，与上游 JSON 同构，
//! 便于对照 `Mod/signatures_server.json`（`docs/05-anchors.md`）。

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use dstjit_common::Error;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SymbolEntry {
    /// 相对模块基址的偏移（RVA）。
    pub rva: u64,
    /// 可选的模式，用于 rva 失效后的回退扫描。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SignatureDb {
    pub format: u32,
    /// "linux-x64"
    pub platform: String,
    /// "server" | "client"（我们只做 server）
    pub role: String,
    /// 游戏 build 标识（Steam buildid / 文件 sha256 前缀）
    pub build_id: String,
    pub module: String,
    pub symbols: BTreeMap<String, SymbolEntry>,
}

impl SignatureDb {
    pub fn load(path: &Path) -> Result<Self, Error> {
        let text = std::fs::read_to_string(path)?;
        let db: Self = serde_json::from_str(&text)
            .map_err(|e| Error::Signature(format!("{}: {e}", path.display())))?;
        Ok(db)
    }

    pub fn save(&self, path: &Path) -> Result<(), Error> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| Error::Signature(e.to_string()))?;
        std::fs::write(path, text)?;
        Ok(())
    }

    pub fn resolve(&self, base: u64, name: &str) -> Option<u64> {
        self.symbols.get(name).map(|e| base + e.rva)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_resolve() {
        let mut db = SignatureDb {
            format: 1,
            platform: "linux-x64".into(),
            role: "server".into(),
            build_id: "test".into(),
            module: "dontstarve_dedicated_server_nullrenderer_x64".into(),
            ..Default::default()
        };
        db.symbols.insert(
            "lua_newstate".into(),
            SymbolEntry { rva: 0x1234, pattern: None, note: None },
        );
        assert_eq!(db.resolve(0x400000, "lua_newstate"), Some(0x401234));
        let json = serde_json::to_string(&db).unwrap();
        let back: SignatureDb = serde_json::from_str(&json).unwrap();
        assert_eq!(back.symbols.len(), 1);
    }
}
