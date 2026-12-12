//! `cluster.ini` / `server.ini` 的 schema 与保真行编辑。
//!
//! 写盘只替换被提交键所在行的值部分；注释、未知键与其他行的字节保持不变。

use serde_json::{Value, json};

use crate::serve::error::ApiError;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Bool,
    Int,
    /// schema 支持 float（当前内置字段暂未使用）。
    #[allow(dead_code)]
    Float,
    Enum,
    Str,
    /// 仅供完成 INI 类型枚举；dstjit.json 的 map 已由 host schema 提供。
    #[allow(dead_code)]
    Map,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bool => "bool",
            Self::Int => "int",
            Self::Float => "float",
            Self::Enum => "enum",
            Self::Str => "string",
            Self::Map => "map",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Edit {
    Editable,
    Readonly,
}

impl Edit {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Editable => "editable",
            Self::Readonly => "readonly",
        }
    }
}

pub struct Field {
    pub section: &'static str,
    pub key: &'static str,
    pub kind: Kind,
    pub default: &'static str,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub options: &'static [&'static str],
    pub label: &'static str,
    pub help: &'static str,
    pub edit: Edit,
    pub restart: bool,
    pub danger: bool,
}

const fn editable(
    section: &'static str,
    key: &'static str,
    kind: Kind,
    default: &'static str,
    label: &'static str,
    help: &'static str,
    restart: bool,
) -> Field {
    Field {
        section,
        key,
        kind,
        default,
        min: None,
        max: None,
        options: &[],
        label,
        help,
        edit: Edit::Editable,
        restart,
        danger: false,
    }
}

const fn readonly(
    section: &'static str,
    key: &'static str,
    kind: Kind,
    default: &'static str,
    label: &'static str,
    help: &'static str,
) -> Field {
    Field {
        section,
        key,
        kind,
        default,
        min: None,
        max: None,
        options: &[],
        label,
        help,
        edit: Edit::Readonly,
        restart: true,
        danger: false,
    }
}

const fn within(mut field: Field, min: f64, max: f64) -> Field {
    field.min = Some(min);
    field.max = Some(max);
    field
}

const fn choices(mut field: Field, options: &'static [&'static str]) -> Field {
    field.options = options;
    field
}

const fn danger(mut field: Field) -> Field {
    field.danger = true;
    field
}

const GAME_MODES: &[&str] = &["survival", "endless", "wilderness"];
const INTENTIONS: &[&str] = &["cooperative", "competitive", "social", "relaxed"];
const LANGUAGES: &[&str] = &[
    "en", "zh", "ru", "fr", "de", "es", "pt", "it", "pl", "tr", "ja", "ko",
];

pub const CLUSTER_FIELDS: &[Field] = &[
    within(
        editable(
            "GAMEPLAY",
            "max_players",
            Kind::Int,
            "6",
            "最大玩家数",
            "1–64；修改后需重启",
            true,
        ),
        1.0,
        64.0,
    ),
    choices(
        editable(
            "GAMEPLAY",
            "game_mode",
            Kind::Enum,
            "survival",
            "游戏模式",
            "survival / endless / wilderness",
            true,
        ),
        GAME_MODES,
    ),
    editable(
        "GAMEPLAY",
        "pvp",
        Kind::Bool,
        "false",
        "PvP",
        "玩家互相攻击",
        true,
    ),
    editable(
        "GAMEPLAY",
        "pause_when_empty",
        Kind::Bool,
        "true",
        "无人时暂停",
        "服务器无玩家时暂停",
        true,
    ),
    editable(
        "GAMEPLAY",
        "vote_kick_enabled",
        Kind::Bool,
        "true",
        "投票踢人",
        "启用投票踢出玩家",
        true,
    ),
    within(
        editable(
            "GAMEPLAY",
            "autosave_interval",
            Kind::Int,
            "480",
            "自动保存间隔",
            "秒；60–3600",
            true,
        ),
        60.0,
        3600.0,
    ),
    editable(
        "NETWORK",
        "cluster_name",
        Kind::Str,
        "",
        "存档名称",
        "显示在服务器列表里的名字",
        true,
    ),
    editable(
        "NETWORK",
        "cluster_description",
        Kind::Str,
        "",
        "存档描述",
        "服务器描述",
        true,
    ),
    danger(editable(
        "NETWORK",
        "cluster_password",
        Kind::Str,
        "",
        "服务器密码",
        "留空表示无密码；修改需 confirm",
        true,
    )),
    choices(
        editable(
            "NETWORK",
            "cluster_intention",
            Kind::Enum,
            "cooperative",
            "服务器倾向",
            "cooperative / competitive / social / relaxed",
            true,
        ),
        INTENTIONS,
    ),
    choices(
        editable(
            "NETWORK",
            "cluster_language",
            Kind::Enum,
            "en",
            "语言",
            "服务器语言代码",
            true,
        ),
        LANGUAGES,
    ),
    within(
        editable(
            "NETWORK",
            "tick_rate",
            Kind::Int,
            "30",
            "Tick rate",
            "15–60",
            true,
        ),
        15.0,
        60.0,
    ),
    editable(
        "NETWORK",
        "offline_cluster",
        Kind::Bool,
        "false",
        "离线存档",
        "仅本地/局域网",
        true,
    ),
    editable(
        "NETWORK",
        "lan_only_cluster",
        Kind::Bool,
        "false",
        "仅局域网",
        "不向公网公布",
        true,
    ),
    within(
        editable(
            "NETWORK",
            "max_snapshots",
            Kind::Int,
            "6",
            "快照数量",
            "1–50",
            true,
        ),
        1.0,
        50.0,
    ),
    editable(
        "NETWORK",
        "console_enabled",
        Kind::Bool,
        "true",
        "启用控制台",
        "允许控制台命令",
        true,
    ),
    readonly(
        "SHARD",
        "shard_enabled",
        Kind::Bool,
        "false",
        "多 shard",
        "由存档结构决定，只读",
    ),
    readonly(
        "SHARD",
        "master_ip",
        Kind::Str,
        "127.0.0.1",
        "Master IP",
        "只读",
    ),
    readonly(
        "SHARD",
        "master_port",
        Kind::Int,
        "10888",
        "Master 端口",
        "只读",
    ),
    readonly("SHARD", "cluster_key", Kind::Str, "", "Cluster key", "只读"),
    editable(
        "STEAM",
        "steam_group_only",
        Kind::Bool,
        "false",
        "仅 Steam 组",
        "只允许 Steam 组成员",
        true,
    ),
    editable(
        "STEAM",
        "steam_group_id",
        Kind::Str,
        "0",
        "Steam 组 ID",
        "0 表示不限制",
        true,
    ),
    editable(
        "STEAM",
        "steam_group_admins",
        Kind::Bool,
        "false",
        "Steam 组管理员",
        "组成员自动成为管理员",
        true,
    ),
];

pub const SHARD_FIELDS: &[Field] = &[
    readonly(
        "SHARD",
        "is_master",
        Kind::Bool,
        "false",
        "是否 Master",
        "由 server.ini 决定，只读",
    ),
    readonly("SHARD", "name", Kind::Str, "", "Shard 名", "只读"),
    readonly("SHARD", "id", Kind::Int, "0", "Shard ID", "只读"),
    readonly(
        "SHARD",
        "shard_enabled",
        Kind::Bool,
        "false",
        "多 shard",
        "只读",
    ),
    editable(
        "SHARD",
        "bind_ip",
        Kind::Str,
        "",
        "绑定 IP",
        "留空自动",
        true,
    ),
    readonly(
        "SHARD",
        "master_ip",
        Kind::Str,
        "127.0.0.1",
        "Master IP",
        "只读",
    ),
    readonly(
        "SHARD",
        "master_port",
        Kind::Int,
        "10888",
        "Master 端口",
        "只读",
    ),
    readonly("SHARD", "cluster_key", Kind::Str, "", "Cluster key", "只读"),
    editable(
        "ACCOUNT",
        "encode_user_path",
        Kind::Bool,
        "false",
        "编码用户路径",
        "Account 路径编码",
        true,
    ),
    readonly(
        "STEAM",
        "authentication_port",
        Kind::Int,
        "8768",
        "认证端口",
        "只读",
    ),
    readonly(
        "STEAM",
        "master_server_port",
        Kind::Int,
        "8767",
        "Master 服务端口",
        "只读",
    ),
];

/// 静态字段去重（保持首次出现的顺序）。
pub fn unique_fields(fields: &'static [Field]) -> Vec<&'static Field> {
    let mut out: Vec<&'static Field> = Vec::new();
    for field in fields {
        if !out.iter().any(|known| {
            known.section.eq_ignore_ascii_case(field.section)
                && known.key.eq_ignore_ascii_case(field.key)
        }) {
            out.push(field);
        }
    }
    out
}

impl Field {
    pub fn default_json(&self) -> Value {
        match self.kind {
            Kind::Bool => json!(self.default.eq_ignore_ascii_case("true")),
            Kind::Int => self
                .default
                .parse::<i64>()
                .map(|value| json!(value))
                .unwrap_or_else(|_| json!(0)),
            Kind::Float => self
                .default
                .parse::<f64>()
                .map(|value| json!(value))
                .unwrap_or_else(|_| json!(0.0)),
            Kind::Map => json!({}),
            Kind::Enum | Kind::Str => json!(self.default),
        }
    }

    pub fn schema_json(&self) -> Value {
        let mut value = json!({
            "key": self.key,
            "section": self.section,
            "type": self.kind.as_str(),
            "default": self.default_json(),
            "label": self.label,
            "help": self.help,
            "edit": self.edit.as_str(),
            "restart": self.restart,
            "danger": self.danger,
        });
        if let Some(object) = value.as_object_mut() {
            if let (Some(min), Some(max)) = (self.min, self.max) {
                object.insert("range".into(), json!({ "min": min, "max": max }));
            }
            if !self.options.is_empty() {
                object.insert("options".into(), json!(self.options));
            }
        }
        value
    }

    pub fn parse_raw(&self, raw: &str) -> Value {
        let raw = unquote(raw.trim());
        match self.kind {
            Kind::Bool => json!(
                raw.eq_ignore_ascii_case("true") || raw == "1" || raw.eq_ignore_ascii_case("yes")
            ),
            Kind::Int => raw
                .parse::<i64>()
                .map(|value| json!(value))
                .unwrap_or_else(|_| json!(raw)),
            Kind::Float => raw
                .parse::<f64>()
                .map(|value| json!(value))
                .unwrap_or_else(|_| json!(raw)),
            Kind::Enum | Kind::Str => json!(raw),
            Kind::Map => json!({}),
        }
    }

    /// 校验客户端提交值并生成写盘用的文本。
    pub fn format_value(&self, value: &Value) -> Result<String, ApiError> {
        match self.kind {
            Kind::Bool => {
                let parsed = match value {
                    Value::Bool(value) => Some(*value),
                    Value::String(text) if text.eq_ignore_ascii_case("true") => Some(true),
                    Value::String(text) if text.eq_ignore_ascii_case("false") => Some(false),
                    Value::Number(number) if number.as_i64() == Some(1) => Some(true),
                    Value::Number(number) if number.as_i64() == Some(0) => Some(false),
                    _ => None,
                };
                parsed
                    .map(|value| if value { "true" } else { "false" }.to_string())
                    .ok_or_else(|| ApiError::bad_request(format!("{} 需要 bool", self.key)))
            }
            Kind::Int => {
                let parsed = match value {
                    Value::Number(number) => number.as_i64(),
                    Value::String(text) => text.trim().parse::<i64>().ok(),
                    _ => None,
                }
                .ok_or_else(|| ApiError::bad_request(format!("{} 需要整数", self.key)))?;
                self.check_range(parsed as f64)?;
                Ok(parsed.to_string())
            }
            Kind::Float => {
                let parsed = match value {
                    Value::Number(number) => number.as_f64(),
                    Value::String(text) => text.trim().parse::<f64>().ok(),
                    _ => None,
                }
                .ok_or_else(|| ApiError::bad_request(format!("{} 需要数字", self.key)))?;
                if !parsed.is_finite() {
                    return Err(ApiError::bad_request(format!("{} 需要有限数字", self.key)));
                }
                self.check_range(parsed)?;
                Ok(format_float(parsed))
            }
            Kind::Enum => {
                let text = value
                    .as_str()
                    .ok_or_else(|| ApiError::bad_request(format!("{} 需要字符串", self.key)))?;
                let canonical = self
                    .options
                    .iter()
                    .find(|option| option.eq_ignore_ascii_case(text))
                    .ok_or_else(|| {
                        ApiError::bad_request(format!(
                            "{} 只能是 {}",
                            self.key,
                            self.options.join("|")
                        ))
                    })?;
                Ok((*canonical).to_string())
            }
            Kind::Str => {
                let text = value
                    .as_str()
                    .ok_or_else(|| ApiError::bad_request(format!("{} 需要字符串", self.key)))?;
                if text.contains('\n') || text.contains('\r') {
                    return Err(ApiError::bad_request(format!("{} 不能包含换行", self.key)));
                }
                Ok(text.to_string())
            }
            Kind::Map => Err(ApiError::bad_request(format!(
                "{} 是键值表，不能写入 ini",
                self.key
            ))),
        }
    }

    fn check_range(&self, value: f64) -> Result<(), ApiError> {
        if let Some(min) = self.min
            && value < min
        {
            return Err(ApiError::bad_request(format!("{} 必须 >= {min}", self.key)));
        }
        if let Some(max) = self.max
            && value > max
        {
            return Err(ApiError::bad_request(format!("{} 必须 <= {max}", self.key)));
        }
        Ok(())
    }
}

fn format_float(value: f64) -> String {
    let mut text = format!("{value}");
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    if text == "-0" { "0".into() } else { text }
}

fn unquote(text: &str) -> &str {
    if text.len() >= 2 {
        let bytes = text.as_bytes();
        if (bytes[0] == b'"' && bytes[text.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[text.len() - 1] == b'\'')
        {
            return &text[1..text.len() - 1];
        }
    }
    text
}

/// 保真 INI 文档：每行（含换行符）原样保存。
#[derive(Clone)]
pub struct IniDoc {
    lines: Vec<String>,
}

impl IniDoc {
    pub fn parse(text: &str) -> Self {
        Self {
            lines: text
                .split_inclusive('\n')
                .map(ToString::to_string)
                .collect(),
        }
    }

    pub fn text(&self) -> String {
        self.lines.concat()
    }

    pub fn raw(&self, section: &str, key: &str) -> Option<String> {
        let mut current = String::new();
        for line in &self.lines {
            let (content, _) = split_line(line);
            let trimmed = content.trim_start();
            if trimmed.starts_with('[')
                && let Some(end) = trimmed.find(']')
            {
                current = trimmed[1..end].trim().to_string();
                continue;
            }
            if !current.eq_ignore_ascii_case(section) {
                continue;
            }
            let Some(eq) = content.find('=') else {
                continue;
            };
            if content[..eq].trim().eq_ignore_ascii_case(key) {
                return Some(extract_value(&content[eq + 1..]));
            }
        }
        None
    }

    /// 替换已有键的值；找不到返回 false。
    pub fn set(&mut self, section: &str, key: &str, value: &str) -> bool {
        let mut current = String::new();
        for line in &mut self.lines {
            let (content, newline) = split_line(line);
            let trimmed = content.trim_start();
            if trimmed.starts_with('[')
                && let Some(end) = trimmed.find(']')
            {
                current = trimmed[1..end].trim().to_string();
                continue;
            }
            if !current.eq_ignore_ascii_case(section) {
                continue;
            }
            let Some(eq) = content.find('=') else {
                continue;
            };
            if content[..eq].trim().eq_ignore_ascii_case(key) {
                *line = replace_value(content, value, newline);
                return true;
            }
        }
        false
    }

    /// 先替换，缺失时在该 section 末尾插入。
    pub fn set_or_append(&mut self, section: &str, key: &str, value: &str) {
        if !self.set(section, key, value) {
            self.append(section, key, value);
        }
    }

    pub fn append(&mut self, section: &str, key: &str, value: &str) {
        let newline = if self.lines.iter().any(|line| line.ends_with("\r\n")) {
            "\r\n"
        } else {
            "\n"
        };
        let header = self.lines.iter().position(|line| {
            let (content, _) = split_line(line);
            let trimmed = content.trim();
            trimmed.starts_with('[')
                && trimmed.ends_with(']')
                && trimmed[1..trimmed.len() - 1]
                    .trim()
                    .eq_ignore_ascii_case(section)
        });
        if let Some(header) = header {
            let end = self
                .lines
                .iter()
                .enumerate()
                .skip(header + 1)
                .find(|(_, line)| {
                    let (content, _) = split_line(line);
                    let trimmed = content.trim();
                    trimmed.starts_with('[') && trimmed.contains(']')
                })
                .map(|(index, _)| index)
                .unwrap_or(self.lines.len());
            if end > 0 && !self.lines[end - 1].ends_with('\n') {
                self.lines[end - 1].push_str(newline);
            }
            self.lines.insert(end, format!("{key} = {value}{newline}"));
        } else {
            if let Some(last) = self.lines.last_mut()
                && !last.is_empty()
                && !last.ends_with('\n')
            {
                last.push_str(newline);
            }
            self.lines.push(format!("[{section}]{newline}"));
            self.lines.push(format!("{key} = {value}{newline}"));
        }
    }
}

fn split_line(line: &str) -> (&str, &str) {
    if let Some(content) = line.strip_suffix("\r\n") {
        (content, "\r\n")
    } else if let Some(content) = line.strip_suffix('\n') {
        (content, "\n")
    } else {
        (line, "")
    }
}

fn extract_value(after_eq: &str) -> String {
    let comment = comment_index(after_eq);
    unquote(after_eq[..comment].trim()).to_string()
}

fn comment_index(text: &str) -> usize {
    let mut quote: Option<char> = None;
    let mut previous_space = true;
    for (index, ch) in text.char_indices() {
        match quote {
            Some(open) => {
                if ch == open {
                    quote = None;
                }
            }
            None => match ch {
                '"' | '\'' => quote = Some(ch),
                '#' | ';' if previous_space => return index,
                _ => {}
            },
        }
        previous_space = ch.is_whitespace();
    }
    text.len()
}

fn replace_value(content: &str, new_value: &str, newline: &str) -> String {
    let Some(eq) = content.find('=') else {
        return format!("{content}{newline}");
    };
    let after = &content[eq + 1..];
    let comment = comment_index(after);
    let value_region = &after[..comment];
    let comment_text = &after[comment..];
    let leading_len = value_region.len() - value_region.trim_start().len();
    let leading = &value_region[..leading_len];
    let rest = &value_region[leading_len..];
    let value_len = rest.trim_end().len();
    let gap = &rest[value_len..];
    format!(
        "{}{leading}{new_value}{gap}{comment_text}{newline}",
        &content[..eq + 1]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_only_value_keeps_comment_and_spacing() {
        let mut doc = IniDoc::parse("[GAMEPLAY]\nmax_players = 6  # keep\r\nfoo=bar\n");
        assert!(doc.set("GAMEPLAY", "max_players", "8"));
        assert_eq!(
            doc.text(),
            "[GAMEPLAY]\nmax_players = 8  # keep\r\nfoo=bar\n"
        );
    }

    #[test]
    fn unknown_keys_and_comments_are_untouched() {
        let text = "; top\n[GAMEPLAY]\nmax_players=6\nunknown = keep\n";
        let mut doc = IniDoc::parse(text);
        doc.set_or_append("GAMEPLAY", "pvp", "true");
        assert_eq!(
            doc.text(),
            "; top\n[GAMEPLAY]\nmax_players=6\nunknown = keep\npvp = true\n"
        );
    }

    #[test]
    fn append_missing_section() {
        let mut doc = IniDoc::parse("[SHARD]\n");
        doc.set_or_append("NETWORK", "tick_rate", "30");
        assert_eq!(doc.text(), "[SHARD]\n[NETWORK]\ntick_rate = 30\n");
    }

    #[test]
    fn validates_ranges() {
        let field = within(editable("A", "x", Kind::Int, "1", "", "", true), 1.0, 10.0);
        assert!(field.format_value(&json!(5)).is_ok());
        assert!(field.format_value(&json!(0)).is_err());
        assert!(field.format_value(&json!(11)).is_err());
    }
}
