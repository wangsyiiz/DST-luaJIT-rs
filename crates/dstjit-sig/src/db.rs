//! 签名库 **schema v2**（只定形状，不含扫描/发现逻辑）。
//!
//! v2 把"锚"从隐式约定变成显式数据：
//!
//! ```json
//! {
//!   "format_version": 2,
//!   "definition_revision": 1,
//!   "platform": "linux-x64", "role": "server",
//!   "build_id": {"sha16": "...", "layout_digest": "..."},
//!   "anchor":        {"name": "lua_newstate", "rva": "0x...", "pattern": "..."},
//!   "backup_anchor": {"name": "lua_pcall",    "rva": "0x...", "pattern": "..."},
//!   "anchor_distance": 0,
//!   "hotfixes": {
//!     "<name>": {"rva": "0x...", "pattern": "...", "pattern_offset": 0,
//!                "how": "landmark"}
//!   },
//!   "symbols": {
//!     "<name>": {"offset": 0, "rva": "0x...", "pattern": "...", "pattern_offset": 0,
//!                "how": "landmark|pattern|callgraph|manual|internal"}
//!   }
//! }
//! ```
//!
//! 本模块只做 **load/save + 校验**：
//! - `format_version` 不认识 → [`Error::Unsupported`]；
//! - 缺字段 / 类型不对 → [`Error::Config`]（serde 反序列化失败）；
//! - `offset` 与 `rva`/锚不一致 → [`Error::Signature`]。
//!
//! 扫描、FDE、指纹、调用图等实现属于 `feat/exports` 分支，不在本契约内。

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use dstjit_common::{BuildId, Error, SignatureError};

use crate::Pattern;

/// 本实现认识的 schema 版本。
pub const FORMAT_VERSION: u32 = 2;
/// 当前定义修订号（字段语义变化时递增）。
pub const DEFINITION_REVISION: u32 = 1;

/// 引擎侧 hotfix（非 io_hijack），需要从 baseline 保留到新签名库。
const ENGINE_HOTFIX_NAMES: &[&str] = &[crate::hotfix::REGISTER_DEBUG_GETSIZE];

/// 锚点：地址、名字与可回退匹配的 pattern。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Anchor {
    /// 符号名（例如 `lua_newstate` / `lua_pcall`）。
    pub name: String,
    /// 相对模块基址的 RVA，`0x` 前缀十六进制字符串。
    pub rva: String,
    /// `hex with ?? wildcards`。
    pub pattern: String,
}

/// 一个符号是怎么找到的。序列化为小写字符串。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum How {
    /// 字符串地标 / 已知导出。
    Landmark,
    /// 字节 pattern 命中。
    Pattern,
    /// 调用图邻接推断。
    Callgraph,
    /// 人工确认过的条目。
    Manual,
    /// 内部锚/非接管项：ReplaceApis 跳过。
    Internal,
}

/// 符号条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Symbol {
    /// 相对 **anchor** 的偏移；必须等于 `rva - anchor.rva`。
    pub offset: i64,
    /// 相对模块基址的 RVA，`0x` 前缀十六进制字符串。
    pub rva: String,
    /// `hex with ?? wildcards`。
    pub pattern: String,
    /// pattern 内命中位置（从 0 开始的字节索引）。
    pub pattern_offset: u64,
    /// 发现方式。
    pub how: How,
}

/// 旧名字：保留给按 `SymbolEntry` 写好的调用方。
pub type SymbolEntry = Symbol;

/// 一个"引擎侧 hotfix"条目：不是 Lua API，而是要在 API 接管成功后
/// 用同一套 5 字节钩替换掉的引擎函数（例如 `debug.getsize` 安装器）。
///
/// 与 [`Symbol`] 分开存放，避免 `ReplaceApis` 把它当成 API 去解析；
/// 但 pattern / FDE / `how` 的语义完全一致。hotfix 的 `rva` 是模块内
/// 绝对 RVA（不再相对 anchor），因为它的识别不依赖 anchor。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hotfix {
    /// 相对模块基址的 RVA，`0x` 前缀十六进制字符串（构建期参考值）。
    pub rva: String,
    /// `hex with ?? wildcards`；运行期用它定位函数入口。
    pub pattern: String,
    /// pattern 内命中位置（从 0 开始的字节索引）。
    #[serde(default)]
    pub pattern_offset: u64,
    /// 发现方式；landmark 条目必须通过三条地标校验。
    #[serde(default = "default_hotfix_how")]
    pub how: How,
}

fn default_hotfix_how() -> How {
    How::Landmark
}

/// schema v2 的签名库。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignatureDb {
    /// 必须是 [`FORMAT_VERSION`]；否则拒绝加载。
    pub format_version: u32,
    /// 定义修订号（当前 [`DEFINITION_REVISION`]）。
    pub definition_revision: u32,
    /// 例如 `linux-x64`。
    pub platform: String,
    /// 例如 `server`（我们只做 server）。
    pub role: String,
    /// 目标 build 身份。
    pub build_id: BuildId,
    /// 主锚（`lua_newstate`）：只装一次、跨 VM 切换保留。
    pub anchor: Anchor,
    /// 备用锚（例如 `lua_pcall`），主锚失效时用于交叉校验。
    pub backup_anchor: Anchor,
    /// `backup_anchor.rva - anchor.rva` 的期望值（可为负）。
    pub anchor_distance: i64,
    /// 名字 → 符号。
    pub symbols: BTreeMap<String, Symbol>,
    /// 名字 → 引擎侧 hotfix；与 API `symbols` 分开，默认空。
    #[serde(default)]
    pub hotfixes: BTreeMap<String, Hotfix>,
    /// 名字 → 引擎侧数据槽签名（例如 `core.vm.execution_error`）。
    ///
    /// 与 hotfix 共用 pattern/FDE/landmark 机制，但条目是**解码**目标
    /// （从 helper 函数体里解出数据地址），不是装钩目标。
    #[serde(default)]
    pub engine_slots: BTreeMap<String, Hotfix>,
}

impl SignatureDb {
    /// 从文件装载：读失败 → [`Error::Io`]；内容非法见模块文档。
    pub fn load(path: &Path) -> Result<Self, Error> {
        let text = std::fs::read_to_string(path)?;
        Self::from_json_str(&text)
    }

    /// 从文件装载**冻结引擎格式**（`build_id` 为字符串、pattern 为
    /// `[[byte,wildcard]]`、`how` 为 `L1/L2/L3`）。
    ///
    /// 这是 `artifacts/signatures_server.json` 的格式；与严格 schema v2
    /// 并行存在，避免把离线引擎的产物改写成另一种 schema。
    pub fn load_frozen(path: &Path) -> Result<Self, Error> {
        let text = std::fs::read_to_string(path)?;
        Self::from_frozen_json_str(&text)
    }

    /// 解析冻结引擎格式为 [`SignatureDb`]；pattern 数组会归一化成
    /// `hex with ??` 文本，`L1/L2/L3` 统一映射为非 internal 的 pattern。
    pub fn from_frozen_json_str(text: &str) -> Result<Self, Error> {
        use serde_json::Value;

        let value: Value = serde_json::from_str(text)
            .map_err(|e| Error::Config(format!("签名库 JSON 非法: {e}")))?;
        let obj = value
            .as_object()
            .ok_or_else(|| Error::Config("签名库顶层不是对象".into()))?;

        let build_id = match obj.get("build_id") {
            Some(Value::String(s)) => {
                let mut parts = s.splitn(2, '+');
                BuildId {
                    sha16: parts.next().unwrap_or_default().to_string(),
                    layout_digest: parts.next().unwrap_or_default().to_string(),
                }
            }
            Some(Value::Object(b)) => BuildId {
                sha16: b
                    .get("sha16")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                layout_digest: b
                    .get("layout_digest")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            },
            _ => return Err(Error::Config("签名库缺 build_id".into())),
        };

        let anchor = parse_anchor(obj.get("anchor"), "anchor")?;
        let backup_anchor = parse_anchor(obj.get("backup_anchor"), "backup_anchor")?;
        let given_distance = obj
            .get("anchor_distance")
            .and_then(Value::as_i64)
            .ok_or_else(|| Error::Config("签名库缺 anchor_distance".into()))?;
        // 冻结引擎格式把距离存成绝对值；schema v2 存有符号值。
        let anchor_rva = parse_rva(&anchor.rva, "anchor.rva")?;
        let backup_rva = parse_rva(&backup_anchor.rva, "backup_anchor.rva")?;
        let signed_distance = i128::from(backup_rva) - i128::from(anchor_rva);
        if i128::from(given_distance.abs()) != signed_distance.abs() {
            return Err(Error::Signature(SignatureError::PatternMismatch(format!(
                "anchor_distance={given_distance} 与 backup_anchor.rva-anchor.rva={signed_distance} 不一致"
            ))));
        }
        let anchor_distance = i64::try_from(signed_distance)
            .map_err(|_| Error::Config("anchor_distance 超出 i64".into()))?;

        let symbols_value = obj
            .get("symbols")
            .and_then(Value::as_object)
            .ok_or_else(|| Error::Config("签名库缺 symbols".into()))?;
        let mut symbols = BTreeMap::new();
        for (name, sym) in symbols_value {
            let sym_obj = sym
                .as_object()
                .ok_or_else(|| Error::Config(format!("symbols.{name} 不是对象")))?;
            let rva = sym_obj
                .get("rva")
                .and_then(Value::as_str)
                .ok_or_else(|| Error::Config(format!("symbols.{name}.rva 缺失")))?
                .to_string();
            let offset = sym_obj.get("offset").and_then(Value::as_i64).unwrap_or(0);
            let pattern = pattern_text(sym_obj.get("pattern"))
                .ok_or_else(|| Error::Config(format!("symbols.{name}.pattern 非法")))?;
            let pattern_offset = sym_obj
                .get("pattern_offset")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let how = parse_how(sym_obj.get("how").and_then(Value::as_str));
            symbols.insert(
                name.clone(),
                Symbol {
                    offset,
                    rva,
                    pattern,
                    pattern_offset,
                    how,
                },
            );
        }

        let hotfixes = parse_slot_map(obj.get("hotfixes"), "hotfixes")?;
        let engine_slots = parse_slot_map(obj.get("engine_slots"), "engine_slots")?;

        let db = Self {
            format_version: obj
                .get("format_version")
                .and_then(Value::as_u64)
                .unwrap_or(FORMAT_VERSION as u64) as u32,
            definition_revision: obj
                .get("definition_revision")
                .and_then(Value::as_u64)
                .unwrap_or(DEFINITION_REVISION as u64) as u32,
            platform: obj
                .get("platform")
                .and_then(Value::as_str)
                .unwrap_or("linux-x64")
                .to_string(),
            role: obj
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or("server")
                .to_string(),
            build_id,
            anchor,
            backup_anchor,
            anchor_distance,
            symbols,
            hotfixes,
            engine_slots,
        };
        db.validate()?;
        Ok(db)
    }

    /// 从 JSON 文本装载并校验。
    pub fn from_json_str(text: &str) -> Result<Self, Error> {
        let db: Self = serde_json::from_str(text)
            .map_err(|e| Error::Config(format!("签名库 JSON 非法: {e}")))?;
        db.validate()?;
        Ok(db)
    }

    /// 校验后保存（pretty + 末尾换行，便于 diff）。
    pub fn save(&self, path: &Path) -> Result<(), Error> {
        self.validate()?;
        let mut text =
            serde_json::to_string_pretty(self).map_err(|e| Error::Config(e.to_string()))?;
        text.push('\n');
        std::fs::write(path, text)?;
        Ok(())
    }

    /// 全量校验。任何不一致都返回 Err，绝不 panic。
    pub fn validate(&self) -> Result<(), Error> {
        if self.format_version != FORMAT_VERSION {
            return Err(Error::Unsupported(format!(
                "签名库 format_version={}（只支持 {}）",
                self.format_version, FORMAT_VERSION
            )));
        }
        if self.definition_revision == 0 {
            return Err(Error::Config("definition_revision 不能为 0".into()));
        }
        require_str(&self.platform, "platform")?;
        require_str(&self.role, "role")?;

        let anchor_rva = parse_rva(&self.anchor.rva, "anchor.rva")?;
        let backup_rva = parse_rva(&self.backup_anchor.rva, "backup_anchor.rva")?;
        require_str(&self.anchor.name, "anchor.name")?;
        require_str(&self.backup_anchor.name, "backup_anchor.name")?;
        validate_pattern(&self.anchor.pattern, "anchor.pattern")?;
        validate_pattern(&self.backup_anchor.pattern, "backup_anchor.pattern")?;

        let expected_distance = i128::from(backup_rva) - i128::from(anchor_rva);
        if expected_distance != i128::from(self.anchor_distance) {
            return Err(Error::Signature(SignatureError::PatternMismatch(format!(
                "anchor_distance={} 与 backup_anchor.rva-anchor.rva={expected_distance} 不一致",
                self.anchor_distance
            ))));
        }

        for (name, sym) in &self.symbols {
            require_str(name, "symbols 名字")?;
            let rva = parse_rva(&sym.rva, &format!("symbols.{name}.rva"))?;
            let expected_offset = i128::from(rva) - i128::from(anchor_rva);
            if expected_offset != i128::from(sym.offset) {
                return Err(Error::Signature(SignatureError::PatternMismatch(format!(
                    "symbols.{name}.offset={} 与 rva-anchor.rva={expected_offset} 不一致",
                    sym.offset
                ))));
            }
            validate_pattern(&sym.pattern, &format!("symbols.{name}.pattern"))?;
        }

        for (name, hotfix) in &self.hotfixes {
            validate_slot(name, hotfix, "hotfixes")?;
        }

        for (name, slot) in &self.engine_slots {
            validate_slot(name, slot, "engine_slots")?;
        }

        Ok(())
    }

    /// `engine_slots` 条目按名字解码；找不到返回 None。
    pub fn engine_slot(&self, name: &str) -> Option<&Hotfix> {
        self.engine_slots.get(name)
    }

    /// hotfix / engine_slot 的运行期参考地址（rva 是模块内绝对 RVA）。
    pub fn resolve_engine_slot(&self, module_base: u64, name: &str) -> Option<u64> {
        let hf = self.engine_slots.get(name)?;
        let rva = parse_rva(&hf.rva, "").ok()?;
        module_base.checked_add(rva)
    }

    /// hotfix 运行期地址：`rva` 是模块内绝对 RVA。
    ///
    /// 注意：运行期真正的识别走 [`crate::hotfix::locate_hotfixes`] 的
    /// pattern + landmark 校验；本方法只用于构建期/日志里的参考地址。
    pub fn resolve_hotfix(&self, module_base: u64, name: &str) -> Option<u64> {
        let hf = self.hotfixes.get(name)?;
        let rva = parse_rva(&hf.rva, "").ok()?;
        module_base.checked_add(rva)
    }

    /// 用**模块基址** + `rva` 还原运行期地址。
    pub fn resolve(&self, module_base: u64, name: &str) -> Option<u64> {
        let sym = self.symbols.get(name)?;
        let rva = parse_rva(&sym.rva, "").ok()?;
        module_base.checked_add(rva)
    }

    /// 用 **anchor 运行期地址** + `offset` 还原运行期地址。
    pub fn resolve_from_anchor(&self, anchor_addr: u64, name: &str) -> Option<u64> {
        let sym = self.symbols.get(name)?;
        let addr = i128::from(anchor_addr) + i128::from(sym.offset);
        if addr < 0 || addr > i128::from(u64::MAX) {
            None
        } else {
            Some(addr as u64)
        }
    }
}

/// 把 baseline 冻结签名库里的 engine 段落合并进 target：
/// - `hotfixes["engine.register_debug_getsize"]`（engine hotfix）
/// - 顶层 `engine_slots` 的全部条目
///
/// target 已有的其它 hotfix（例如 io_hijack 三条）原样保留，不被 baseline 覆盖。
/// 重复调用结果稳定（幂等）。
pub fn merge_engine_entries_from_baseline(
    target_db: &Path,
    baseline: &Path,
) -> Result<(), Error> {
    let baseline_text = std::fs::read_to_string(baseline)?;
    merge_engine_entries_from_baseline_json(target_db, &baseline_text)
}

/// 同 [`merge_engine_entries_from_baseline`]，但 baseline 以已读取的 JSON 文本传入
/// （用于 `--out` 在覆盖前先保存旧内容、覆盖后再合并的调用方）。
pub fn merge_engine_entries_from_baseline_json(
    target_db: &Path,
    baseline_json: &str,
) -> Result<(), Error> {
    let target_text = std::fs::read_to_string(target_db)?;
    let merged = merge_engine_entries_text(&target_text, baseline_json)?;
    std::fs::write(target_db, merged)?;
    Ok(())
}

fn merge_engine_entries_text(target_text: &str, baseline_text: &str) -> Result<String, Error> {
    let target_value: Value = serde_json::from_str(target_text)
        .map_err(|e| Error::Config(format!("target 签名库 JSON 非法: {e}")))?;
    let baseline_value: Value = serde_json::from_str(baseline_text)
        .map_err(|e| Error::Config(format!("baseline 签名库 JSON 非法: {e}")))?;
    let mut target = target_value
        .as_object()
        .ok_or_else(|| Error::Config("target 签名库顶层不是对象".into()))?
        .clone();
    let baseline = baseline_value
        .as_object()
        .ok_or_else(|| Error::Config("baseline 签名库顶层不是对象".into()))?;

    if let Some(baseline_hotfixes) = baseline.get("hotfixes") {
        let baseline_hotfixes = baseline_hotfixes
            .as_object()
            .ok_or_else(|| Error::Config("baseline hotfixes 不是对象".into()))?;
        let engine_hotfixes: Vec<(String, Value)> = ENGINE_HOTFIX_NAMES
            .iter()
            .filter_map(|name| {
                baseline_hotfixes
                    .get(*name)
                    .map(|value| ((*name).to_string(), value.clone()))
            })
            .collect();
        if !engine_hotfixes.is_empty() {
            let hotfixes = target
                .entry("hotfixes")
                .or_insert_with(|| Value::Object(Default::default()));
            let hotfixes_obj = hotfixes
                .as_object_mut()
                .ok_or_else(|| Error::Config("target hotfixes 不是对象".into()))?;
            for (name, value) in engine_hotfixes {
                hotfixes_obj.insert(name, value);
            }
        }
    }

    if let Some(baseline_slots) = baseline.get("engine_slots") {
        let baseline_slots = baseline_slots
            .as_object()
            .ok_or_else(|| Error::Config("baseline engine_slots 不是对象".into()))?;
        if !baseline_slots.is_empty() {
            let slots = target
                .entry("engine_slots")
                .or_insert_with(|| Value::Object(Default::default()));
            let slots_obj = slots
                .as_object_mut()
                .ok_or_else(|| Error::Config("target engine_slots 不是对象".into()))?;
            for (name, value) in baseline_slots {
                slots_obj.insert(name.clone(), value.clone());
            }
        }
    }

    let text = serde_json::to_string_pretty(&Value::Object(target))
        .map_err(|e| Error::Config(format!("签名库序列化失败: {e}")))?;
    // 输出必须仍是可装载的冻结签名 JSON。
    SignatureDb::from_frozen_json_str(&text)?;
    Ok(format!("{text}\n"))
}

fn parse_slot_map(
    value: Option<&serde_json::Value>,
    field: &str,
) -> Result<BTreeMap<String, Hotfix>, Error> {
    let mut out = BTreeMap::new();
    let Some(value) = value else {
        return Ok(out);
    };
    let value = value
        .as_object()
        .ok_or_else(|| Error::Config(format!("{field} 不是对象")))?;
    for (name, hf) in value {
        let hf_obj = hf
            .as_object()
            .ok_or_else(|| Error::Config(format!("{field}.{name} 不是对象")))?;
        let rva = hf_obj
            .get("rva")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::Config(format!("{field}.{name}.rva 缺失")))?
            .to_string();
        let pattern = pattern_text(hf_obj.get("pattern"))
            .ok_or_else(|| Error::Config(format!("{field}.{name}.pattern 非法")))?;
        let pattern_offset = hf_obj
            .get("pattern_offset")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let how = hf_obj
            .get("how")
            .and_then(Value::as_str)
            .map(|s| parse_how(Some(s)))
            .unwrap_or(How::Landmark);
        out.insert(
            name.clone(),
            Hotfix {
                rva,
                pattern,
                pattern_offset,
                how,
            },
        );
    }
    Ok(out)
}

fn validate_slot(name: &str, hotfix: &Hotfix, field: &str) -> Result<(), Error> {
    require_str(name, &format!("{field} 名字"))?;
    parse_rva(&hotfix.rva, &format!("{field}.{name}.rva"))?;
    validate_pattern(&hotfix.pattern, &format!("{field}.{name}.pattern"))?;
    Ok(())
}

fn require_str(value: &str, what: &str) -> Result<(), Error> {
    if value.trim().is_empty() {
        Err(Error::Config(format!("{what} 不能为空")))
    } else {
        Ok(())
    }
}

fn parse_anchor(value: Option<&serde_json::Value>, field: &str) -> Result<Anchor, Error> {
    let obj = value
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| Error::Config(format!("签名库缺 {field}")))?;
    Ok(Anchor {
        name: obj
            .get("name")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| Error::Config(format!("{field}.name 缺失")))?
            .to_string(),
        rva: obj
            .get("rva")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| Error::Config(format!("{field}.rva 缺失")))?
            .to_string(),
        pattern: pattern_text(obj.get("pattern"))
            .ok_or_else(|| Error::Config(format!("{field}.pattern 非法")))?,
    })
}

fn pattern_text(value: Option<&serde_json::Value>) -> Option<String> {
    let value = value?;
    if let Some(text) = value.as_str() {
        return Some(text.to_string());
    }
    let array = value.as_array()?;
    let mut tokens = Vec::with_capacity(array.len());
    for item in array {
        if let Some(byte) = item.as_u64() {
            tokens.push(format!("{byte:02x}"));
            continue;
        }
        let pair = item.as_array()?;
        let byte = pair.first()?.as_u64()? as u8;
        let wildcard = pair
            .get(1)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        tokens.push(if wildcard {
            "??".to_string()
        } else {
            format!("{byte:02x}")
        });
    }
    Some(tokens.join(" "))
}

fn parse_how(value: Option<&str>) -> How {
    match value.unwrap_or_default().to_ascii_lowercase().as_str() {
        "landmark" => How::Landmark,
        "callgraph" => How::Callgraph,
        "manual" => How::Manual,
        "internal" => How::Internal,
        // 冻结引擎格式的 L1/L2/L3 都是可直接用的地址线索。
        _ => How::Pattern,
    }
}

fn validate_pattern(text: &str, what: &str) -> Result<(), Error> {
    Pattern::parse(text).map(|_| ()).map_err(|e| match e {
        Error::Signature(SignatureError::PatternMismatch(msg)) => {
            Error::Signature(SignatureError::PatternMismatch(format!("{what}: {msg}")))
        }
        other => other,
    })
}

/// 解析 `0x` 前缀的十六进制 RVA；允许 `_` 分隔。
fn parse_rva(text: &str, what: &str) -> Result<u64, Error> {
    let trimmed = text.trim();
    let hex = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .ok_or_else(|| Error::Config(format!("{what} 必须是 `0x` 前缀十六进制: `{text}`")))?;
    let cleaned: String = hex.chars().filter(|c| *c != '_').collect();
    u64::from_str_radix(&cleaned, 16)
        .map_err(|e| Error::Config(format!("{what} 不是合法十六进制 `{text}`: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_db() -> SignatureDb {
        let anchor_rva = 0x10_0000u64;
        let pcall_rva = 0x10_1000u64;
        let mut symbols = BTreeMap::new();
        symbols.insert(
            "lua_newstate".into(),
            Symbol {
                offset: 0,
                rva: format!("0x{anchor_rva:x}"),
                pattern: "48 8b 05 ?? ?? ?? ?? e9".into(),
                pattern_offset: 0,
                how: How::Landmark,
            },
        );
        symbols.insert(
            "lua_pcall".into(),
            Symbol {
                offset: i64::try_from(pcall_rva - anchor_rva).unwrap(),
                rva: format!("0x{pcall_rva:x}"),
                pattern: "41 54 49 89 d4".into(),
                pattern_offset: 2,
                how: How::Pattern,
            },
        );
        SignatureDb {
            format_version: FORMAT_VERSION,
            definition_revision: DEFINITION_REVISION,
            platform: "linux-x64".into(),
            role: "server".into(),
            build_id: BuildId {
                sha16: "0123456789abcdef".into(),
                layout_digest: "feedface".into(),
            },
            anchor: Anchor {
                name: "lua_newstate".into(),
                rva: format!("0x{anchor_rva:x}"),
                pattern: "48 8b 05 ?? ?? ?? ?? e9".into(),
            },
            backup_anchor: Anchor {
                name: "lua_pcall".into(),
                rva: format!("0x{pcall_rva:x}"),
                pattern: "41 54 49 89 d4".into(),
            },
            anchor_distance: i64::try_from(pcall_rva - anchor_rva).unwrap(),
            symbols,
            hotfixes: BTreeMap::new(),
            engine_slots: BTreeMap::new(),
        }
    }

    #[test]
    fn schema_v2_roundtrip() {
        let db = sample_db();
        let json = serde_json::to_string(&db).expect("serialize");
        let back = SignatureDb::from_json_str(&json).expect("deserialize + validate");
        assert_eq!(back, db);
        assert_eq!(back.format_version, 2);
        assert_eq!(back.symbols["lua_pcall"].how, How::Pattern);
    }

    #[test]
    fn save_and_load_roundtrip_on_disk() {
        let db = sample_db();
        let path = std::env::temp_dir().join(format!(
            "dstjit-sig-v2-{}-{:?}.json",
            std::process::id(),
            std::thread::current().id()
        ));
        db.save(&path).expect("save");
        let back = SignatureDb::load(&path).expect("load");
        assert_eq!(back, db);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn unknown_format_version_is_err() {
        let mut value = serde_json::to_value(sample_db()).unwrap();
        value["format_version"] = serde_json::json!(1);
        let err = SignatureDb::from_json_str(&value.to_string()).unwrap_err();
        assert!(matches!(err, Error::Unsupported(_)), "got {err:?}");
    }

    #[test]
    fn missing_field_is_err() {
        let mut value = serde_json::to_value(sample_db()).unwrap();
        value.as_object_mut().unwrap().remove("backup_anchor");
        let err = SignatureDb::from_json_str(&value.to_string()).unwrap_err();
        assert!(matches!(err, Error::Config(_)), "got {err:?}");
    }

    #[test]
    fn missing_symbol_field_is_err() {
        let mut value = serde_json::to_value(sample_db()).unwrap();
        value["symbols"]["lua_pcall"]
            .as_object_mut()
            .unwrap()
            .remove("pattern_offset");
        let err = SignatureDb::from_json_str(&value.to_string()).unwrap_err();
        assert!(matches!(err, Error::Config(_)), "got {err:?}");
    }

    #[test]
    fn offset_mismatch_with_anchor_is_err() {
        let mut db = sample_db();
        db.symbols.get_mut("lua_pcall").unwrap().offset += 1;
        let err = db.validate().unwrap_err();
        assert!(
            matches!(err, Error::Signature(SignatureError::PatternMismatch(_))),
            "got {err:?}"
        );
    }

    #[test]
    fn anchor_distance_mismatch_is_err() {
        let mut db = sample_db();
        db.anchor_distance += 8;
        assert!(db.validate().is_err());
    }

    #[test]
    fn frozen_engine_format_loads() {
        let json = r#"{
          "format_version": 2,
          "definition_revision": 1,
          "platform": "linux-x64",
          "role": "server",
          "build_id": "17fdacd3f5f6601f+5facc560261f32f8",
          "anchor": {"name":"lua_newstate","rva":"0x1000","pattern":[[144,false],[144,false]]},
          "backup_anchor": {"name":"lua_pcall","rva":"0xff0","pattern":"90 90"},
          "anchor_distance": 16,
          "symbols": {
            "lua_x": {"offset":16,"rva":"0x1010","pattern":[[200,false],[0,true]],"pattern_offset":0,"how":"L1"}
          }
        }"#;
        let db = SignatureDb::from_frozen_json_str(json).expect("frozen format");
        assert_eq!(db.build_id.sha16, "17fdacd3f5f6601f");
        assert_eq!(db.build_id.layout_digest, "5facc560261f32f8");
        assert_eq!(db.anchor.pattern, "90 90");
        assert_eq!(db.symbols["lua_x"].pattern, "c8 ??");
        assert_eq!(db.symbols["lua_x"].how, How::Pattern);
        assert_eq!(
            db.anchor_distance, -16,
            "absolute engine distance normalized"
        );
    }

    #[test]
    fn resolve_uses_rva_or_offset() {
        let db = sample_db();
        let module_base = 0x40_0000u64;
        assert_eq!(
            db.resolve(module_base, "lua_newstate"),
            Some(module_base + 0x10_0000)
        );
        assert_eq!(
            db.resolve_from_anchor(module_base + 0x10_0000, "lua_pcall"),
            Some(module_base + 0x10_1000)
        );
        assert_eq!(db.resolve(module_base, "nope"), None);
    }

    #[test]
    fn hotfix_roundtrip_and_reference_resolution() {
        let mut db = sample_db();
        db.hotfixes.insert(
            "engine.register_debug_getsize".into(),
            Hotfix {
                rva: "0x1c8960".into(),
                pattern: "f3 0f 1e fa 55 48 8d 15 ?? ?? ?? ?? 90".into(),
                pattern_offset: 0,
                how: How::Landmark,
            },
        );
        assert_eq!(db.validate(), Ok(()));
        let json = serde_json::to_string(&db).expect("serialize");
        let back = SignatureDb::from_json_str(&json).expect("deserialize + validate");
        assert_eq!(back.hotfixes, db.hotfixes);
        assert_eq!(
            back.resolve_hotfix(0x40_0000, "engine.register_debug_getsize"),
            Some(0x40_0000 + 0x1c8960)
        );
    }

    #[test]
    fn hotfix_bad_rva_or_pattern_is_err() {
        let mut db = sample_db();
        db.hotfixes.insert(
            "engine.register_debug_getsize".into(),
            Hotfix {
                rva: "1c8960".into(),
                pattern: "90 90".into(),
                pattern_offset: 0,
                how: How::Landmark,
            },
        );
        let err = db.validate().unwrap_err();
        assert!(matches!(err, Error::Config(_)), "got {err:?}");

        db.hotfixes
            .get_mut("engine.register_debug_getsize")
            .unwrap()
            .rva = "0x1c8960".into();
        db.hotfixes
            .get_mut("engine.register_debug_getsize")
            .unwrap()
            .pattern = "zz".into();
        let err = db.validate().unwrap_err();
        assert!(
            matches!(err, Error::Signature(SignatureError::PatternMismatch(_))),
            "got {err:?}"
        );
    }

    #[test]
    fn frozen_hotfixes_section_loads_with_landmark_how() {
        let json = r#"{
          "format_version": 2,
          "definition_revision": 1,
          "platform": "linux-x64",
          "role": "server",
          "build_id": "17fdacd3f5f6601f+5facc560261f32f8",
          "anchor": {"name":"lua_newstate","rva":"0x1000","pattern":"90 90"},
          "backup_anchor": {"name":"lua_pcall","rva":"0xff0","pattern":"90 90"},
          "anchor_distance": 16,
          "symbols": {},
          "hotfixes": {
            "engine.register_debug_getsize": {
              "rva": "0x2000",
              "pattern": [[243,false],[15,false],[30,false],[250,false],[200,true]],
              "pattern_offset": 0,
              "how": "landmark"
            }
          }
        }"#;
        let db = SignatureDb::from_frozen_json_str(json).expect("frozen + hotfixes");
        let hf = &db.hotfixes["engine.register_debug_getsize"];
        assert_eq!(hf.rva, "0x2000");
        assert_eq!(hf.pattern, "f3 0f 1e fa ??");
        assert_eq!(hf.how, How::Landmark);
    }

    fn frozen_fixture(hotfixes: Value, engine_slots: Option<Value>) -> Value {
        let mut value = serde_json::json!({
          "format_version": 2,
          "definition_revision": 1,
          "platform": "linux-x64",
          "role": "server",
          "build_id": "17fdacd3f5f6601f+5facc560261f32f8",
          "anchor": {"name":"lua_newstate","rva":"0x1000","pattern":"90 90"},
          "backup_anchor": {"name":"lua_pcall","rva":"0xff0","pattern":"90 90"},
          "anchor_distance": 16,
          "symbols": {},
          "hotfixes": hotfixes
        });
        if let Some(slots) = engine_slots {
            value["engine_slots"] = slots;
        }
        value
    }

    fn merge_temp_dir(label: &str) -> std::path::PathBuf {
        let thread = std::thread::current()
            .name()
            .unwrap_or("test")
            .replace("::", "-");
        let dir = std::env::temp_dir().join(format!(
            "dstjit-sig-merge-{label}-{}-{thread}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn merge_engine_entries_preserves_io_hijack_and_is_idempotent() {
        let dir = merge_temp_dir("engine");
        let target_path = dir.join("target.json");
        let baseline_path = dir.join("baseline.json");

        let target_json = frozen_fixture(
            serde_json::json!({
              "injector.scripts_zip": {
                "rva": "0x5300", "pattern": "90 90", "pattern_offset": 0, "how": "landmark"
              },
              "lua.kleiloadlua_cfunc": {
                "rva": "0x1c6000", "pattern": "90 90", "pattern_offset": 0, "how": "landmark"
              },
              "lua.require_cfunc": {
                "rva": "0x43a000", "pattern": "90 90", "pattern_offset": 0, "how": "landmark"
              }
            }),
            Some(serde_json::json!({
              "target.only_slot": {
                "rva": "0x100", "pattern": "90 90", "pattern_offset": 0, "how": "landmark"
              }
            })),
        );
        let baseline_json = frozen_fixture(
            serde_json::json!({
              "engine.register_debug_getsize": {
                "rva": "0x1c8960",
                "pattern": "f3 0f 1e fa 55 48 8d 15 ?? ?? ?? ?? 90",
                "pattern_offset": 0,
                "how": "landmark"
              },
              "injector.scripts_zip": {
                "rva": "0x999999", "pattern": "cc", "pattern_offset": 0, "how": "landmark"
              },
              "lua.require_cfunc": {
                "rva": "0x888888", "pattern": "cc", "pattern_offset": 0, "how": "landmark"
              }
            }),
            Some(serde_json::json!({
              "core.vm.execution_error": {
                "rva": "0x423b30",
                "pattern": "f3 0f 1e fa 48 83 3d ?? ?? ?? ?? 00",
                "pattern_offset": 0,
                "how": "landmark"
              },
              "core.vm.other": {
                "rva": "0x423c00",
                "pattern": "90 90",
                "pattern_offset": 0,
                "how": "landmark"
              }
            })),
        );
        std::fs::write(&target_path, target_json.to_string()).expect("write target");
        std::fs::write(&baseline_path, baseline_json.to_string()).expect("write baseline");

        merge_engine_entries_from_baseline(&target_path, &baseline_path).expect("first merge");
        let first = std::fs::read_to_string(&target_path).expect("read merged");
        let merged: Value = serde_json::from_str(&first).expect("parse merged");

        assert_eq!(
            merged["hotfixes"]["engine.register_debug_getsize"],
            baseline_json["hotfixes"]["engine.register_debug_getsize"]
        );
        for name in [
            "injector.scripts_zip",
            "lua.kleiloadlua_cfunc",
            "lua.require_cfunc",
        ] {
            assert_eq!(
                merged["hotfixes"][name], target_json["hotfixes"][name],
                "target io_hijack {name} must be preserved"
            );
        }
        assert!(
            merged["hotfixes"].get("lua.require_cfunc")
                != baseline_json["hotfixes"].get("lua.require_cfunc"),
            "baseline io_hijack must not override target"
        );
        assert_eq!(
            merged["engine_slots"]["core.vm.execution_error"],
            baseline_json["engine_slots"]["core.vm.execution_error"]
        );
        assert_eq!(
            merged["engine_slots"]["core.vm.other"],
            baseline_json["engine_slots"]["core.vm.other"]
        );
        assert_eq!(
            merged["engine_slots"]["target.only_slot"],
            target_json["engine_slots"]["target.only_slot"]
        );
        SignatureDb::from_frozen_json_str(&first).expect("merged output is valid frozen JSON");

        merge_engine_entries_from_baseline(&target_path, &baseline_path).expect("second merge");
        let second = std::fs::read_to_string(&target_path).expect("read merged again");
        assert_eq!(first, second, "repeated merge must be byte-identical");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_engine_entries_rejects_invalid_baseline_json() {
        let dir = merge_temp_dir("invalid");
        let target_path = dir.join("target.json");
        let baseline_path = dir.join("baseline.json");
        let target_json = frozen_fixture(serde_json::json!({}), None);
        std::fs::write(&target_path, target_json.to_string()).expect("write target");
        std::fs::write(&baseline_path, "{not-json").expect("write baseline");

        let err =
            merge_engine_entries_from_baseline(&target_path, &baseline_path).unwrap_err();
        assert!(matches!(err, Error::Config(_)), "got {err:?}");
        let after = std::fs::read_to_string(&target_path).expect("read target");
        assert_eq!(
            after,
            target_json.to_string(),
            "invalid baseline must not modify target"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
