//! Encrypted-mod detection + LuaJIT PROTO_NOJIT policy.
//!
//! Mirrors the reference policy (DontStarveLuaJIT2 `Mod/plugins/jit_tailcall.lua`):
//! scan a mod's `modmain.lua` first and `modworldgenmain.lua` second; the first
//! 64 lines are inspected. A line longer than 1024 bytes or containing bytes
//! outside printable ASCII / valid UTF-8 marks the mod as encrypted. A mod that
//! declares `modinfo.luajit_compatible` is exempt.
//!
//! The detector is consumed by the `kleiloadlua` hook: every chunk loaded from
//! an encrypted mod gets `luaJIT_setmode(..., LUAJIT_MODE_OFF |
//! LUAJIT_MODE_ALLFUNC)` so the obfuscated loader runs interpreted.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Number of leading lines inspected, matching the reference heuristic.
pub const INSPECT_LINES: usize = 64;
/// A line longer than this (bytes) marks the mod as encrypted.
pub const LINE_LEN_LIMIT: usize = 1024;

/// `../mods/<name>/...` (or Windows separators) → `(name, "../mods/<name>/")`.
pub fn mod_parts(filename: &str) -> Option<(String, String)> {
    let s = filename.strip_prefix('@').unwrap_or(filename);
    let (prefix, rest) = if let Some(rest) = s.strip_prefix("../mods/") {
        ("../mods/", rest)
    } else if let Some(rest) = s.strip_prefix("..\\mods\\") {
        ("..\\mods\\", rest)
    } else {
        return None;
    };
    let end = rest.find(['/', '\\'])?;
    let name = &rest[..end];
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    let root = format!("{prefix}{name}/");
    Some((name.to_string(), root))
}

/// Mod folder name from a DST file path, if any.
pub fn modname_from_filename(filename: &str) -> Option<String> {
    mod_parts(filename).map(|(name, _)| name)
}

/// True when a line contains no control bytes (other than tab/LF/CR/ESC) and
/// every non-ASCII byte belongs to a well-formed UTF-8 sequence.
///
/// This intentionally mirrors the reference's `all_invisible_chars_are_utf8`
/// check (which validates the byte-shape, not overlong/surrogate rules).
pub fn line_is_visible_utf8(bytes: &[u8]) -> bool {
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if (32..=126).contains(&b) {
            i += 1;
        } else if b <= 127 {
            if !(b == 9 || b == 10 || b == 13 || b == 27) {
                return false;
            }
            i += 1;
        } else if (194..=223).contains(&b) {
            if i + 1 >= bytes.len() || !(128..=191).contains(&bytes[i + 1]) {
                return false;
            }
            i += 2;
        } else if (224..=239).contains(&b) {
            if i + 2 >= bytes.len()
                || !(128..=191).contains(&bytes[i + 1])
                || !(128..=191).contains(&bytes[i + 2])
            {
                return false;
            }
            i += 3;
        } else if (240..=244).contains(&b) {
            if i + 3 >= bytes.len()
                || !(128..=191).contains(&bytes[i + 1])
                || !(128..=191).contains(&bytes[i + 2])
                || !(128..=191).contains(&bytes[i + 3])
            {
                return false;
            }
            i += 4;
        } else {
            return false;
        }
    }
    true
}

/// Heuristic applied to a mod Lua source: first 64 lines, long line or
/// non-UTF-8/control bytes ⇒ encrypted.
pub fn content_is_encrypted(bytes: &[u8]) -> bool {
    for (idx, line) in bytes.split(|&b| b == b'\n').enumerate() {
        if idx >= INSPECT_LINES {
            break;
        }
        if line.len() > LINE_LEN_LIMIT {
            return true;
        }
        if !line_is_visible_utf8(line) {
            return true;
        }
    }
    false
}

/// Conservative check for `luajit_compatible = true` / `= { ... }` in
/// `modinfo.lua`. Lines starting with `--` are ignored; only the first
/// assignment after the token is inspected.
pub fn modinfo_declares_compat(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("--") {
            continue;
        }
        let mut search = trimmed;
        while let Some(pos) = search.find("luajit_compatible") {
            let after = &search[pos + "luajit_compatible".len()..];
            let after = after.trim_start();
            if let Some(after_eq) = after.strip_prefix('=') {
                let value = after_eq.trim_start();
                if value.starts_with("true")
                    && !value
                        .as_bytes()
                        .get(4)
                        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
                {
                    return true;
                }
                if value.starts_with('{') {
                    return true;
                }
            }
            search = &search[pos + 1..];
        }
    }
    false
}

/// Classify a mod directory on disk.
///
/// Order matches the reference: `modinfo.luajit_compatible` exempts the mod;
/// then `modmain.lua` is tested; only if that one is not encrypted is
/// `modworldgenmain.lua` tested.
pub fn classify_mod_root(root: &Path) -> bool {
    if let Ok(info) = std::fs::read(root.join("modinfo.lua"))
        && modinfo_declares_compat(&info)
    {
        return false;
    }
    if let Ok(bytes) = std::fs::read(root.join("modmain.lua"))
        && content_is_encrypted(&bytes)
    {
        return true;
    }
    if let Ok(bytes) = std::fs::read(root.join("modworldgenmain.lua"))
        && content_is_encrypted(&bytes)
    {
        return true;
    }
    false
}

/// Per-process cache of mod encryption decisions keyed by mod folder name.
#[derive(Default)]
pub struct EncryptedMods {
    cache: Mutex<HashMap<String, bool>>,
    /// Test/override base; `None` resolves `../mods/...` relative to cwd.
    base: Option<PathBuf>,
}

impl EncryptedMods {
    pub fn new() -> Self {
        Self {
            cache: Mutex::new(HashMap::new()),
            base: None,
        }
    }

    /// Resolve `../mods/<name>/...` relative to `base` (tests).
    pub fn with_base(base: PathBuf) -> Self {
        Self {
            cache: Mutex::new(HashMap::new()),
            base: Some(base),
        }
    }

    /// Classify the mod owning `filename`; caches the result by mod name.
    pub fn is_encrypted_filename(&self, filename: &str) -> bool {
        let Some((name, root)) = mod_parts(filename) else {
            return false;
        };
        if let Some(&known) = self
            .cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&name)
        {
            return known;
        }
        let encrypted = self.classify(&name, &root);
        self.cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(name, encrypted);
        encrypted
    }

    fn classify(&self, modname: &str, logical_root: &str) -> bool {
        let resolve = |root: &str| match &self.base {
            Some(base) => base.join(root),
            None => PathBuf::from(root),
        };
        let direct = resolve(logical_root);
        if direct.is_dir() {
            return classify_mod_root(&direct);
        }
        // DST 的文件系统把 workshop-<id> 解析到实际目录（常见是去掉
        // `workshop-` 前缀的 `<id>`，例如 ../mods/1991746508）。Rust 侧直接
        // 读盘时必须做同样的回退。
        if let Some(numeric) = modname.strip_prefix("workshop-") {
            let alt_root = logical_root.replacen(modname, numeric, 1);
            let alt = resolve(&alt_root);
            if alt.is_dir() {
                return classify_mod_root(&alt);
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::PathBuf;

    fn temp_root(tag: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "dstjit-modguard-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn parses_mod_parts() {
        assert_eq!(
            mod_parts("../mods/workshop-1991746508/modmain.lua"),
            Some((
                "workshop-1991746508".into(),
                "../mods/workshop-1991746508/".into()
            ))
        );
        assert_eq!(modname_from_filename("@../mods/a/b/c.lua"), Some("a".into()));
        assert_eq!(modname_from_filename("../scripts/mods.lua"), None);
        assert_eq!(modname_from_filename("../mods/../evil/x.lua"), None);
        assert_eq!(modname_from_filename("mods/a/x.lua"), None);
    }

    #[test]
    fn long_line_marks_encrypted() {
        let mut src = String::from("local x = 1\n");
        src.push_str(&"a".repeat(1025));
        assert!(content_is_encrypted(src.as_bytes()));
        let ok = format!("local x = 1 -- {}\n", "a".repeat(1000));
        assert!(!content_is_encrypted(ok.as_bytes()));
    }

    #[test]
    fn invalid_utf8_marks_encrypted_but_chinese_does_not() {
        assert!(content_is_encrypted(b"local a = '\xff\xfe'\n"));
        assert!(content_is_encrypted(b"local a = '\x01\x02'\n"));
        assert!(!content_is_encrypted("-- 中文注释\nlocal a = '神话书说'\n".as_bytes()));
    }

    #[test]
    fn only_first_64_lines_are_inspected() {
        let mut src = String::new();
        for _ in 0..64 {
            src.push_str("local x = 1\n");
        }
        src.push_str(&"z".repeat(2048));
        assert!(!content_is_encrypted(src.as_bytes()));
    }

    #[test]
    fn compat_declaration_exempts() {
        assert!(modinfo_declares_compat(b"name = 'x'\nluajit_compatible = true\n"));
        assert!(modinfo_declares_compat(b"luajit_compatible = { ffi = true }\n"));
        assert!(!modinfo_declares_compat(b"luajit_compatible = false\n"));
        assert!(!modinfo_declares_compat(b"-- luajit_compatible = true\n"));
    }

    #[test]
    fn classifies_mod_root_and_caches() {
        let root = temp_root("root");
        std::fs::File::create(root.join("modmain.lua"))
            .unwrap()
            .write_all(b"local x = 1\n")
            .unwrap();
        let big = "b".repeat(2048);
        std::fs::File::create(root.join("modworldgenmain.lua"))
            .unwrap()
            .write_all(big.as_bytes())
            .unwrap();
        assert!(classify_mod_root(&root));

        // Compat declaration exempts an otherwise encrypted mod.
        std::fs::File::create(root.join("modinfo.lua"))
            .unwrap()
            .write_all(b"luajit_compatible = true\n")
            .unwrap();
        assert!(!classify_mod_root(&root));

        // Exercise the `../mods/<name>/...` path mapping with a base directory.
        let top = temp_root("top");
        let base = top.join("data");
        std::fs::create_dir_all(&base).unwrap();
        let mods_dir = top.join("mods");
        let mod_root = mods_dir.join("workshop-test-enc");
        std::fs::create_dir_all(&mod_root).unwrap();
        std::fs::File::create(mod_root.join("modmain.lua"))
            .unwrap()
            .write_all("local x = 1\n".as_bytes())
            .unwrap();
        let big = "c".repeat(2048);
        std::fs::File::create(mod_root.join("modworldgenmain.lua"))
            .unwrap()
            .write_all(big.as_bytes())
            .unwrap();
        let mods = EncryptedMods::with_base(base.clone());
        assert!(mods.is_encrypted_filename("../mods/workshop-test-enc/modmain.lua"));
        assert!(mods.is_encrypted_filename("../mods/workshop-test-enc/modworldgenmain.lua"));
        assert!(!mods.is_encrypted_filename("../mods/other/modmain.lua"));

        // DST maps workshop-<id> → <id> in its VFS; the detector must follow.
        let ws_root = mods_dir.join("1991746508");
        std::fs::create_dir_all(&ws_root).unwrap();
        std::fs::write(ws_root.join("modmain.lua"), "x".repeat(4096)).unwrap();
        assert!(mods.is_encrypted_filename("../mods/workshop-1991746508/modmain.lua"));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&top);
    }
}
