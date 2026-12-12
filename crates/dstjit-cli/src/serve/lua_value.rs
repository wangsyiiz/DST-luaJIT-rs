//! 受限 Lua 字面量表解析器。
//!
//! 只接受 table / string / number / boolean / nil 与数组；遇到函数、变量引用、
//! 运算式等一律报错。用于解析 `modinfo.lua` 的 `configuration_options` 与
//! `modoverrides.lua` 里的配置值，不执行 Lua。

use std::fmt;

use serde_json::{Map, Number, Value};

#[derive(Debug, Clone, PartialEq)]
pub enum LuaValue {
    Nil,
    Bool(bool),
    Number(f64),
    String(String),
    Table(LuaTable),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct LuaTable {
    pub entries: Vec<LuaEntry>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LuaEntry {
    /// `None` 表示数组元素。
    pub key: Option<LuaKey>,
    pub value: LuaValue,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LuaKey {
    Name(String),
    Value(LuaValue),
}

impl LuaTable {
    pub fn get(&self, key: &str) -> Option<&LuaValue> {
        self.entries
            .iter()
            .rev()
            .find_map(|entry| match &entry.key {
                Some(LuaKey::Name(name)) if name == key => Some(&entry.value),
                Some(LuaKey::Value(LuaValue::String(name))) if name == key => Some(&entry.value),
                _ => None,
            })
    }

    #[cfg(test)]
    pub fn array(&self) -> Option<Vec<LuaValue>> {
        let mut values = Vec::with_capacity(self.entries.len());
        for entry in &self.entries {
            if entry.key.is_some() {
                return None;
            }
            values.push(entry.value.clone());
        }
        Some(values)
    }
}

impl LuaValue {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(text) => Some(text),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Number(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_table(&self) -> Option<&LuaTable> {
        match self {
            Self::Table(table) => Some(table),
            _ => None,
        }
    }

    pub fn to_json(&self) -> Value {
        match self {
            Self::Nil => Value::Null,
            Self::Bool(value) => Value::Bool(*value),
            Self::Number(value) => number_json(*value),
            Self::String(text) => Value::String(text.clone()),
            Self::Table(table) => table.to_json(),
        }
    }
}

impl LuaTable {
    pub fn to_json(&self) -> Value {
        if self.entries.is_empty() {
            return Value::Object(Map::new());
        }
        if self.entries.iter().all(|entry| entry.key.is_none()) {
            return Value::Array(
                self.entries
                    .iter()
                    .map(|entry| entry.value.to_json())
                    .collect(),
            );
        }
        let mut object = Map::new();
        for entry in &self.entries {
            match &entry.key {
                Some(LuaKey::Name(name)) => {
                    object.insert(name.clone(), entry.value.to_json());
                }
                Some(LuaKey::Value(LuaValue::String(name))) => {
                    object.insert(name.clone(), entry.value.to_json());
                }
                Some(LuaKey::Value(value)) => {
                    object.insert(lua_scalar_key(value), entry.value.to_json());
                }
                None => {}
            }
        }
        Value::Object(object)
    }
}

fn lua_scalar_key(value: &LuaValue) -> String {
    match value {
        LuaValue::String(text) => text.clone(),
        LuaValue::Number(number) => format_number(*number),
        LuaValue::Bool(value) => value.to_string(),
        _ => String::new(),
    }
}

fn format_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        format!("{}", value as i64)
    } else {
        value.to_string()
    }
}

fn number_json(value: f64) -> Value {
    if value.fract() == 0.0
        && value >= i64::MIN as f64
        && value <= i64::MAX as f64
        && let Some(number) = Number::from_f64(value)
    {
        let integer = value as i64;
        if number.as_f64() == Some(integer as f64) {
            return Value::Number(integer.into());
        }
    }
    Number::from_f64(value)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

#[derive(Debug, Clone)]
pub struct LuaError {
    pub message: String,
}

impl LuaError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for LuaError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for LuaError {}

#[derive(Debug, Clone, PartialEq)]
enum TokenKind {
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Eq,
    Comma,
    Semi,
    Minus,
    String(String),
    Number(f64),
    Ident(String),
    /// 不参与受限字面量的符号（运算符、点号等）。
    Other,
}

#[derive(Debug, Clone)]
struct Token {
    kind: TokenKind,
    start: usize,
    end: usize,
}

pub struct ParsedChunk {
    tokens: Vec<Token>,
}

impl ParsedChunk {
    pub fn new(text: &str) -> Result<Self, LuaError> {
        Ok(Self {
            tokens: tokenize(text)?,
        })
    }

    /// 在顶层查找 `name = <受限字面量>`，返回第一个命中的值。
    pub fn assignment(&self, name: &str) -> Result<Option<LuaValue>, LuaError> {
        let mut depth = 0usize;
        for index in 0..self.tokens.len() {
            match self.tokens[index].kind {
                TokenKind::LBrace | TokenKind::LBracket => depth += 1,
                TokenKind::RBrace | TokenKind::RBracket => depth = depth.saturating_sub(1),
                _ => {}
            }
            if depth != 0 {
                continue;
            }
            let TokenKind::Ident(ref ident) = self.tokens[index].kind else {
                continue;
            };
            if ident != name {
                continue;
            }
            if !matches!(
                self.tokens.get(index + 1).map(|token| &token.kind),
                Some(TokenKind::Eq)
            ) {
                continue;
            }
            let mut position = index + 2;
            let (value, _) = parse_value(&self.tokens, &mut position)?;
            return Ok(Some(value));
        }
        Ok(None)
    }

    /// 解析 `return { ... }` 处的表。文件里可以带注释或其他无关 token。
    pub fn return_table(&self) -> Result<LuaTable, LuaError> {
        for index in 0..self.tokens.len() {
            if !matches!(&self.tokens[index].kind, TokenKind::Ident(name) if name == "return") {
                continue;
            }
            let mut position = index + 1;
            let (value, _) = parse_value(&self.tokens, &mut position)?;
            return match value {
                LuaValue::Table(table) => Ok(table),
                _ => Err(LuaError::new("return 后面不是表")),
            };
        }
        Err(LuaError::new("未找到 return 表"))
    }
}

/// 解析 `modinfo.lua`：返回 `name` 与 `configuration_options`。
pub fn parse_modinfo(text: &str) -> Result<(Option<String>, Option<LuaTable>), LuaError> {
    let chunk = ParsedChunk::new(text)?;
    // `name` 解析不了不影响配置项；真实 modinfo 里可能有 `local name = 变量`。
    let name = chunk
        .assignment("name")
        .ok()
        .flatten()
        .and_then(|value| match value {
            LuaValue::String(name) => Some(name),
            _ => None,
        });
    let options = match chunk.assignment("configuration_options")? {
        Some(LuaValue::Table(table)) => Some(table),
        Some(_) => return Err(LuaError::new("configuration_options 不是表")),
        None => None,
    };
    Ok((name, options))
}

pub fn parse_return_table(text: &str) -> Result<LuaTable, LuaError> {
    ParsedChunk::new(text)?.return_table()
}

fn tokenize(text: &str) -> Result<Vec<Token>, LuaError> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut index = 0usize;
    while index < bytes.len() {
        skip_space_and_comments(text, &mut index)?;
        if index >= bytes.len() {
            break;
        }
        let start = index;
        match bytes[index] {
            b'{' => one(&mut tokens, TokenKind::LBrace, start, &mut index),
            b'}' => one(&mut tokens, TokenKind::RBrace, start, &mut index),
            b'[' => {
                if let Some((value, end)) = long_string(text, index) {
                    tokens.push(Token {
                        kind: TokenKind::String(value),
                        start,
                        end,
                    });
                    index = end;
                } else {
                    one(&mut tokens, TokenKind::LBracket, start, &mut index);
                }
            }
            b']' => one(&mut tokens, TokenKind::RBracket, start, &mut index),
            b'=' => one(&mut tokens, TokenKind::Eq, start, &mut index),
            b',' => one(&mut tokens, TokenKind::Comma, start, &mut index),
            b';' => one(&mut tokens, TokenKind::Semi, start, &mut index),
            b'-' => one(&mut tokens, TokenKind::Minus, start, &mut index),
            b'"' | b'\'' => {
                let (value, end) = short_string(text, index)?;
                tokens.push(Token {
                    kind: TokenKind::String(value),
                    start,
                    end,
                });
                index = end;
            }
            byte if byte.is_ascii_digit() => {
                let (value, end) = number(text, index)?;
                tokens.push(Token {
                    kind: TokenKind::Number(value),
                    start,
                    end,
                });
                index = end;
            }
            b'.' if bytes.get(index + 1).is_some_and(u8::is_ascii_digit) => {
                let (value, end) = number(text, index)?;
                tokens.push(Token {
                    kind: TokenKind::Number(value),
                    start,
                    end,
                });
                index = end;
            }
            byte if byte.is_ascii_alphabetic() || byte == b'_' => {
                index += 1;
                while index < bytes.len()
                    && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_')
                {
                    index += 1;
                }
                tokens.push(Token {
                    kind: TokenKind::Ident(text[start..index].to_string()),
                    start,
                    end: index,
                });
            }
            _ => one(&mut tokens, TokenKind::Other, start, &mut index),
        }
    }
    Ok(tokens)
}

fn one(tokens: &mut Vec<Token>, kind: TokenKind, start: usize, index: &mut usize) {
    *index += 1;
    tokens.push(Token {
        kind,
        start,
        end: *index,
    });
}

fn skip_space_and_comments(text: &str, index: &mut usize) -> Result<(), LuaError> {
    let bytes = text.as_bytes();
    loop {
        while *index < bytes.len() && bytes[*index].is_ascii_whitespace() {
            *index += 1;
        }
        if text[*index..].starts_with('\u{feff}') {
            *index += '\u{feff}'.len_utf8();
            continue;
        }
        if *index + 1 < bytes.len() && bytes[*index] == b'-' && bytes[*index + 1] == b'-' {
            *index += 2;
            if let Some((_, end)) = long_string(text, *index) {
                *index = end;
            } else {
                while *index < bytes.len() && bytes[*index] != b'\n' {
                    *index += 1;
                }
            }
            continue;
        }
        break;
    }
    Ok(())
}

fn long_string(text: &str, index: usize) -> Option<(String, usize)> {
    let bytes = text.as_bytes();
    if bytes.get(index) != Some(&b'[') {
        return None;
    }
    let mut cursor = index + 1;
    while bytes.get(cursor) == Some(&b'=') {
        cursor += 1;
    }
    if bytes.get(cursor) != Some(&b'[') {
        return None;
    }
    let equals = cursor - index - 1;
    let content_start = cursor + 1;
    let closing = format!("]{}]", "=".repeat(equals));
    let relative = text[content_start..].find(&closing)?;
    let end = content_start + relative + closing.len();
    Some((
        text[content_start..content_start + relative].to_string(),
        end,
    ))
}

fn short_string(text: &str, index: usize) -> Result<(String, usize), LuaError> {
    let bytes = text.as_bytes();
    let quote = bytes[index];
    let mut cursor = index + 1;
    let mut out = String::new();
    while cursor < bytes.len() {
        let byte = bytes[cursor];
        if byte == quote {
            return Ok((out, cursor + 1));
        }
        if byte == b'\n' || byte == b'\r' {
            return Err(LuaError::new("字符串未闭合"));
        }
        if byte != b'\\' {
            let ch = text[cursor..]
                .chars()
                .next()
                .ok_or_else(|| LuaError::new("字符串编码错误"))?;
            out.push(ch);
            cursor += ch.len_utf8();
            continue;
        }
        cursor += 1;
        let Some(&escaped) = bytes.get(cursor) else {
            return Err(LuaError::new("字符串转义未完成"));
        };
        cursor += 1;
        match escaped {
            b'a' => out.push('\x07'),
            b'b' => out.push('\x08'),
            b'f' => out.push('\x0c'),
            b'n' => out.push('\n'),
            b'r' => out.push('\r'),
            b't' => out.push('\t'),
            b'v' => out.push('\x0b'),
            b'\\' => out.push('\\'),
            b'"' => out.push('"'),
            b'\'' => out.push('\''),
            b'\n' => out.push('\n'),
            b'z' => {
                while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                    cursor += 1;
                }
            }
            b'x' => {
                let hex = text
                    .get(cursor..cursor + 2)
                    .ok_or_else(|| LuaError::new("\\x 转义不完整"))?;
                let value =
                    u8::from_str_radix(hex, 16).map_err(|_| LuaError::new("\\x 转义非法"))?;
                out.push(value as char);
                cursor += 2;
            }
            digit if digit.is_ascii_digit() => {
                let mut value = u32::from(digit - b'0');
                let mut consumed = 0;
                while consumed < 2 && cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
                    value = value * 10 + u32::from(bytes[cursor] - b'0');
                    cursor += 1;
                    consumed += 1;
                }
                let ch = char::from_u32(value).ok_or_else(|| LuaError::new("\\ddd 转义非法"))?;
                out.push(ch);
            }
            other => out.push(other as char),
        }
    }
    Err(LuaError::new("字符串未闭合"))
}

fn number(text: &str, index: usize) -> Result<(f64, usize), LuaError> {
    let bytes = text.as_bytes();
    let mut cursor = index;
    if bytes.get(cursor) == Some(&b'0') && matches!(bytes.get(cursor + 1), Some(b'x') | Some(b'X'))
    {
        cursor += 2;
        let start = cursor;
        while cursor < bytes.len() && (bytes[cursor].is_ascii_hexdigit()) {
            cursor += 1;
        }
        if cursor == start {
            return Err(LuaError::new("十六进制数字非法"));
        }
        let value = i64::from_str_radix(&text[start..cursor], 16)
            .map_err(|_| LuaError::new("十六进制数字非法"))?;
        return Ok((value as f64, cursor));
    }
    while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
        cursor += 1;
    }
    if bytes.get(cursor) == Some(&b'.') {
        cursor += 1;
        while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
            cursor += 1;
        }
    }
    if matches!(bytes.get(cursor), Some(b'e') | Some(b'E')) {
        cursor += 1;
        if matches!(bytes.get(cursor), Some(b'+') | Some(b'-')) {
            cursor += 1;
        }
        let start = cursor;
        while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
            cursor += 1;
        }
        if cursor == start {
            return Err(LuaError::new("指数非法"));
        }
    }
    let value = text[index..cursor]
        .parse::<f64>()
        .map_err(|_| LuaError::new("数字非法"))?;
    Ok((value, cursor))
}

fn parse_value(
    tokens: &[Token],
    position: &mut usize,
) -> Result<(LuaValue, (usize, usize)), LuaError> {
    let token = tokens
        .get(*position)
        .ok_or_else(|| LuaError::new("缺少值"))?;
    let start = token.start;
    match &token.kind {
        TokenKind::String(value) => {
            *position += 1;
            Ok((LuaValue::String(value.clone()), (start, token.end)))
        }
        TokenKind::Number(value) => {
            *position += 1;
            Ok((LuaValue::Number(*value), (start, token.end)))
        }
        TokenKind::Minus => {
            *position += 1;
            let next = tokens
                .get(*position)
                .ok_or_else(|| LuaError::new("负号后缺少数字"))?;
            let TokenKind::Number(value) = next.kind else {
                return Err(LuaError::new("负号后不是数字"));
            };
            *position += 1;
            Ok((LuaValue::Number(-value), (start, next.end)))
        }
        TokenKind::Ident(name) => {
            let value = match name.as_str() {
                "true" => LuaValue::Bool(true),
                "false" => LuaValue::Bool(false),
                "nil" => LuaValue::Nil,
                "function" => return Err(LuaError::new("不支持函数")),
                other => {
                    return Err(LuaError::new(format!("不支持变量引用或标识符: {other}")));
                }
            };
            *position += 1;
            Ok((value, (start, token.end)))
        }
        TokenKind::LBrace => {
            let (table, end) = parse_table(tokens, position)?;
            Ok((LuaValue::Table(table), (start, end)))
        }
        _ => Err(LuaError::new("不支持的字面量")),
    }
}

fn parse_table(tokens: &[Token], position: &mut usize) -> Result<(LuaTable, usize), LuaError> {
    // 当前 token 是 `{`。
    *position += 1;
    let mut table = LuaTable::default();
    loop {
        let Some(token) = tokens.get(*position) else {
            return Err(LuaError::new("表未闭合"));
        };
        if matches!(token.kind, TokenKind::RBrace) {
            let end = token.end;
            *position += 1;
            return Ok((table, end));
        }
        if matches!(token.kind, TokenKind::Comma | TokenKind::Semi) {
            *position += 1;
            continue;
        }
        let keyed = match token.kind {
            TokenKind::LBracket => {
                *position += 1;
                let (key, _) = parse_value(tokens, position)?;
                let Some(close) = tokens.get(*position) else {
                    return Err(LuaError::new("表键未闭合"));
                };
                if !matches!(close.kind, TokenKind::RBracket) {
                    return Err(LuaError::new("表键缺少 ]"));
                }
                *position += 1;
                match tokens.get(*position).map(|token| &token.kind) {
                    Some(TokenKind::Eq) => *position += 1,
                    _ => return Err(LuaError::new("表键缺少 =")),
                }
                Some(LuaKey::Value(key))
            }
            TokenKind::Ident(ref name)
                if matches!(
                    tokens.get(*position + 1).map(|token| &token.kind),
                    Some(TokenKind::Eq)
                ) =>
            {
                let name = name.clone();
                *position += 2;
                Some(LuaKey::Name(name))
            }
            _ => None,
        };
        let (value, _) = parse_value(tokens, position)?;
        table.entries.push(LuaEntry { key: keyed, value });
    }
}

/// 在源码里定位 `return { ... }` 顶层表以及某个字符串键对应的块。
pub struct Scan {
    tokens: Vec<Token>,
}

impl Scan {
    pub fn new(text: &str) -> Result<Self, LuaError> {
        Ok(Self {
            tokens: tokenize(text)?,
        })
    }

    /// 返回 `["id"] = { ... }` 中值表的 `{` 与 `}` 字节位置。
    pub fn string_keyed_table(&self, id: &str) -> Option<(usize, usize)> {
        for index in 0..self.tokens.len() {
            if !matches!(self.tokens[index].kind, TokenKind::LBracket) {
                continue;
            }
            let Some(Token {
                kind: TokenKind::String(name),
                ..
            }) = self.tokens.get(index + 1)
            else {
                continue;
            };
            if name != id
                || !matches!(
                    self.tokens.get(index + 2).map(|token| &token.kind),
                    Some(TokenKind::RBracket)
                )
                || !matches!(
                    self.tokens.get(index + 3).map(|token| &token.kind),
                    Some(TokenKind::Eq)
                )
                || !matches!(
                    self.tokens.get(index + 4).map(|token| &token.kind),
                    Some(TokenKind::LBrace)
                )
            {
                continue;
            }
            let open = self.tokens[index + 4].start;
            if let Some(close) = self.matching_brace(index + 4) {
                return Some((open, close));
            }
        }
        None
    }

    /// 在 `{ ... }` 内顶层找 `name = value`，返回值的字节范围。
    pub fn field_value(&self, open: usize, close: usize, name: &str) -> Option<(usize, usize)> {
        let mut depth = 0usize;
        for index in 0..self.tokens.len() {
            let token = &self.tokens[index];
            if token.start < open || token.end > close {
                continue;
            }
            match token.kind {
                TokenKind::LBrace | TokenKind::LBracket => depth += 1,
                TokenKind::RBrace | TokenKind::RBracket => depth = depth.saturating_sub(1),
                _ => {}
            }
            if depth != 1 {
                continue;
            }
            let TokenKind::Ident(ref ident) = token.kind else {
                continue;
            };
            if ident != name
                || !matches!(
                    self.tokens.get(index + 1).map(|token| &token.kind),
                    Some(TokenKind::Eq)
                )
            {
                continue;
            }
            let start_token = self.tokens.get(index + 2)?;
            let end = self.value_end(index + 2)?;
            return Some((start_token.start, end));
        }
        None
    }

    pub fn table_close(&self) -> Option<usize> {
        for index in 0..self.tokens.len() {
            if matches!(&self.tokens[index].kind, TokenKind::Ident(name) if name == "return") {
                let position = index + 1;
                if matches!(
                    self.tokens.get(position).map(|token| &token.kind),
                    Some(TokenKind::LBrace)
                ) {
                    return self.matching_brace(position);
                }
            }
        }
        None
    }

    fn matching_brace(&self, open_index: usize) -> Option<usize> {
        let mut depth = 0usize;
        for token in &self.tokens[open_index..] {
            match token.kind {
                TokenKind::LBrace => depth += 1,
                TokenKind::RBrace => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some(token.start);
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn value_end(&self, start_index: usize) -> Option<usize> {
        let token = self.tokens.get(start_index)?;
        match token.kind {
            TokenKind::LBrace => self.matching_brace(start_index).map(|close| close + 1),
            TokenKind::String(_) | TokenKind::Number(_) | TokenKind::Ident(_) => Some(token.end),
            TokenKind::Minus => self.tokens.get(start_index + 1).map(|next| next.end),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modinfo_options_and_ignores_functions() {
        let text = r#"
local helper = function(x) return x end
name = "Demo Mod"
configuration_options =
{
    { name = "count", label = "Count", default = 2, options = { 1, 2, 3 } },
    { name = "mode", label = "Mode", default = "easy",
      options = { { description = "Easy", value = "easy" },
                  { description = "Hard", value = "hard" } } },
    { name = "fast", label = "Fast", default = false, options = { true, false } },
    { name = "items", label = "Items", multi = true, default = { "a" },
      options = { "a", "b" } },
}
description = "ignored"
"#;
        let (name, options) = parse_modinfo(text).expect("parse");
        assert_eq!(name.as_deref(), Some("Demo Mod"));
        let options = options.unwrap().array().unwrap();
        assert_eq!(options.len(), 4);
    }

    #[test]
    fn rejects_variable_reference_inside_options() {
        let text = "configuration_options = { { name = x } }";
        assert!(parse_modinfo(text).is_err());
    }

    #[test]
    fn scans_string_keyed_table_and_field() {
        let text = r#"
-- keep me
return {
  ["1"] = { enabled = true, configuration_options = { x = 1 } },
  ["2"] = { enabled = false, unknown = { nested = 1 } },
}
"#;
        let scan = Scan::new(text).unwrap();
        let (open, close) = scan.string_keyed_table("2").unwrap();
        assert_eq!(
            &text[open..close + 1],
            "{ enabled = false, unknown = { nested = 1 } }"
        );
        let (start, end) = scan.field_value(open, close, "enabled").unwrap();
        assert_eq!(&text[start..end], "false");
        let (start, end) = scan.field_value(open, close, "unknown").unwrap();
        assert_eq!(&text[start..end], "{ nested = 1 }");
        let close = scan.table_close().unwrap();
        assert_eq!(&text[close..close + 1], "}");
    }

    #[test]
    fn parses_escapes_and_numbers() {
        let text = r#"return { ["a\n"] = -1.5, ["b"] = 0x10, ["c"] = [[long]], }"#;
        let table = parse_return_table(text).unwrap();
        assert_eq!(table.entries.len(), 3);
        assert_eq!(table.entries[0].value, LuaValue::Number(-1.5));
        assert_eq!(table.entries[2].value, LuaValue::String("long".into()));
    }
}
