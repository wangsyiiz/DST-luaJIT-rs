//! Valve ACF/KeyValues 文本解析与 `appworkshop_322330.acf` 读写。
//!
//! 只覆盖本项目需要的子集：带引号/裸键值、嵌套对象、`//` 与 `/* */` 注释。

use std::fs;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AcfValue {
    String(String),
    Object(Vec<(String, AcfValue)>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkshopItem {
    pub manifest: Option<String>,
    pub timeupdated: Option<u64>,
}

impl AcfValue {
    pub fn get(&self, key: &str) -> Option<&AcfValue> {
        let AcfValue::Object(entries) = self else {
            return None;
        };
        entries
            .iter()
            .find(|(entry_key, _)| entry_key == key)
            .map(|(_, value)| value)
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            AcfValue::String(value) => Some(value),
            AcfValue::Object(_) => None,
        }
    }

    pub fn as_object(&self) -> Option<&[(String, AcfValue)]> {
        match self {
            AcfValue::Object(entries) => Some(entries),
            AcfValue::String(_) => None,
        }
    }
}

pub fn parse(text: &str) -> Result<AcfValue, String> {
    let mut parser = Parser::new(text);
    let entries = parser.parse_pairs(false)?;
    Ok(AcfValue::Object(entries))
}

pub fn serialize(value: &AcfValue) -> String {
    let mut out = String::new();
    if let AcfValue::Object(entries) = value {
        for (key, value) in entries {
            write_entry(&mut out, 0, key, value);
        }
    }
    out
}

fn write_entry(out: &mut String, depth: usize, key: &str, value: &AcfValue) {
    let pad = "\t".repeat(depth);
    match value {
        AcfValue::String(text) => {
            out.push_str(&format!("{pad}\"{}\"\t\t\"{}\"\n", escape(key), escape(text)));
        }
        AcfValue::Object(entries) => {
            out.push_str(&format!("{pad}\"{}\"\n{pad}{{\n", escape(key)));
            for (entry_key, entry_value) in entries {
                write_entry(out, depth + 1, entry_key, entry_value);
            }
            out.push_str(&format!("{pad}}}\n"));
        }
    }
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        let bytes = text.as_bytes();
        let pos = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
            3
        } else {
            0
        };
        Self { bytes, pos }
    }

    fn skip_ws(&mut self) -> Result<(), String> {
        loop {
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            }
            if self.bytes.get(self.pos..self.pos + 2) == Some(b"//") {
                self.pos += 2;
                while self.pos < self.bytes.len() && self.bytes[self.pos] != b'\n' {
                    self.pos += 1;
                }
                continue;
            }
            if self.bytes.get(self.pos..self.pos + 2) == Some(b"/*") {
                self.pos += 2;
                let Some(offset) = self.bytes[self.pos..]
                    .windows(2)
                    .position(|window| window == b"*/")
                else {
                    return Err("块注释未闭合".to_string());
                };
                self.pos += offset + 2;
                continue;
            }
            break;
        }
        Ok(())
    }

    fn parse_pairs(&mut self, inside_object: bool) -> Result<Vec<(String, AcfValue)>, String> {
        let mut entries = Vec::new();
        loop {
            self.skip_ws()?;
            match self.bytes.get(self.pos).copied() {
                None => {
                    if inside_object {
                        return Err("对象缺少结尾 }".to_string());
                    }
                    break;
                }
                Some(b'}') => {
                    if inside_object {
                        self.pos += 1;
                        break;
                    }
                    return Err(format!("位置 {} 出现多余的 }}", self.pos));
                }
                _ => {}
            }
            let key = self.parse_token()?;
            self.skip_ws()?;
            let value = match self.bytes.get(self.pos).copied() {
                Some(b'{') => {
                    self.pos += 1;
                    AcfValue::Object(self.parse_pairs(true)?)
                }
                Some(_) => AcfValue::String(self.parse_token()?),
                None => return Err(format!("键 {key} 缺少值")),
            };
            entries.push((key, value));
        }
        Ok(entries)
    }

    fn parse_token(&mut self) -> Result<String, String> {
        self.skip_ws()?;
        if self.bytes.get(self.pos) == Some(&b'"') {
            self.pos += 1;
            let mut out = Vec::new();
            while self.pos < self.bytes.len() {
                let byte = self.bytes[self.pos];
                self.pos += 1;
                if byte == b'"' {
                    return Ok(String::from_utf8_lossy(&out).into_owned());
                }
                if byte == b'\\' {
                    let Some(next) = self.bytes.get(self.pos).copied() else {
                        return Err("字符串转义未结束".to_string());
                    };
                    self.pos += 1;
                    match next {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'\\' => out.push(b'\\'),
                        b'"' => out.push(b'"'),
                        other => out.push(other),
                    }
                } else {
                    out.push(byte);
                }
            }
            return Err("字符串缺少结尾引号".to_string());
        }
        let start = self.pos;
        while self.pos < self.bytes.len() {
            let byte = self.bytes[self.pos];
            if byte.is_ascii_whitespace() || matches!(byte, b'{' | b'}' | b'"') {
                break;
            }
            self.pos += 1;
        }
        if self.pos == start {
            return Err(format!("位置 {} 缺少键/值", self.pos));
        }
        Ok(String::from_utf8_lossy(&self.bytes[start..self.pos]).into_owned())
    }
}

pub fn read_workshop_items(path: &Path) -> Result<Vec<(String, WorkshopItem)>, String> {
    let text =
        fs::read_to_string(path).map_err(|error| format!("读取 {} 失败: {error}", path.display()))?;
    let doc = parse(&text).map_err(|error| format!("解析 {} 失败: {error}", path.display()))?;
    Ok(workshop_items_from_doc(&doc))
}

pub fn workshop_items_from_doc(doc: &AcfValue) -> Vec<(String, WorkshopItem)> {
    let installed = doc
        .get("AppWorkshop")
        .and_then(|value| value.get("WorkshopItemsInstalled"))
        .or_else(|| doc.get("WorkshopItemsInstalled"));
    let Some(AcfValue::Object(entries)) = installed else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for (id, value) in entries {
        let Some(object) = value.as_object() else {
            continue;
        };
        let field = |key: &str| {
            object
                .iter()
                .find(|(entry_key, _)| entry_key == key)
                .and_then(|(_, field)| field.as_str())
        };
        let manifest = field("manifest")
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let timeupdated = field("timeupdated").and_then(|value| value.trim().parse::<u64>().ok());
        items.push((
            id.clone(),
            WorkshopItem {
                manifest,
                timeupdated,
            },
        ));
    }
    items
}

pub fn has_workshop_item(path: &Path, id: &str) -> bool {
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(doc) = parse(&text) else {
        return false;
    };
    extract_workshop_item(&doc, id).is_some()
}

fn extract_workshop_item(doc: &AcfValue, id: &str) -> Option<AcfValue> {
    let app = doc.get("AppWorkshop").unwrap_or(doc);
    let installed = app.get("WorkshopItemsInstalled")?;
    let AcfValue::Object(entries) = installed else {
        return None;
    };
    entries
        .iter()
        .find(|(entry_key, _)| entry_key == id)
        .map(|(_, value)| value.clone())
}

fn default_workshop_doc() -> AcfValue {
    AcfValue::Object(vec![(
        "AppWorkshop".to_string(),
        AcfValue::Object(vec![(
            "appid".to_string(),
            AcfValue::String("322330".to_string()),
        )]),
    )])
}

fn upsert_workshop_item(doc: &mut AcfValue, id: &str, item: &AcfValue) -> Result<(), String> {
    let AcfValue::Object(root) = doc else {
        return Err("ACF 顶层不是对象".to_string());
    };
    let app_index = match root.iter().position(|(key, _)| key == "AppWorkshop") {
        Some(index) => index,
        None => {
            root.push((
                "AppWorkshop".to_string(),
                AcfValue::Object(vec![(
                    "appid".to_string(),
                    AcfValue::String("322330".to_string()),
                )]),
            ));
            root.len() - 1
        }
    };
    let AcfValue::Object(app) = &mut root[app_index].1 else {
        return Err("AppWorkshop 不是对象".to_string());
    };
    let installed_index = match app
        .iter()
        .position(|(key, _)| key == "WorkshopItemsInstalled")
    {
        Some(index) => index,
        None => {
            app.push((
                "WorkshopItemsInstalled".to_string(),
                AcfValue::Object(Vec::new()),
            ));
            app.len() - 1
        }
    };
    let AcfValue::Object(installed) = &mut app[installed_index].1 else {
        return Err("WorkshopItemsInstalled 不是对象".to_string());
    };
    if let Some(existing) = installed
        .iter_mut()
        .find(|(entry_key, _)| entry_key == id)
    {
        existing.1 = item.clone();
    } else {
        installed.push((id.to_string(), item.clone()));
    }
    Ok(())
}

/// 从 `source` 取 `WorkshopItemsInstalled.<id>` 合并进 `dest`；返回是否找到了该 id。
pub fn merge_workshop_item(source: &Path, dest: &Path, id: &str) -> Result<bool, String> {
    let source_text = fs::read_to_string(source)
        .map_err(|error| format!("读取 {} 失败: {error}", source.display()))?;
    let source_doc =
        parse(&source_text).map_err(|error| format!("解析 {} 失败: {error}", source.display()))?;
    let Some(item) = extract_workshop_item(&source_doc, id) else {
        return Ok(false);
    };
    let mut dest_doc = if dest.is_file() {
        let text = fs::read_to_string(dest)
            .map_err(|error| format!("读取 {} 失败: {error}", dest.display()))?;
        parse(&text).map_err(|error| format!("解析 {} 失败: {error}", dest.display()))?
    } else {
        default_workshop_doc()
    };
    upsert_workshop_item(&mut dest_doc, id, &item)?;
    write_atomic(dest, serialize(&dest_doc).as_bytes())
        .map_err(|error| format!("写入 {} 失败: {error}", dest.display()))?;
    Ok(true)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("路径没有父目录"))?;
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".{}.tmp.{}",
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "acf".to_string()),
        std::process::id()
    ));
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = r#"
"AppWorkshop"
{
	"appid"		"322330"
	"SizeOnDisk"		"111014789"
	"WorkshopItemsInstalled"
	{
		"379114180"
		{
			"size"		"269893"
			"timeupdated"		"1421877817"
			"manifest"		"-1"
			"ugchandle"		"54375840184674892"
		}
		"1392778117"
		{
			// 注释应被忽略
			"size"		"110744896"
			"timeupdated"		"1797160122"
			"manifest"		"1602121159723571898"
		}
	}
	"WorkshopItemDetails"
	{
		"1392778117"
		{
			"manifest"		"999"
		}
	}
}
"#;

    #[test]
    fn parses_workshop_items_installed() {
        let doc = parse(FIXTURE).expect("parse acf");
        let items = workshop_items_from_doc(&doc);
        assert_eq!(items.len(), 2);
        let legacy = &items[0];
        assert_eq!(legacy.0, "379114180");
        assert_eq!(legacy.1.manifest.as_deref(), Some("-1"));
        assert_eq!(legacy.1.timeupdated, Some(1421877817));
        let modern = &items[1];
        assert_eq!(modern.0, "1392778117");
        assert_eq!(
            modern.1.manifest.as_deref(),
            Some("1602121159723571898")
        );
        assert_eq!(modern.1.timeupdated, Some(1797160122));
    }

    #[test]
    fn serialize_roundtrips() {
        let doc = parse(FIXTURE).expect("parse acf");
        let text = serialize(&doc);
        let reparsed = parse(&text).expect("reparse");
        assert_eq!(doc, reparsed);
    }

    #[test]
    fn merge_creates_and_updates_entries() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "dstjit-acf-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        let source = root.join("source.acf");
        let dest = root.join("dest.acf");
        fs::write(
            &source,
            "\"AppWorkshop\"\n{\n\t\"WorkshopItemsInstalled\"\n\t{\n\t\t\"42\"\n\t\t{\n\t\t\t\"manifest\"\t\t\"111\"\n\t\t\t\"timeupdated\"\t\t\"100\"\n\t\t}\n\t}\n}\n",
        )
        .unwrap();

        assert!(merge_workshop_item(&source, &dest, "42").unwrap());
        let items = read_workshop_items(&dest).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].0, "42");
        assert_eq!(items[0].1.manifest.as_deref(), Some("111"));

        fs::write(
            &source,
            "\"AppWorkshop\"\n{\n\t\"WorkshopItemsInstalled\"\n\t{\n\t\t\"42\"\n\t\t{\n\t\t\t\"manifest\"\t\t\"222\"\n\t\t\t\"timeupdated\"\t\t\"200\"\n\t\t}\n\t}\n}\n",
        )
        .unwrap();
        assert!(merge_workshop_item(&source, &dest, "42").unwrap());
        let items = read_workshop_items(&dest).unwrap();
        assert_eq!(items[0].1.manifest.as_deref(), Some("222"));
        assert_eq!(items[0].1.timeupdated, Some(200));
        assert!(!merge_workshop_item(&source, &dest, "999").unwrap());
        let _ = fs::remove_dir_all(&root);
    }
}
