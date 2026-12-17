//! 结构化日志解析：只解析本次运行，增量读取，按阶段/步骤/错误聚合输出。
//!
//! 解析状态在 serve 进程内按日志路径缓存；每次请求只读取新增字节，单次最多
//! 处理 [`MAX_BYTES_PER_REQUEST`]，未消化完通过 `file.has_more` 提示下次继续。

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::serve::console::console_cluster;
use crate::serve::error::ApiError;
use crate::serve::state::AppState;

const MAX_BYTES_PER_REQUEST: u64 = 8 * 1024 * 1024;
const READ_CHUNK: usize = 64 * 1024;
const MAX_SAMPLE_LINES: usize = 12;
const MAX_SAMPLE_BYTES: usize = 4 * 1024;
const MAX_ERRORS_PER_STEP: usize = 256;
const MAX_RANGE_LINE_BYTES: usize = 1024 * 1024;

const STAGE_IDS: [&str; 6] = [
    "boot",
    "mods_index",
    "mods_load",
    "world_load",
    "worldgen",
    "runtime",
];
const STAGE_TITLES: [&str; 6] = [
    "启动",
    "模组索引",
    "加载模组",
    "加载世界",
    "生成世界",
    "运行中",
];
const MODS_INDEX: usize = 1;
const MODS_LOAD: usize = 2;
const WORLD_LOAD: usize = 3;
const WORLDGEN: usize = 4;
const RUNTIME: usize = 5;

#[derive(Default)]
pub struct LogStructCache {
    inner: Mutex<HashMap<PathBuf, FileState>>,
}

impl LogStructCache {
    pub fn new() -> Self {
        Self::default()
    }
}
struct FileState {
    inode: u64,
    size: u64,
    offset: u64,
    line_no: u64,
    run: RunState,
}

impl FileState {
    fn fresh(inode: u64) -> Self {
        Self {
            inode,
            size: 0,
            offset: 0,
            line_no: 0,
            run: RunState::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Pending,
    Running,
    Ok,
    Warn,
    Error,
    Skipped,
    Disabled,
    Stopped,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Ok => "ok",
            Self::Warn => "warn",
            Self::Error => "error",
            Self::Skipped => "skipped",
            Self::Disabled => "disabled",
            Self::Stopped => "stopped",
        }
    }

    fn terminal(self) -> bool {
        matches!(
            self,
            Self::Ok | Self::Warn | Self::Error | Self::Skipped | Self::Disabled | Self::Stopped
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Phase,
    Mod,
    ModWorldgenMain,
    ModMain,
    ModImport,
    #[allow(dead_code)]
    Hook,
    World,
    Error,
    Other,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Phase => "phase",
            Self::Mod => "mod",
            Self::ModWorldgenMain => "modworldgenmain",
            Self::ModMain => "modmain",
            Self::ModImport => "modimport",
            Self::Hook => "hook",
            Self::World => "world",
            Self::Error => "error",
            Self::Other => "other",
        }
    }
}

#[derive(Clone, Default)]
struct Target {
    workshop: Option<String>,
    name: Option<String>,
    path: Option<String>,
    hook: Option<String>,
}

impl Target {
    fn to_json(&self) -> Value {
        json!({
            "workshop": &self.workshop,
            "name": &self.name,
            "path": &self.path,
            "hook": &self.hook,
        })
    }
}

#[derive(Clone)]
struct ErrorAgg {
    key: String,
    message: String,
    count: u64,
    first_ts: Option<String>,
    last_ts: Option<String>,
    first_line: u64,
    last_line: u64,
    sample_lines: Vec<String>,
    sample_bytes: usize,
    frame: Option<String>,
}

impl ErrorAgg {
    fn to_json(&self) -> Value {
        json!({
            "message": &self.message,
            "count": self.count,
            "first_ts": &self.first_ts,
            "last_ts": &self.last_ts,
            "first_line": self.first_line,
            "last_line": self.last_line,
            "sample_lines": &self.sample_lines,
        })
    }

    fn push_sample(&mut self, line: &str) {
        if self.sample_lines.len() >= MAX_SAMPLE_LINES {
            return;
        }
        let remaining = MAX_SAMPLE_BYTES.saturating_sub(self.sample_bytes);
        if remaining == 0 {
            return;
        }
        if self.sample_lines.last().is_some_and(|last| last == line) {
            return;
        }
        let piece = truncate_bytes(line, remaining);
        if piece.is_empty() {
            return;
        }
        self.sample_bytes += piece.len();
        self.sample_lines.push(piece.to_string());
    }
}

#[derive(Clone)]
struct Step {
    id: String,
    parent_id: Option<String>,
    kind: Kind,
    title: String,
    target: Target,
    status: Status,
    started_at: Option<String>,
    ended_at: Option<String>,
    line_range: [u64; 2],
    count: u64,
    children: Vec<Step>,
    errors: Vec<ErrorAgg>,
}

impl Step {
    fn new(
        id: impl Into<String>,
        parent_id: Option<String>,
        kind: Kind,
        title: impl Into<String>,
        target: Target,
        status: Status,
        ts: Option<String>,
        line_no: u64,
    ) -> Self {
        Self {
            id: id.into(),
            parent_id,
            kind,
            title: title.into(),
            target,
            status,
            started_at: ts,
            ended_at: None,
            line_range: [line_no, line_no],
            count: 1,
            children: Vec::new(),
            errors: Vec::new(),
        }
    }

    fn note_line(&mut self, line_no: u64) {
        if self.line_range[0] == 0 {
            self.line_range = [line_no, line_no];
        } else if line_no < self.line_range[0] {
            self.line_range[0] = line_no;
        } else if line_no > self.line_range[1] {
            self.line_range[1] = line_no;
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "id": &self.id,
            "parent_id": &self.parent_id,
            "kind": self.kind.as_str(),
            "title": &self.title,
            "target": self.target.to_json(),
            "status": self.status.as_str(),
            "started_at": &self.started_at,
            "ended_at": &self.ended_at,
            "line_range": [self.line_range[0], self.line_range[1]],
            "count": self.count,
            "children": self.children.iter().map(Self::to_json).collect::<Vec<_>>(),
            "errors": self.errors.iter().map(ErrorAgg::to_json).collect::<Vec<_>>(),
        })
    }
}

#[derive(Clone)]
struct Stage {
    id: &'static str,
    title: &'static str,
    status: Status,
    started_at: Option<String>,
    ended_at: Option<String>,
    line_range: [u64; 2],
    line_count: u64,
    steps: Vec<Step>,
}

impl Stage {
    fn new(idx: usize) -> Self {
        Self {
            id: STAGE_IDS[idx],
            title: STAGE_TITLES[idx],
            status: Status::Pending,
            started_at: None,
            ended_at: None,
            line_range: [0, 0],
            line_count: 0,
            steps: Vec::new(),
        }
    }

    fn note_range(&mut self, line_no: u64) {
        if self.line_range[0] == 0 {
            self.line_range = [line_no, line_no];
        } else if line_no < self.line_range[0] {
            self.line_range[0] = line_no;
        } else if line_no > self.line_range[1] {
            self.line_range[1] = line_no;
        }
    }

    fn cover_line(&mut self, line_no: u64) {
        self.note_range(line_no);
    }

    fn to_json(&self) -> Value {
        let ok = self.steps.iter().filter(|s| s.status == Status::Ok).count();
        let warn = self.steps.iter().filter(|s| s.status == Status::Warn).count();
        let error = self
            .steps
            .iter()
            .filter(|s| s.status == Status::Error)
            .count();
        json!({
            "id": self.id,
            "title": self.title,
            "status": self.status.as_str(),
            "started_at": &self.started_at,
            "ended_at": &self.ended_at,
            "line_range": [self.line_range[0], self.line_range[1]],
            "summary": {
                "steps": self.steps.len(),
                "ok": ok,
                "warn": warn,
                "error": error,
                "lines": self.line_count,
            },
            "steps": self.steps.iter().map(Step::to_json).collect::<Vec<_>>(),
        })
    }
}

#[derive(Clone, Copy)]
enum PendingTarget {
    Mod(usize),
    StageError(usize, usize),
}

struct PendingError {
    target: PendingTarget,
    error_idx: usize,
    mod_key: String,
    normalized: String,
    frame: Option<String>,
}

struct RunState {
    stages: [Stage; 6],
    current_stage: usize,
    started: bool,
    saw_header: bool,
    saw_starting_up: bool,
    current_mod: Option<String>,
    pending: Option<PendingError>,
}

impl RunState {
    fn new() -> Self {
        Self {
            stages: std::array::from_fn(Stage::new),
            current_stage: 0,
            started: false,
            saw_header: false,
            saw_starting_up: false,
            current_mod: None,
            pending: None,
        }
    }

    fn has_content(&self) -> bool {
        self.started
            || self
                .stages
                .iter()
                .any(|stage| stage.line_count > 0 || !stage.steps.is_empty())
    }

    fn start_boot(&mut self, ts: Option<String>, line_no: u64) {
        let boot = &mut self.stages[0];
        if boot.status == Status::Pending {
            boot.status = Status::Running;
            boot.started_at = ts;
            boot.line_range = [line_no, line_no];
        }
        self.current_stage = 0;
    }

    fn advance_to(&mut self, target: usize, ts: &Option<String>, line_no: u64) {
        if target <= self.current_stage {
            return;
        }
        let from = self.current_stage;
        for idx in from..target {
            let stage = &mut self.stages[idx];
            if stage.status == Status::Pending {
                stage.status = Status::Skipped;
                stage.ended_at = ts.clone();
            } else if stage.status == Status::Running {
                stage.status = Status::Ok;
                if stage.ended_at.is_none() {
                    stage.ended_at = ts.clone();
                }
            }
            for step in &mut stage.steps {
                if step.kind != Kind::Mod && step.status == Status::Running {
                    step.status = Status::Ok;
                    if step.ended_at.is_none() {
                        step.ended_at = ts.clone();
                    }
                }
            }
        }
        self.current_stage = target;
        let stage = &mut self.stages[target];
        if stage.status == Status::Pending {
            stage.status = Status::Running;
            stage.started_at = ts.clone();
            if stage.line_range[0] == 0 {
                stage.line_range = [line_no, line_no];
            }
        }
    }

    fn record_current(&mut self, ts: Option<String>, line_no: u64) {
        let idx = self.current_stage;
        let stage = &mut self.stages[idx];
        stage.line_count += 1;
        stage.note_range(line_no);
        if stage.started_at.is_none() {
            stage.started_at = ts;
        }
        if stage.status == Status::Pending {
            stage.status = Status::Running;
        }
    }

    fn escalate_stage(&mut self, idx: usize, status: Status) {
        let stage = &mut self.stages[idx];
        if stage.status != Status::Stopped {
            stage.status = status;
        }
    }

    fn feed_line(&mut self, line_no: u64, raw: &str) -> bool {
        let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
        let raw = raw.trim_end_matches(['\r', '\n']);
        let parts = parse_prefix(raw);

        if is_run_header(raw) {
            let did_reset = self.has_content();
            if did_reset {
                *self = RunState::new();
            }
            self.started = true;
            self.saw_header = true;
            self.start_boot(parts.ts.clone(), line_no);
            self.record_current(parts.ts.clone(), line_no);
            return did_reset;
        }

        let trimmed = parts.content.trim();
        if trimmed == "Starting Up" {
            let new_run = self.saw_starting_up
                || self.current_stage > 0
                || self.stages.iter().skip(1).any(|s| s.line_count > 0);
            if new_run {
                *self = RunState::new();
            }
            self.started = true;
            self.saw_starting_up = true;
            if self.stages[0].status == Status::Pending {
                self.start_boot(parts.ts.clone(), line_no);
            }
            self.record_current(parts.ts.clone(), line_no);
            return new_run;
        }

        if !self.started {
            self.started = true;
            self.start_boot(parts.ts.clone(), line_no);
        }

        if self.pending.is_some() {
            let stack_like = !parts.has_timestamp
                || is_stack_continuation(&parts.content)
                || trimmed.is_empty();
            if stack_like {
                self.attach_stack_line(raw, &parts.content, &parts.ts, line_no);
                self.record_current(parts.ts.clone(), line_no);
                return false;
            }
            self.pending = None;
        }

        let stage_pending = self.stages[self.current_stage].status == Status::Pending;
        if stage_pending {
            self.stages[self.current_stage].status = Status::Running;
            if self.stages[self.current_stage].started_at.is_none() {
                self.stages[self.current_stage].started_at = parts.ts.clone();
            }
        }

        // 宿主 shim 日志（仅 host 前缀带 level）。
        if parts.level.is_some()
            && let Some(key) = host_key(trimmed)
        {
            if key != "tick-probe" && self.current_stage == 0 && self.stages[0].status == Status::Pending
            {
                self.start_boot(parts.ts.clone(), line_no);
            }
            if is_error_level(parts.level.as_deref()) {
                let idx = self.current_stage;
                self.escalate_stage(idx, Status::Error);
            }
            self.record_current(parts.ts.clone(), line_no);
            return false;
        }

        // 世界生成完成：结束 world_load / worldgen，进入 runtime。
        if trimmed.contains("World generated") {
            if self.current_stage < WORLDGEN {
                self.advance_to(WORLDGEN, &parts.ts, line_no);
            }
            self.finalize_mods(&parts.ts);
            self.finish_world_step(&parts.ts);
            self.upsert_stage_step(
                WORLDGEN,
                "worldgen:generated",
                Kind::World,
                truncate_bytes(trimmed, 240).to_string(),
                Target::default(),
                Status::Ok,
                &parts.ts,
                line_no,
            );
            self.stages[WORLDGEN].status = Status::Ok;
            if self.stages[WORLDGEN].ended_at.is_none() {
                self.stages[WORLDGEN].ended_at = parts.ts.clone();
            }
            self.record_current(parts.ts.clone(), line_no);
            if self.stages[WORLD_LOAD].status == Status::Running {
                self.stages[WORLD_LOAD].status = Status::Ok;
                if self.stages[WORLD_LOAD].ended_at.is_none() {
                    self.stages[WORLD_LOAD].ended_at = parts.ts.clone();
                }
            }
            self.current_stage = RUNTIME;
            if self.stages[RUNTIME].status == Status::Pending {
                self.stages[RUNTIME].status = Status::Running;
                self.stages[RUNTIME].started_at = parts.ts.clone();
                self.stages[RUNTIME].line_range = [line_no, line_no];
            }
            return false;
        }

        // 加载世界。
        if let Some(path) = trimmed.strip_prefix("Loading world:") {
            if self.current_stage < WORLD_LOAD {
                self.advance_to(WORLD_LOAD, &parts.ts, line_no);
            }
            self.finalize_mods(&parts.ts);
            self.apply_mods_load_status();
            let path = path.trim();
            let target = Target {
                path: Some(path.to_string()),
                ..Target::default()
            };
            self.upsert_stage_step(
                WORLD_LOAD,
                "world",
                Kind::World,
                format!("Loading world: {path}"),
                target,
                Status::Running,
                &parts.ts,
                line_no,
            );
            self.record_current(parts.ts.clone(), line_no);
            return false;
        }

        // 显式 worldgen 开始标记。
        if trimmed.starts_with("Generating world") || trimmed.contains("World generation") {
            if self.current_stage < WORLDGEN {
                self.advance_to(WORLDGEN, &parts.ts, line_no);
            }
            self.upsert_stage_step(
                WORLDGEN,
                "worldgen:generate",
                Kind::World,
                truncate_bytes(trimmed, 240).to_string(),
                Target::default(),
                Status::Running,
                &parts.ts,
                line_no,
            );
            self.record_current(parts.ts.clone(), line_no);
            return false;
        }

        // 停服。
        if trimmed.contains("Shutting down") || trimmed.starts_with("Shutdown") {
            let idx = self.current_stage;
            self.stages[idx].status = Status::Stopped;
            if self.stages[idx].ended_at.is_none() {
                self.stages[idx].ended_at = parts.ts.clone();
            }
            self.record_current(parts.ts.clone(), line_no);
            return false;
        }

        // MOD ERROR。
        if let Some(pos) = trimmed.find("MOD ERROR") {
            let after = &trimmed[pos..];
            if let Some((id, name)) = parse_workshop(after).or_else(|| {
                self.current_mod
                    .as_deref()
                    .map(|id| (id.to_string(), None))
            }) {
                self.add_mod_error(&id, name.as_deref(), None, trimmed, &parts.ts, line_no, raw);
                return false;
            }
            self.add_generic_error(trimmed, &parts.ts, line_no, raw);
            return false;
        }

        // error calling <Hook> in mod workshop-X (name): message。
        if let Some(rest) = trimmed.strip_prefix("error calling ")
            && let Some(mod_pos) = rest.find(" in mod ")
        {
            let hook = rest[..mod_pos].trim();
            let after = &rest[mod_pos + " in mod ".len()..];
            if let Some((id, name)) = parse_workshop(after).or_else(|| {
                self.current_mod
                    .as_deref()
                    .map(|id| (id.to_string(), None))
            }) {
                self.add_mod_error(
                    &id,
                    name.as_deref(),
                    Some(hook),
                    trimmed,
                    &parts.ts,
                    line_no,
                    raw,
                );
                return false;
            }
            self.add_generic_error(trimmed, &parts.ts, line_no, raw);
            return false;
        }

        // Disabling workshop-X ...：聚合到该 mod，不产生新 step。
        if trimmed.starts_with("Disabling workshop-") {
            if let Some((id, name)) = parse_workshop(trimmed) {
                self.add_disabling(&id, name.as_deref(), trimmed, &parts.ts, line_no, raw);
                return false;
            }
        }

        // 通用引擎错误（含 LUA ERROR / stack traceback / 缺失 prefab）。
        if trimmed.starts_with("LUA ERROR")
            || (trimmed.starts_with("[string ") && trimmed.contains("]:"))
            || trimmed.starts_with("Can't find prefab ")
            || trimmed.starts_with("attempt to ")
        {
            self.add_generic_error(trimmed, &parts.ts, line_no, raw);
            return false;
        }
        if trimmed.contains("stack traceback") {
            self.record_current(parts.ts.clone(), line_no);
            return false;
        }

        // modimport。
        if let Some(rest) = trimmed.strip_prefix("modimport:") {
            if self.current_stage < MODS_LOAD {
                self.advance_to(MODS_LOAD, &parts.ts, line_no);
            }
            let raw_path = rest.trim();
            let (id, path) = if let Some((id, _)) = parse_workshop(raw_path) {
                let display = readable_modimport_path(&id, raw_path);
                (Some(id), display)
            } else if let Some(id) = self.current_mod.clone() {
                (Some(id.clone()), readable_modimport_path(&id, raw_path))
            } else {
                (None, raw_path.to_string())
            };
            let mod_idx = match id {
                Some(id) => Some(self.find_or_create_mod(&id, None, &parts.ts, line_no)),
                None => None,
            };
            if let Some(mod_idx) = mod_idx {
                let title = format!("modimport: {path}");
                let child_id = format!("import:{path}");
                self.upsert_mod_child(
                    mod_idx,
                    Kind::ModImport,
                    &child_id,
                    title,
                    Some(path),
                    Status::Ok,
                    &parts.ts,
                    line_no,
                );
            }
            self.record_current(parts.ts.clone(), line_no);
            return false;
        }

        // 模组加载：Mod: workshop-X ... Loading modworldgenmain.lua / Skipping / Loading modmain.lua。
        if trimmed.starts_with("Mod:")
            || trimmed.contains("Loading modworldgenmain.lua")
            || trimmed.contains("Mod had no modworldgenmain.lua")
            || trimmed.contains("Loading modmain.lua")
        {
            if self.current_stage < MODS_LOAD {
                self.advance_to(MODS_LOAD, &parts.ts, line_no);
            }
            let parsed = parse_workshop(trimmed);
            let mod_idx = if let Some((id, name)) = parsed {
                let idx = self.find_or_create_mod(&id, name.as_deref(), &parts.ts, line_no);
                self.current_mod = Some(id);
                Some(idx)
            } else if let Some(id) = self.current_mod.clone() {
                Some(self.find_or_create_mod(&id, None, &parts.ts, line_no))
            } else {
                None
            };
            if let Some(mod_idx) = mod_idx {
                if trimmed.contains("Loading modworldgenmain.lua") {
                    self.upsert_mod_child(
                        mod_idx,
                        Kind::ModWorldgenMain,
                        "modworldgenmain",
                        "modworldgenmain.lua".to_string(),
                        None,
                        Status::Running,
                        &parts.ts,
                        line_no,
                    );
                    self.mark_mod_running(mod_idx);
                } else if trimmed.contains("Mod had no modworldgenmain.lua") {
                    self.upsert_mod_child(
                        mod_idx,
                        Kind::ModWorldgenMain,
                        "modworldgenmain",
                        "modworldgenmain.lua".to_string(),
                        None,
                        Status::Skipped,
                        &parts.ts,
                        line_no,
                    );
                } else if trimmed.contains("Loading modmain.lua") {
                    self.finish_mod_child(mod_idx, Kind::ModWorldgenMain, &parts.ts);
                    self.upsert_mod_child(
                        mod_idx,
                        Kind::ModMain,
                        "modmain",
                        "modmain.lua".to_string(),
                        None,
                        Status::Running,
                        &parts.ts,
                        line_no,
                    );
                    self.mark_mod_running(mod_idx);
                } else {
                    self.stages[MODS_LOAD].steps[mod_idx].note_line(line_no);
                }
            }
            self.record_current(parts.ts.clone(), line_no);
            return false;
        }

        // 模组注册/加载阶段标记。
        if trimmed.starts_with("Registering Mods:")
            || trimmed.starts_with("Registering Mod ")
            || trimmed.starts_with("Mods registered")
            || trimmed.starts_with("No mods registered")
        {
            if self.current_stage < MODS_LOAD {
                self.advance_to(MODS_LOAD, &parts.ts, line_no);
            }
            if trimmed.starts_with("Mods registered") || trimmed.starts_with("No mods registered") {
                self.upsert_stage_step(
                    MODS_LOAD,
                    "phase:registering",
                    Kind::Phase,
                    "Registering Mods".to_string(),
                    Target::default(),
                    Status::Ok,
                    &parts.ts,
                    line_no,
                );
            } else {
                self.upsert_stage_step(
                    MODS_LOAD,
                    "phase:registering",
                    Kind::Phase,
                    "Registering Mods".to_string(),
                    Target::default(),
                    Status::Running,
                    &parts.ts,
                    line_no,
                );
            }
            if let Some(rest) = trimmed.strip_prefix("Registering Mod ")
                && let Some((id, name)) = parse_workshop(rest)
            {
                let idx = self.find_or_create_mod(&id, name.as_deref(), &parts.ts, line_no);
                self.mark_mod_running(idx);
                self.current_mod = Some(id);
            }
            self.record_current(parts.ts.clone(), line_no);
            return false;
        }

        // 模组索引阶段标记。
        if trimmed.starts_with("Running main.lua")
            || trimmed == "loaded modindex"
            || trimmed.starts_with("ModIndex: Beginning normal load sequence")
            || trimmed.starts_with("[Workshop] ModQuery got")
            || trimmed.starts_with("SUCCESS: Loaded modoverrides.lua")
            || trimmed.starts_with("modoverrides.lua enabling workshop-")
            || trimmed.starts_with("ModIndex:GetModsToLoad inserting")
            || trimmed.starts_with("Loading mod:")
            || trimmed.starts_with("applying configuration_options")
            || trimmed.starts_with("Overriding mod ")
        {
            if self.current_stage <= MODS_INDEX {
                if self.current_stage < MODS_INDEX {
                    self.advance_to(MODS_INDEX, &parts.ts, line_no);
                }
                if trimmed.starts_with("ModIndex: Beginning")
                    || trimmed.starts_with("Running main.lua")
                    || trimmed == "loaded modindex"
                {
                    self.upsert_stage_step(
                        MODS_INDEX,
                        "phase:modindex",
                        Kind::Phase,
                        "ModIndex".to_string(),
                        Target::default(),
                        Status::Running,
                        &parts.ts,
                        line_no,
                    );
                } else if trimmed.starts_with("SUCCESS: Loaded modoverrides.lua") {
                    self.upsert_stage_step(
                        MODS_INDEX,
                        "phase:modindex",
                        Kind::Phase,
                        "ModIndex".to_string(),
                        Target::default(),
                        Status::Ok,
                        &parts.ts,
                        line_no,
                    );
                } else if trimmed.starts_with("[Workshop] ModQuery got") {
                    self.upsert_stage_step(
                        MODS_INDEX,
                        "phase:modquery",
                        Kind::Phase,
                        truncate_bytes(trimmed, 240).to_string(),
                        Target::default(),
                        Status::Ok,
                        &parts.ts,
                        line_no,
                    );
                }
                if let Some(rest) = trimmed.strip_prefix("Loading mod:")
                    && let Some((id, name)) = parse_workshop(rest)
                {
                    let idx = self.find_or_create_mod(&id, name.as_deref(), &parts.ts, line_no);
                    self.mark_mod_running(idx);
                    self.current_mod = Some(id);
                } else if let Some(rest) = trimmed.strip_prefix("modoverrides.lua enabling ")
                    && let Some((id, name)) = parse_workshop(rest)
                {
                    let idx = self.find_or_create_mod(&id, name.as_deref(), &parts.ts, line_no);
                    self.stages[MODS_LOAD].steps[idx].note_line(line_no);
                    self.current_mod = Some(id);
                } else if let Some(rest) = trimmed.strip_prefix("applying configuration_options")
                    && let Some((id, _)) = parse_workshop(rest)
                {
                    let idx = self.find_or_create_mod(&id, None, &parts.ts, line_no);
                    self.stages[MODS_LOAD].steps[idx].note_line(line_no);
                } else if trimmed.starts_with("Overriding mod ")
                    && let Some((id, _)) = parse_workshop(trimmed)
                {
                    let idx = self.find_or_create_mod(&id, None, &parts.ts, line_no);
                    self.stages[MODS_LOAD].steps[idx].note_line(line_no);
                }
            }
            self.record_current(parts.ts.clone(), line_no);
            return false;
        }

        if trimmed.starts_with("ModIndex: Load sequence finished") {
            if self.current_stage <= MODS_INDEX {
                if self.current_stage < MODS_INDEX {
                    self.advance_to(MODS_INDEX, &parts.ts, line_no);
                }
                self.upsert_stage_step(
                    MODS_INDEX,
                    "phase:modindex",
                    Kind::Phase,
                    "ModIndex".to_string(),
                    Target::default(),
                    Status::Ok,
                    &parts.ts,
                    line_no,
                );
            }
            self.record_current(parts.ts.clone(), line_no);
            return false;
        }

        // 已知的阶段信息行：计入当前阶段，不落入 other。
        if is_known_line(trimmed) {
            if is_error_level(parts.level.as_deref()) {
                let idx = self.current_stage;
                self.escalate_stage(idx, Status::Error);
            }
            self.record_current(parts.ts.clone(), line_no);
            return false;
        }

        // 无法识别的行归入当前阶段的 other，保留计数与行号范围。
        self.add_other(&parts.ts, line_no);
        false
    }

    fn add_other(&mut self, ts: &Option<String>, line_no: u64) {
        let stage_idx = self.current_stage;
        let idx = {
            let stage = &mut self.stages[stage_idx];
            if let Some(idx) = stage.steps.iter().position(|s| s.id == "other") {
                idx
            } else {
                let mut step = Step::new(
                    "other",
                    None,
                    Kind::Other,
                    "其他",
                    Target::default(),
                    Status::Running,
                    ts.clone(),
                    line_no,
                );
                step.count = 0;
                stage.steps.push(step);
                stage.steps.len() - 1
            }
        };
        let step = &mut self.stages[stage_idx].steps[idx];
        step.count += 1;
        step.note_line(line_no);
        if step.started_at.is_none() {
            step.started_at = ts.clone();
        }
        self.record_current(ts.clone(), line_no);
    }

    #[allow(clippy::too_many_arguments)]
    fn upsert_stage_step(
        &mut self,
        stage_idx: usize,
        id: &str,
        kind: Kind,
        title: String,
        target: Target,
        status: Status,
        ts: &Option<String>,
        line_no: u64,
    ) -> usize {
        let idx = {
            let stage = &mut self.stages[stage_idx];
            if let Some(idx) = stage.steps.iter().position(|s| s.id == id) {
                let step = &mut stage.steps[idx];
                step.status = status;
                if !title.is_empty() && kind != Kind::Phase {
                    step.title = title;
                }
                if target.path.is_some() {
                    step.target.path = target.path;
                }
                step.note_line(line_no);
                if step.started_at.is_none() {
                    step.started_at = ts.clone();
                }
                if status.terminal() && step.ended_at.is_none() {
                    step.ended_at = ts.clone();
                }
                idx
            } else {
                let mut step = Step::new(id, None, kind, title, target, status, ts.clone(), line_no);
                if status.terminal() {
                    step.ended_at = ts.clone();
                }
                stage.steps.push(step);
                stage.steps.len() - 1
            }
        };
        self.stages[stage_idx].cover_line(line_no);
        idx
    }

    fn find_or_create_mod(
        &mut self,
        id: &str,
        name: Option<&str>,
        ts: &Option<String>,
        line_no: u64,
    ) -> usize {
        let step_id = format!("mod:{id}");
        let clean_name = name.filter(|value| !value.trim().is_empty());
        let idx = {
            let stage = &mut self.stages[MODS_LOAD];
            if let Some(idx) = stage.steps.iter().position(|s| s.id == step_id) {
                let step = &mut stage.steps[idx];
                if let Some(name) = clean_name
                    && step.target.name.as_deref() != Some(name)
                {
                    step.target.name = Some(name.to_string());
                    step.title = mod_title(id, Some(name));
                }
                step.note_line(line_no);
                idx
            } else {
                let title = mod_title(id, clean_name);
                let target = Target {
                    workshop: Some(id.to_string()),
                    name: clean_name.map(ToString::to_string),
                    ..Target::default()
                };
                let step = Step::new(
                    step_id,
                    None,
                    Kind::Mod,
                    title,
                    target,
                    Status::Pending,
                    ts.clone(),
                    line_no,
                );
                stage.steps.push(step);
                stage.steps.len() - 1
            }
        };
        self.stages[MODS_LOAD].cover_line(line_no);
        idx
    }

    fn mark_mod_running(&mut self, mod_idx: usize) {
        let step = &mut self.stages[MODS_LOAD].steps[mod_idx];
        if matches!(step.status, Status::Pending | Status::Skipped) {
            step.status = Status::Running;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn upsert_mod_child(
        &mut self,
        mod_idx: usize,
        kind: Kind,
        id_suffix: &str,
        title: String,
        path: Option<String>,
        status: Status,
        ts: &Option<String>,
        line_no: u64,
    ) -> usize {
        let step = &mut self.stages[MODS_LOAD].steps[mod_idx];
        let parent_id = step.id.clone();
        let child_id = format!("{parent_id}:{id_suffix}");
        let workshop = step.target.workshop.clone();
        let name = step.target.name.clone();
        let idx = if let Some(idx) = step.children.iter().position(|c| c.id == child_id) {
            let child = &mut step.children[idx];
            if status != Status::Skipped || child.status != Status::Skipped {
                child.status = status;
            }
            child.note_line(line_no);
            if child.started_at.is_none() {
                child.started_at = ts.clone();
            }
            if status.terminal() && child.ended_at.is_none() {
                child.ended_at = ts.clone();
            }
            idx
        } else {
            let target = Target {
                workshop,
                name,
                path,
                hook: None,
            };
            let mut child = Step::new(
                child_id,
                Some(parent_id),
                kind,
                title,
                target,
                status,
                ts.clone(),
                line_no,
            );
            if status.terminal() {
                child.ended_at = ts.clone();
            }
            step.children.push(child);
            step.children.len() - 1
        };
        step.note_line(line_no);
        idx
    }

    fn finish_mod_child(
        &mut self,
        mod_idx: usize,
        kind: Kind,
        ts: &Option<String>,
    ) {
        let step = &mut self.stages[MODS_LOAD].steps[mod_idx];
        for child in &mut step.children {
            if child.kind == kind && child.status == Status::Running {
                child.status = Status::Ok;
                if child.ended_at.is_none() {
                    child.ended_at = ts.clone();
                }
            }
        }
    }

    fn finalize_mods(&mut self, ts: &Option<String>) {
        let stage = &mut self.stages[MODS_LOAD];
        for step in &mut stage.steps {
            if step.kind != Kind::Mod {
                continue;
            }
            for child in &mut step.children {
                if child.status == Status::Running {
                    child.status = Status::Ok;
                    if child.ended_at.is_none() {
                        child.ended_at = ts.clone();
                    }
                }
            }
            if step.status == Status::Running {
                step.status = Status::Ok;
                if step.ended_at.is_none() {
                    step.ended_at = ts.clone();
                }
            }
        }
    }

    fn apply_mods_load_status(&mut self) {
        let stage = &mut self.stages[MODS_LOAD];
        let any_error = stage
            .steps
            .iter()
            .any(|step| step.status == Status::Error || !step.errors.is_empty());
        let any_disabled = stage
            .steps
            .iter()
            .any(|step| step.status == Status::Disabled);
        if any_error {
            stage.status = Status::Error;
        } else if any_disabled {
            stage.status = Status::Disabled;
        }
    }

    fn finish_world_step(&mut self, ts: &Option<String>) {
        let stage = &mut self.stages[WORLD_LOAD];
        for step in &mut stage.steps {
            if step.kind == Kind::World && step.status == Status::Running {
                step.status = Status::Ok;
                if step.ended_at.is_none() {
                    step.ended_at = ts.clone();
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn add_mod_error(
        &mut self,
        id: &str,
        name: Option<&str>,
        hook: Option<&str>,
        message: &str,
        ts: &Option<String>,
        line_no: u64,
        raw: &str,
    ) {
        if self.current_stage < MODS_LOAD {
            self.advance_to(MODS_LOAD, ts, line_no);
        }
        let mod_idx = self.find_or_create_mod(id, name, ts, line_no);
        let normalized = normalize_message(message);
        let step = &mut self.stages[MODS_LOAD].steps[mod_idx];
        if let Some(hook) = hook {
            step.target.hook = Some(hook.to_string());
        }
        step.status = Status::Error;
        step.note_line(line_no);
        let error_idx = add_error_entry(step, id, &normalized, message, ts, line_no, raw, None);
        self.escalate_stage(MODS_LOAD, Status::Error);
        if self.current_stage > MODS_LOAD {
            let idx = self.current_stage;
            self.escalate_stage(idx, Status::Error);
        }
        self.pending = Some(PendingError {
            target: PendingTarget::Mod(mod_idx),
            error_idx,
            mod_key: id.to_string(),
            normalized,
            frame: None,
        });
        self.record_current(ts.clone(), line_no);
    }

    #[allow(clippy::too_many_arguments)]
    fn add_disabling(
        &mut self,
        id: &str,
        name: Option<&str>,
        message: &str,
        ts: &Option<String>,
        line_no: u64,
        raw: &str,
    ) {
        if self.current_stage < MODS_LOAD {
            self.advance_to(MODS_LOAD, ts, line_no);
        }
        let mod_idx = self.find_or_create_mod(id, name, ts, line_no);
        let normalized = normalize_message(message);
        let step = &mut self.stages[MODS_LOAD].steps[mod_idx];
        step.status = Status::Disabled;
        step.note_line(line_no);
        let _ = add_error_entry(step, id, &normalized, message, ts, line_no, raw, None);
        self.apply_mods_load_status();
        self.record_current(ts.clone(), line_no);
    }

    fn add_generic_error(
        &mut self,
        message: &str,
        ts: &Option<String>,
        line_no: u64,
        raw: &str,
    ) {
        let stage_idx = self.current_stage;
        let step_idx = self.ensure_error_step(stage_idx, ts, line_no);
        let mod_key = format!("stage:{}", STAGE_IDS[stage_idx]);
        let normalized = normalize_message(message);
        let step = &mut self.stages[stage_idx].steps[step_idx];
        step.status = Status::Error;
        step.count += 1;
        step.note_line(line_no);
        let error_idx = add_error_entry(
            step,
            &mod_key,
            &normalized,
            message,
            ts,
            line_no,
            raw,
            None,
        );
        self.escalate_stage(stage_idx, Status::Error);
        self.pending = Some(PendingError {
            target: PendingTarget::StageError(stage_idx, step_idx),
            error_idx,
            mod_key,
            normalized,
            frame: None,
        });
        self.record_current(ts.clone(), line_no);
    }

    fn ensure_error_step(
        &mut self,
        stage_idx: usize,
        ts: &Option<String>,
        line_no: u64,
    ) -> usize {
        let id = format!("errors:{}", STAGE_IDS[stage_idx]);
        let stage = &mut self.stages[stage_idx];
        if let Some(idx) = stage.steps.iter().position(|s| s.id == id) {
            stage.steps[idx].note_line(line_no);
            return idx;
        }
        let mut step = Step::new(
            id,
            None,
            Kind::Error,
            "错误",
            Target::default(),
            Status::Running,
            ts.clone(),
            line_no,
        );
        step.count = 0;
        stage.steps.push(step);
        stage.steps.len() - 1
    }

    fn attach_stack_line(
        &mut self,
        raw: &str,
        content: &str,
        ts: &Option<String>,
        line_no: u64,
    ) {
        let Some(pending) = self.pending.as_ref() else {
            return;
        };
        let target = pending.target;
        let error_idx = pending.error_idx;
        let mod_key = pending.mod_key.clone();
        let normalized = pending.normalized.clone();
        let need_frame = pending.frame.is_none();
        let frame = need_frame.then(|| extract_stack_frame(content)).flatten();

        let step = match target {
            PendingTarget::Mod(idx) => match self.stages[MODS_LOAD].steps.get_mut(idx) {
                Some(step) => step,
                None => {
                    self.pending = None;
                    return;
                }
            },
            PendingTarget::StageError(stage_idx, idx) => {
                match self.stages[stage_idx].steps.get_mut(idx) {
                    Some(step) => step,
                    None => {
                        self.pending = None;
                        return;
                    }
                }
            }
        };
        if error_idx >= step.errors.len() {
            self.pending = None;
            return;
        }
        {
            let error = &mut step.errors[error_idx];
            error.push_sample(raw);
            if ts.is_some() {
                error.last_ts = ts.clone();
            }
            error.last_line = line_no;
            if error.first_ts.is_none() {
                error.first_ts = ts.clone();
            }
        }
        let mut new_idx = error_idx;
        if let Some(frame_ref) = frame.as_deref()
            && step.errors[error_idx].frame.as_deref() != Some(frame_ref)
        {
            new_idx = rekey_error_in_step(step, error_idx, &mod_key, &normalized, frame_ref);
        }
        if let Some(pending) = self.pending.as_mut() {
            pending.error_idx = new_idx;
            if pending.frame.is_none() && frame.is_some() {
                pending.frame = frame;
            }
        }
    }
}

fn add_error_entry(
    step: &mut Step,
    mod_key: &str,
    normalized: &str,
    message: &str,
    ts: &Option<String>,
    line_no: u64,
    raw: &str,
    frame: Option<&str>,
) -> usize {
    let key = error_key(mod_key, normalized, frame);
    if let Some(idx) = step.errors.iter().position(|error| error.key == key) {
        let error = &mut step.errors[idx];
        error.count += 1;
        error.last_ts = ts.clone();
        error.last_line = line_no;
        if error.first_ts.is_none() {
            error.first_ts = ts.clone();
        }
        error.push_sample(raw);
        return idx;
    }
    if step.errors.len() >= MAX_ERRORS_PER_STEP {
        let overflow_key = format!("{mod_key}|overflow|");
        if let Some(idx) = step
            .errors
            .iter()
            .position(|error| error.key == overflow_key)
        {
            let error = &mut step.errors[idx];
            error.count += 1;
            error.last_ts = ts.clone();
            error.last_line = line_no;
            return idx;
        }
        let mut error = ErrorAgg {
            key: overflow_key,
            message: "其他错误".to_string(),
            count: 1,
            first_ts: ts.clone(),
            last_ts: ts.clone(),
            first_line: line_no,
            last_line: line_no,
            sample_lines: Vec::new(),
            sample_bytes: 0,
            frame: None,
        };
        error.push_sample(raw);
        step.errors.push(error);
        return step.errors.len() - 1;
    }
    let mut error = ErrorAgg {
        key,
        message: truncate_bytes(message.trim(), 2048).to_string(),
        count: 1,
        first_ts: ts.clone(),
        last_ts: ts.clone(),
        first_line: line_no,
        last_line: line_no,
        sample_lines: Vec::new(),
        sample_bytes: 0,
        frame: frame.map(ToString::to_string),
    };
    error.push_sample(raw);
    step.errors.push(error);
    step.errors.len() - 1
}

fn rekey_error_in_step(
    step: &mut Step,
    idx: usize,
    mod_key: &str,
    normalized: &str,
    frame: &str,
) -> usize {
    if idx >= step.errors.len() || step.errors[idx].key.ends_with("|overflow|") {
        return idx;
    }
    let new_key = error_key(mod_key, normalized, Some(frame));
    if step.errors[idx].key == new_key {
        step.errors[idx].frame = Some(frame.to_string());
        return idx;
    }
    let entry = step.errors.remove(idx);
    if let Some(j) = step.errors.iter().position(|error| error.key == new_key) {
        let target = &mut step.errors[j];
        target.count += entry.count;
        if entry.first_line < target.first_line {
            target.first_line = entry.first_line;
            target.first_ts = entry.first_ts;
        } else if target.first_ts.is_none() {
            target.first_ts = entry.first_ts;
        }
        if entry.last_line > target.last_line {
            target.last_line = entry.last_line;
            target.last_ts = entry.last_ts;
        } else if target.last_ts.is_none() {
            target.last_ts = entry.last_ts;
        }
        if target.frame.is_none() {
            target.frame = Some(frame.to_string());
        }
        for line in &entry.sample_lines {
            target.push_sample(line);
        }
        j
    } else {
        let mut entry = entry;
        entry.key = new_key;
        entry.frame = Some(frame.to_string());
        step.errors.insert(idx, entry);
        idx
    }
}

fn error_key(mod_key: &str, normalized: &str, frame: Option<&str>) -> String {
    format!("{mod_key}|{normalized}|{}", frame.unwrap_or(""))
}

fn mod_title(id: &str, name: Option<&str>) -> String {
    match name {
        Some(name) if !name.trim().is_empty() => format!("workshop {id} {}", name.trim()),
        _ => format!("workshop {id}"),
    }
}

struct LineParts {
    ts: Option<String>,
    level: Option<String>,
    content: String,
    has_timestamp: bool,
}

fn parse_prefix(raw: &str) -> LineParts {
    if let Some(rest) = raw.strip_prefix('[')
        && let Some(end) = rest.find("]:")
    {
        let inner = &rest[..end];
        if !inner.is_empty()
            && inner.len() <= 16
            && inner.contains(':')
            && inner
                .chars()
                .all(|c| c.is_ascii_digit() || c == ':' || c == '.')
        {
            let after = &rest[end + 2..];
            let content = after.strip_prefix(' ').unwrap_or(after);
            return LineParts {
                ts: Some(inner.to_string()),
                level: None,
                content: content.to_string(),
                has_timestamp: true,
            };
        }
    }
    let mut parts = raw.splitn(3, ' ');
    if let (Some(ts), Some(level), Some(rest)) = (parts.next(), parts.next(), parts.next())
        && is_epoch_token(ts)
    {
        let upper = level.to_ascii_uppercase();
        let normalized = match upper.as_str() {
            "TRACE" => Some("TRACE"),
            "DEBUG" => Some("DEBUG"),
            "INFO" => Some("INFO"),
            "WARN" | "WARNING" => Some("WARN"),
            "ERROR" => Some("ERROR"),
            "FATAL" => Some("FATAL"),
            "CRITICAL" => Some("CRITICAL"),
            _ => None,
        };
        if let Some(level) = normalized {
            return LineParts {
                ts: Some(ts.to_string()),
                level: Some(level.to_string()),
                content: rest.to_string(),
                has_timestamp: true,
            };
        }
    }
    LineParts {
        ts: None,
        level: None,
        content: raw.to_string(),
        has_timestamp: false,
    }
}

fn is_epoch_token(token: &str) -> bool {
    let Some((whole, frac)) = token.split_once('.') else {
        return false;
    };
    whole.len() >= 9
        && whole.bytes().all(|b| b.is_ascii_digit())
        && !frac.is_empty()
        && frac.bytes().all(|b| b.is_ascii_digit())
}

fn is_error_level(level: Option<&str>) -> bool {
    matches!(level, Some("ERROR" | "FATAL" | "CRITICAL"))
}

fn is_run_header(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('[') {
        return false;
    }
    let mut has_shard = false;
    let mut has_vm = false;
    let mut has_cluster = false;
    for token in trimmed.split_whitespace() {
        if let Some(value) = token.strip_prefix("shard=") {
            if value.is_empty() {
                return false;
            }
            has_shard = true;
        } else if let Some(value) = token.strip_prefix("vm=") {
            if value.is_empty() {
                return false;
            }
            has_vm = true;
        } else if let Some(value) = token.strip_prefix("cluster=") {
            if value.is_empty() {
                return false;
            }
            has_cluster = true;
        } else if !token.contains('=') {
            return false;
        }
    }
    has_shard && has_vm && has_cluster
}

fn host_key(content: &str) -> Option<&'static str> {
    const KEYS: [&str; 10] = [
        "boot",
        "config",
        "hook",
        "inject",
        "exe",
        "verify",
        "vm",
        "hotfix",
        "tick-probe",
        "sentinel",
    ];
    for key in KEYS {
        if let Some(rest) = content.strip_prefix(key)
            && rest.starts_with(':')
        {
            return Some(key);
        }
    }
    None
}

fn parse_workshop(text: &str) -> Option<(String, Option<String>)> {
    let idx = text.find("workshop-")?;
    let rest = &text[idx + "workshop-".len()..];
    let digits = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let id = rest[..digits].to_string();
    let after = rest[digits..].trim_start();
    let name = after.strip_prefix('(').and_then(|inner| {
        inner.find(')').and_then(|end| {
            let name = inner[..end].trim();
            (!name.is_empty()).then(|| name.to_string())
        })
    });
    Some((id, name))
}

fn readable_modimport_path(id: &str, raw: &str) -> String {
    let raw = raw.trim();
    let marker = format!("workshop-{id}/");
    if let Some(pos) = raw.find(&marker) {
        return raw[pos + marker.len()..].to_string();
    }
    if let Some(rest) = raw.strip_prefix("../mods/")
        && let Some((_, tail)) = rest.split_once('/')
    {
        return tail.to_string();
    }
    raw.to_string()
}

fn is_stack_continuation(content: &str) -> bool {
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.starts_with('@')
        || trimmed.starts_with("=[C]")
        || trimmed.starts_with("[C]:")
    {
        return true;
    }
    if trimmed.starts_with("LUA ERROR stack traceback")
        || trimmed.starts_with("stack traceback")
        || trimmed.starts_with("no field package.preload")
        || trimmed.starts_with("no file '")
        || trimmed.starts_with("This is bug reportable")
    {
        return true;
    }
    if content.starts_with(char::is_whitespace) && trimmed.contains('=') {
        return true;
    }
    trimmed.contains(".lua:")
        && (trimmed.contains(" in ") || trimmed.contains("Lua)") || trimmed.starts_with("scripts/"))
}

fn extract_stack_frame(content: &str) -> Option<String> {
    let trimmed = content.trim();
    let stackish = trimmed.starts_with('@')
        || trimmed.contains(" in ")
        || trimmed.contains("Lua)")
        || trimmed.starts_with("scripts/");
    if !stackish {
        return None;
    }
    let pos = trimmed.find(".lua:")?;
    let lua_end = pos + 4;
    let before = &trimmed[..pos];
    let path_start = before
        .rfind(|c: char| c.is_whitespace() || c == '@' || c == '=')
        .map(|p| p + 1)
        .unwrap_or(0);
    let after = &trimmed[lua_end + 1..];
    let digits = after.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let path = trimmed[path_start..lua_end].trim_start_matches('@');
    if path.is_empty() {
        return None;
    }
    Some(format!(
        "{}:{}",
        path.replace('\\', "/"),
        &after[..digits]
    ))
}

fn normalize_message(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    let mut i = 0;
    let mut last_space = false;
    while i < message.len() {
        let rest = &message[i..];
        if let Some(after) = rest.strip_prefix("0x") {
            let hex_len = after.bytes().take_while(|b| b.is_ascii_hexdigit()).count();
            if hex_len > 0 {
                out.push_str("0xADDR");
                i += 2 + hex_len;
                last_space = false;
                continue;
            }
        }
        let bytes = rest.as_bytes();
        if bytes[0].is_ascii_digit() {
            let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
            if digits == 10 && bytes.get(10) == Some(&b'.') {
                let frac = bytes[11..]
                    .iter()
                    .take_while(|b| b.is_ascii_digit())
                    .count();
                if frac > 0 {
                    out.push_str("<ts>");
                    i += 10 + 1 + frac;
                    last_space = false;
                    continue;
                }
            }
        }
        if bytes[0] == b'['
            && let Some(end) = rest.find(']')
        {
            let token = &rest[1..end];
            if !token.is_empty()
                && token.contains(':')
                && token
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == ':' || c == '.')
            {
                i += end + 1;
                if message[i..].starts_with(':') {
                    i += 1;
                }
                last_space = false;
                continue;
            }
        }
        let ch = rest.chars().next().unwrap_or(' ');
        if ch.is_whitespace() {
            if !last_space && !out.is_empty() {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(ch);
            last_space = false;
        }
        i += ch.len_utf8();
    }
    out.trim().to_string()
}

fn truncate_bytes(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn is_known_line(trimmed: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "PersistRootStorage is now",
        "Version:",
        "Current time:",
        "System Name:",
        "Host Name:",
        "Release(Kernel) Version:",
        "Kernel Build Timestamp:",
        "Machine Arch:",
        "Don't Starve Together:",
        "Build Date:",
        "Mode:",
        "Parsing command line",
        "Command Line Arguments:",
        "[WARNING]",
        "Initializing distribution platform",
        "Native crash handler",
        "....Done",
        "THREAD - started",
        "CurlRequestManager",
        "ProfileIndex:",
        "Mounting file system",
        "Crash reports:",
        "[Steam]",
        "[S_API]",
        "Setting breakpad",
        "[Connect]",
        "Platform:",
        "Network tick rate:",
        "OnLoadPermissionList",
        "OnLoadUserIdList",
        "Token file not found",
        "cGame::",
        "Renderer initialize:",
        "AnimManager initialize:",
        "Buffers initialize:",
        "cDontStarveGame::",
        "GameSpecific initialize:",
        "AppVersion::",
        "LOADING LUA",
        "DoLuaFile",
        "taskgrouplist:",
        "Could not load modindex",
        "Event data unavailable",
        "[ClientObject]",
        "PlayerDeaths could not load",
        "PlayerHistory could not load",
        "ServerPreferences could not load",
        "ConsoleScreenSettings could not load",
        "bloom_enabled",
        "OnFilesLoaded()",
        "OnUpdatePurchaseStateComplete",
        "Klump",
        "MarkAndSweepPrefabs",
        "Load FE",
        "Unload FE",
        "Starting Dedicated Server Game",
        "About to start a server",
        "[Shard]",
        "Lan Server Started",
        "Not applying",
        "Check for write access:",
        "Check for read access:",
        "Available disk space",
        "Reset() returning",
        "Save file is at version",
        "Upgrading to",
        "LOAD BE",
        "Begin Session",
        "saving to",
        "OVERRIDE: setting",
        "MiniMapComponent",
        "Loading ",
    ];
    for prefix in PREFIXES {
        if trimmed.starts_with(prefix) {
            return true;
        }
    }
    trimmed.starts_with("Total ")
        || trimmed.starts_with("Retrofitting")
        || trimmed.starts_with("setting ")
        || trimmed.starts_with("SpawnSaveRecord")
        || trimmed.starts_with("step=")
        || trimmed.starts_with("SimLuaProxy")
        || trimmed.starts_with("ServerPreferences")
        || trimmed.starts_with("ClientObject")
        || trimmed.starts_with("Dedicated:")
        || trimmed.starts_with("Online:")
        || trimmed.starts_with("Passworded:")
        || trimmed.starts_with("ServerPort:")
        || trimmed.starts_with("SteamAuthPort:")
        || trimmed.starts_with("SteamMasterServerPort:")
        || trimmed.starts_with("ClanID:")
        || trimmed.starts_with("ClanOnly:")
        || trimmed.starts_with("ClanAdmin:")
        || trimmed.starts_with("LanOnly:")
        || trimmed.starts_with("FriendsOnly:")
        || trimmed.starts_with("EnableAutosaver:")
        || trimmed.starts_with("EncodeUserPath:")
        || trimmed.starts_with("PVP:")
        || trimmed.starts_with("MaxPlayers:")
        || trimmed.starts_with("GameMode:")
        || trimmed.starts_with("OverridenDNS:")
        || trimmed.starts_with("PauseWhenEmpty:")
        || trimmed.starts_with("IdleTimeout:")
        || trimmed.starts_with("VoteEnabled:")
        || trimmed.starts_with("InternetBroadcasting:")
}

fn structured_for_path(
    cache: &LogStructCache,
    path: &Path,
    cluster: &str,
    shard: &str,
    budget: u64,
    running: bool,
) -> Value {
    let mut guard = cache.inner.lock().unwrap_or_else(|e| e.into_inner());
    let meta = fs::metadata(path).ok();
    let Some(meta) = meta else {
        let mut reset = false;
        if let Some(entry) = guard.get_mut(path)
            && entry.run.has_content()
        {
            *entry = FileState::fresh(entry.inode);
            reset = true;
        }
        let run = RunState::new();
        return build_structured_value(
            cluster, shard, path, 0, 0, 0, 0, false, reset, &run, running,
        );
    };
    let inode = meta.ino();
    let size = meta.len();
    let mtime = meta.mtime().max(0) as u64;
    let mut reset = false;
    let entry = guard
        .entry(path.to_path_buf())
        .or_insert_with(|| FileState::fresh(inode));
    if entry.inode != inode || size < entry.offset || size < entry.size {
        *entry = FileState::fresh(inode);
        reset = true;
    }
    entry.size = size;
    let has_more = parse_more(entry, path, size, budget, &mut reset);
    build_structured_value(
        cluster,
        shard,
        path,
        entry.size,
        mtime,
        entry.offset,
        entry.line_no,
        has_more,
        reset,
        &entry.run,
        running,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_structured_value(
    cluster: &str,
    shard: &str,
    path: &Path,
    size: u64,
    mtime: u64,
    parsed_offset: u64,
    parsed_lines: u64,
    has_more: bool,
    reset: bool,
    run: &RunState,
    running: bool,
) -> Value {
    let stages: Vec<Value> = run
        .stages
        .iter()
        .map(|stage| {
            let mut value = stage.to_json();
            if !running {
                value["status"] = json!(Status::Stopped.as_str());
                if let Some(steps) = value["steps"].as_array_mut() {
                    override_unfinished_steps(steps);
                }
            }
            value
        })
        .collect();
    json!({
        "cluster": cluster,
        "shard": shard,
        "path": path.to_string_lossy(),
        "file": {
            "size": size,
            "mtime": mtime,
            "parsed_offset": parsed_offset,
            "parsed_lines": parsed_lines,
            "has_more": has_more,
            "reset": reset,
        },
        "generated_at": unix_now_secs(),
        "stages": stages,
    })
}

/// 实例未运行时，递归把仍在 running/pending 的 step（含 children）改为 stopped；
/// ok/warn/error/skipped/disabled 等历史结果保持不变。
fn override_unfinished_steps(steps: &mut [Value]) {
    for step in steps {
        if matches!(
            step["status"].as_str(),
            Some("running") | Some("pending")
        ) {
            step["status"] = json!(Status::Stopped.as_str());
        }
        if let Some(children) = step["children"].as_array_mut() {
            override_unfinished_steps(children);
        }
    }
}

fn parse_more(entry: &mut FileState, path: &Path, size: u64, budget: u64, reset: &mut bool) -> bool {
    if entry.offset >= size || budget == 0 {
        return false;
    }
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut read_pos = entry.offset;
    let start_offset = entry.offset;
    let mut pending: Vec<u8> = Vec::new();
    let mut committed: u64 = 0;
    let mut buf = vec![0u8; READ_CHUNK];
    let max_pending = (budget.max(READ_CHUNK as u64)).saturating_mul(2) as usize;
    while read_pos < size {
        if committed >= budget {
            break;
        }
        let want = (size - read_pos).min(READ_CHUNK as u64) as usize;
        if file.seek(SeekFrom::Start(read_pos)).is_err() {
            break;
        }
        let Ok(n) = file.read(&mut buf[..want]) else {
            break;
        };
        if n == 0 {
            break;
        }
        read_pos += n as u64;
        let chunk = &buf[..n];
        let mut start = 0usize;
        while let Some(rel) = chunk[start..].iter().position(|&b| b == b'\n') {
            let end = start + rel;
            let line = if pending.is_empty() {
                let bytes = &chunk[start..end];
                let bytes = bytes.strip_suffix(b"\r").unwrap_or(bytes);
                let line = String::from_utf8_lossy(bytes).into_owned();
                entry.offset += (end - start) as u64 + 1;
                line
            } else {
                pending.extend_from_slice(&chunk[start..end]);
                let bytes = pending.strip_suffix(b"\r").unwrap_or(&pending);
                let line = String::from_utf8_lossy(bytes).into_owned();
                entry.offset += pending.len() as u64 + 1;
                pending.clear();
                line
            };
            committed = entry.offset.saturating_sub(start_offset);
            entry.line_no += 1;
            let line_no = entry.line_no;
            if entry.run.feed_line(line_no, &line) {
                *reset = true;
            }
            start = end + 1;
            if committed >= budget {
                break;
            }
        }
        if committed >= budget {
            break;
        }
        let leftover = &chunk[start..];
        if !leftover.is_empty() {
            if pending.len() + leftover.len() > max_pending {
                break;
            }
            pending.extend_from_slice(leftover);
        }
    }
    entry.offset < size && (committed >= budget || read_pos < size)
}

pub fn structured_value(state: &AppState, shard: &str) -> Result<Value, ApiError> {
    let cluster = console_cluster(state)?;
    let path = state.log_path(&cluster.name, shard);
    let running = state.running();
    Ok(structured_for_path(
        &state.log_struct,
        &path,
        &cluster.name,
        shard,
        MAX_BYTES_PER_REQUEST,
        running,
    ))
}

pub fn range_value(
    state: &AppState,
    shard: &str,
    start: usize,
    count: usize,
) -> Result<Value, ApiError> {
    let cluster = console_cluster(state)?;
    let path = state.log_path(&cluster.name, shard);
    let lines = read_range_lines(&path, start, count);
    Ok(json!({
        "cluster": cluster.name,
        "shard": shard,
        "path": path.to_string_lossy(),
        "start": start,
        "lines": lines,
    }))
}

fn read_range_lines(path: &Path, start: usize, count: usize) -> Vec<String> {
    if start == 0 || count == 0 {
        return Vec::new();
    }
    let Ok(mut file) = File::open(path) else {
        return Vec::new();
    };
    let end = start.saturating_add(count);
    let mut out = Vec::new();
    let mut buf = vec![0u8; READ_CHUNK];
    let mut pending: Vec<u8> = Vec::new();
    let mut line_no = 0usize;
    loop {
        let Ok(n) = file.read(&mut buf) else {
            break;
        };
        if n == 0 {
            break;
        }
        let mut pos = 0usize;
        while pos < n {
            let rel = buf[pos..n].iter().position(|&b| b == b'\n');
            let chunk_end = rel.map(|r| pos + r).unwrap_or(n);
            if line_no + 1 >= start && line_no + 1 < end {
                let room = MAX_RANGE_LINE_BYTES.saturating_sub(pending.len());
                let take = room.min(chunk_end - pos);
                if take > 0 {
                    pending.extend_from_slice(&buf[pos..pos + take]);
                }
            }
            if let Some(rel) = rel {
                line_no += 1;
                if line_no >= start && line_no < end {
                    let bytes = pending.strip_suffix(b"\r").unwrap_or(&pending);
                    out.push(String::from_utf8_lossy(bytes).into_owned());
                    pending.clear();
                } else {
                    pending.clear();
                }
                pos = pos + rel + 1;
                if line_no >= end {
                    return out;
                }
            } else {
                pos = n;
            }
        }
    }
    if !pending.is_empty() && line_no + 1 >= start && line_no + 1 < end {
        let bytes = pending.strip_suffix(b"\r").unwrap_or(&pending);
        out.push(String::from_utf8_lossy(bytes).into_owned());
    }
    out
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let dir = std::env::temp_dir().join(format!(
                "dstjit-logstruct-{label}-{}-{stamp}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn log(&self) -> PathBuf {
            self.0.join("DSTJIT_Cluster_Test_Master.log")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn parse(cache: &LogStructCache, path: &Path) -> Value {
        parse_with_running(cache, path, true)
    }

    fn parse_with_running(cache: &LogStructCache, path: &Path, running: bool) -> Value {
        structured_for_path(
            cache,
            path,
            "Cluster_Test",
            "Master",
            MAX_BYTES_PER_REQUEST,
            running,
        )
    }

    fn parse_budget(cache: &LogStructCache, path: &Path, budget: u64) -> Value {
        structured_for_path(cache, path, "Cluster_Test", "Master", budget, true)
    }

    fn append(path: &Path, text: &str) {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        file.write_all(text.as_bytes()).unwrap();
    }

    fn stage<'a>(value: &'a Value, id: &str) -> &'a Value {
        value["stages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == id)
            .unwrap_or_else(|| panic!("missing stage {id}: {value}"))
    }

    fn step<'a>(stage: &'a Value, id: &str) -> Option<&'a Value> {
        stage["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == id)
    }

    fn find_step_any<'a>(value: &'a Value, id: &str) -> Option<&'a Value> {
        fn walk<'a>(steps: &'a [Value], id: &str) -> Option<&'a Value> {
            for step in steps {
                if step["id"] == id {
                    return Some(step);
                }
                if let Some(children) = step["children"].as_array()
                    && let Some(found) = walk(children, id)
                {
                    return Some(found);
                }
            }
            None
        }
        for stage in value["stages"].as_array()? {
            if let Some(found) = walk(stage["steps"].as_array()?, id) {
                return Some(found);
            }
        }
        None
    }

    fn collect_step_statuses(value: &Value) -> Vec<(String, String)> {
        fn walk(steps: &[Value], out: &mut Vec<(String, String)>) {
            for step in steps {
                out.push((
                    step["id"].as_str().unwrap_or_default().to_string(),
                    step["status"].as_str().unwrap_or_default().to_string(),
                ));
                if let Some(children) = step["children"].as_array() {
                    walk(children, out);
                }
            }
        }
        let mut out = Vec::new();
        for stage in value["stages"].as_array().unwrap() {
            walk(stage["steps"].as_array().unwrap(), &mut out);
        }
        out
    }

    const FULL_LOG: &str = "\
shard=Master vm=jit cluster=Cluster_Test
1797443601.547 INFO boot: shim loaded
1797443601.548 INFO config: lua_vm_type=jit disable_jit_when_server=false
1797443601.550 INFO hotfix: installed=1 names=1
1797443601.551 INFO verify: build_id=abc check=ok symbols=96
1797443601.551 INFO vm: mode=jit lib=libluajit.so symbols=1
1797443601.551 INFO tick-probe: enabled vm=jit target=0x1000 trampoline=0x2000
1797443601.551 INFO sentinel: alive at /tmp/dstjit.alive
[00:00:00]: PersistRootStorage is now /tmp/Cluster_Test/Master/
[00:00:00]: Starting Up
[00:00:00]: Version: 765779
[00:00:00]: Command Line Arguments: -console -cluster Cluster_Test -shard Master
[00:00:01]: LOADING LUA
[00:00:01]: Running main.lua
[00:00:01]: loaded modindex
[00:00:01]: ModIndex: Beginning normal load sequence for dedicated server.
[00:00:01]: [Workshop] ModQuery got 2 results
[00:00:01]: SUCCESS: Loaded modoverrides.lua
[00:00:01]: modoverrides.lua enabling workshop-111
[00:00:01]: ModIndex:GetModsToLoad inserting forcedmoddir, workshop-111
[00:00:01]: Loading mod: workshop-111 (Mod One) Version:1.0
[00:00:01]: applying configuration_options from modoverrides.lua to mod workshop-111
[00:00:01]: Overriding mod workshop-111's option foo with value bar
[00:00:01]: modoverrides.lua enabling workshop-222
[00:00:01]: Loading mod: workshop-222 (Mod Two) Version:2.0
[00:00:02]: Registering Mods:
[00:00:02]: Registering Mod workshop-111
[00:00:02]: Registering Mod workshop-222
[00:00:02]: Mods registered.
[00:00:02]: Mod: workshop-111 (Mod One) Loading modworldgenmain.lua
[00:00:02]: Mod: workshop-111 (Mod One)   Mod had no modworldgenmain.lua. Skipping.
[00:00:02]: Mod: workshop-111 (Mod One) Loading modmain.lua
[00:00:02]: modimport: ../mods/workshop-111/scripts/foo.lua
[00:00:03]: Mod: workshop-222 (Mod Two) Loading modworldgenmain.lua
[00:00:03]: Mod: workshop-222 (Mod Two) Loading modmain.lua
[00:00:04]: Loading world: session/ABC/0001
[00:00:05]: World generated on build 765779 with save version: 5.27, using seed: 42
[00:00:06]: Reset() returning
[00:00:07]: Shutting down
";

    #[test]
    fn full_stages_and_mod_steps() {
        let temp = TempDir::new("full");
        let path = temp.log();
        fs::write(&path, FULL_LOG).unwrap();
        let cache = LogStructCache::new();
        let value = parse(&cache, &path);

        let stages = value["stages"].as_array().unwrap();
        let ids: Vec<&str> = stages.iter().filter_map(|s| s["id"].as_str()).collect();
        assert_eq!(ids, STAGE_IDS);
        let titles: Vec<&str> = stages
            .iter()
            .filter_map(|s| s["title"].as_str())
            .collect();
        assert_eq!(titles, STAGE_TITLES);

        assert_eq!(stage(&value, "boot")["status"], "ok");
        assert_eq!(stage(&value, "mods_index")["status"], "ok");
        assert_eq!(stage(&value, "mods_load")["status"], "ok");
        assert_eq!(stage(&value, "world_load")["status"], "ok");
        assert_eq!(stage(&value, "worldgen")["status"], "ok");
        assert_eq!(stage(&value, "runtime")["status"], "stopped");

        let boot = stage(&value, "boot");
        assert_eq!(boot["line_range"][0], 1);
        assert_eq!(boot["started_at"], "1797443601.547");
        assert!(boot["summary"]["lines"].as_u64().unwrap() > 5);

        let mods_load = stage(&value, "mods_load");
        let mod_one = step(mods_load, "mod:111").expect("mod 111 step");
        assert_eq!(mod_one["kind"], "mod");
        assert_eq!(mod_one["title"], "workshop 111 Mod One");
        assert_eq!(mod_one["target"]["workshop"], "111");
        assert_eq!(mod_one["target"]["name"], "Mod One");
        assert_eq!(mod_one["status"], "ok");
        let children = mod_one["children"].as_array().unwrap();
        let worldgen_child = children
            .iter()
            .find(|c| c["kind"] == "modworldgenmain")
            .unwrap();
        assert_eq!(worldgen_child["status"], "skipped");
        let main_child = children.iter().find(|c| c["kind"] == "modmain").unwrap();
        assert_eq!(main_child["status"], "ok");
        let import_child = children
            .iter()
            .find(|c| c["kind"] == "modimport")
            .unwrap();
        assert_eq!(import_child["target"]["path"], "scripts/foo.lua");
        assert_eq!(import_child["title"], "modimport: scripts/foo.lua");

        let mod_two = step(mods_load, "mod:222").expect("mod 222 step");
        assert_eq!(mod_two["title"], "workshop 222 Mod Two");
        let children = mod_two["children"].as_array().unwrap();
        assert!(
            children
                .iter()
                .any(|c| c["kind"] == "modworldgenmain" && c["status"] == "ok")
        );
        assert!(
            children
                .iter()
                .any(|c| c["kind"] == "modmain" && c["status"] == "ok")
        );

        let world_load = stage(&value, "world_load");
        let world = step(world_load, "world").expect("world step");
        assert_eq!(world["kind"], "world");
        assert_eq!(world["target"]["path"], "session/ABC/0001");
        assert_eq!(world["status"], "ok");
        assert_eq!(world["title"], "Loading world: session/ABC/0001");

        let worldgen = stage(&value, "worldgen");
        let generated = step(worldgen, "worldgen:generated").expect("world generated step");
        assert!(generated["title"]
            .as_str()
            .unwrap()
            .contains("World generated on build 765779"));
        assert_eq!(generated["status"], "ok");

        assert_eq!(
            value["file"]["parsed_lines"].as_u64().unwrap(),
            FULL_LOG.lines().count() as u64
        );
        assert_eq!(value["file"]["has_more"], false);
        assert_eq!(value["file"]["reset"], false);
    }

    #[test]
    fn mod_errors_stack_and_disabling_aggregate() {
        let temp = TempDir::new("errors");
        let path = temp.log();
        let log = "\
shard=Master vm=jit cluster=Cluster_Test
[00:00:00]: Starting Up
[00:00:01]: Registering Mods:
[00:00:01]: Mod: workshop-111 (Mod One) Loading modmain.lua
[00:00:02]: error calling Update in mod workshop-111 (Mod One): bad argument #1 to 'unpack' object 0x1111
LUA ERROR stack traceback:
    scripts/modmain.lua:12 in (main) (Lua) <1-20>
    scripts/other.lua:5 in (fn) (Lua) <1-10>
[00:00:03]: error calling Update in mod workshop-111 (Mod One): bad argument #1 to 'unpack' object 0x2222
LUA ERROR stack traceback:
    scripts/modmain.lua:12 in (main) (Lua) <1-20>
    scripts/other.lua:6 in (fn) (Lua) <1-10>
[00:00:04]: Disabling workshop-111 (Mod One) because it had an error.
[00:00:05]: Disabling workshop-111 (Mod One) because it had an error.
[00:00:06]: MOD ERROR: workshop-222 (Bad Mod): Mod: workshop-222 Error loading mod!
LUA ERROR stack traceback:
    scripts/modmain.lua:1 in (main) (Lua) <1-10>
";
        fs::write(&path, log).unwrap();
        let cache = LogStructCache::new();
        let value = parse(&cache, &path);
        let mods_load = stage(&value, "mods_load");
        assert_eq!(mods_load["status"], "error");

        let mod_one = step(mods_load, "mod:111").unwrap();
        assert_eq!(mod_one["status"], "disabled");
        assert_eq!(mod_one["target"]["hook"], "Update");
        let errors = mod_one["errors"].as_array().unwrap();
        let unpack = errors
            .iter()
            .find(|e| e["message"].as_str().unwrap().contains("bad argument"))
            .unwrap();
        assert_eq!(unpack["count"], 2);
        assert_eq!(unpack["first_ts"], "00:00:02");
        assert_eq!(unpack["last_ts"], "00:00:03");
        assert!(unpack["first_line"].as_u64().unwrap() < unpack["last_line"].as_u64().unwrap());
        let sample = unpack["sample_lines"].as_array().unwrap();
        assert!(!sample.is_empty());
        assert!(sample
            .iter()
            .any(|line| line.as_str().unwrap().contains("scripts/modmain.lua:12")));
        assert!(sample.len() <= MAX_SAMPLE_LINES);

        let disabling = errors
            .iter()
            .find(|e| {
                e["message"]
                    .as_str()
                    .unwrap()
                    .contains("Disabling workshop-111")
            })
            .unwrap();
        assert_eq!(disabling["count"], 2);
        assert_eq!(disabling["first_ts"], "00:00:04");
        assert_eq!(disabling["last_ts"], "00:00:05");

        let mod_two = step(mods_load, "mod:222").unwrap();
        assert_eq!(mod_two["status"], "error");
        let errors = mod_two["errors"].as_array().unwrap();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0]["count"], 1);
        assert!(errors[0]["message"]
            .as_str()
            .unwrap()
            .contains("MOD ERROR"));
        assert!(errors[0]["sample_lines"]
            .as_array()
            .unwrap()
            .iter()
            .any(|line| line.as_str().unwrap().contains("scripts/modmain.lua:1")));

        let mod_steps = mods_load["steps"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["kind"] == "mod")
            .count();
        assert_eq!(mod_steps, 2);
    }

    #[test]
    fn unknown_lines_are_preserved_in_other() {
        let temp = TempDir::new("unknown");
        let path = temp.log();
        fs::write(
            &path,
            "shard=Master vm=jit cluster=Cluster_Test\n\
             [00:00:00]: Starting Up\n\
             [00:00:01]: totally unknown line one\n\
             [00:00:02]: another strange thing\n",
        )
        .unwrap();
        let cache = LogStructCache::new();
        let value = parse(&cache, &path);
        let boot = stage(&value, "boot");
        let other = step(boot, "other").expect("other step");
        assert_eq!(other["kind"], "other");
        assert_eq!(other["count"], 2);
        assert_eq!(other["line_range"], json!([3, 4]));
        assert_eq!(boot["summary"]["lines"], 4);
    }

    #[test]
    fn incremental_append_and_partial_line() {
        let temp = TempDir::new("incremental");
        let path = temp.log();
        fs::write(
            &path,
            "shard=Master vm=jit cluster=Cluster_Test\n[00:00:00]: Starting Up\n",
        )
        .unwrap();
        let cache = LogStructCache::new();
        let first = parse(&cache, &path);
        assert_eq!(first["file"]["parsed_lines"], 2);
        assert_eq!(first["file"]["has_more"], false);
        let first_offset = first["file"]["parsed_offset"].as_u64().unwrap();
        assert_eq!(first_offset, first["file"]["size"].as_u64().unwrap());

        append(&path, "[00:00:01]: Running main.lua");
        let partial = parse(&cache, &path);
        assert_eq!(partial["file"]["parsed_lines"], 2);
        assert_eq!(partial["file"]["parsed_offset"], first_offset);
        assert_eq!(partial["file"]["has_more"], false);

        append(
            &path,
            "\n[00:00:02]: Mod: workshop-111 (X) Loading modmain.lua\n",
        );
        let rest = parse(&cache, &path);
        assert_eq!(rest["file"]["parsed_lines"], 4);
        assert_eq!(rest["file"]["has_more"], false);
        assert!(step(stage(&rest, "mods_load"), "mod:111").is_some());
        assert_eq!(stage(&rest, "mods_index")["status"], "ok");
    }

    #[test]
    fn truncate_and_inode_change_reset() {
        let temp = TempDir::new("reset");
        let path = temp.log();
        fs::write(
            &path,
            "shard=Master vm=jit cluster=Cluster_Test\n\
             [00:00:00]: Starting Up\n\
             [00:00:01]: Mod: workshop-111 (One) Loading modmain.lua\n",
        )
        .unwrap();
        let cache = LogStructCache::new();
        let first = parse(&cache, &path);
        assert!(step(stage(&first, "mods_load"), "mod:111").is_some());

        fs::write(
            &path,
            "shard=Master vm=jit cluster=Cluster_Test\n\
             [00:00:00]: Starting Up\n\
             [00:00:01]: Mod: workshop-2 (T) Loading modmain.lua\n",
        )
        .unwrap();
        let truncated = parse(&cache, &path);
        assert_eq!(truncated["file"]["reset"], true);
        assert!(step(stage(&truncated, "mods_load"), "mod:111").is_none());
        assert!(step(stage(&truncated, "mods_load"), "mod:2").is_some());
        assert_eq!(truncated["file"]["parsed_lines"], 3);

        let steady = parse(&cache, &path);
        assert_eq!(steady["file"]["reset"], false);

        let replacement = temp.0.join("replacement.log");
        fs::write(
            &replacement,
            "shard=Master vm=jit cluster=Cluster_Test\n\
             [00:00:00]: Starting Up\n\
             [00:00:01]: Mod: workshop-333 (Three) Loading modmain.lua\n",
        )
        .unwrap();
        fs::rename(&replacement, &path).unwrap();
        let replaced = parse(&cache, &path);
        assert_eq!(replaced["file"]["reset"], true);
        assert!(step(stage(&replaced, "mods_load"), "mod:2").is_none());
        assert!(step(stage(&replaced, "mods_load"), "mod:333").is_some());
    }

    #[test]
    fn multiple_runs_only_keep_latest() {
        let temp = TempDir::new("multirun");
        let path = temp.log();
        fs::write(
            &path,
            "shard=Master vm=jit cluster=Cluster_Test\n\
             [00:00:00]: Starting Up\n\
             [00:00:01]: Mod: workshop-111 (One) Loading modmain.lua\n",
        )
        .unwrap();
        let cache = LogStructCache::new();
        let first = parse(&cache, &path);
        assert!(step(stage(&first, "mods_load"), "mod:111").is_some());

        append(
            &path,
            "shard=Master vm=jit cluster=Cluster_Test\n\
             [00:00:00]: Starting Up\n\
             [00:00:01]: Mod: workshop-222 (Two) Loading modmain.lua\n",
        );
        let second = parse(&cache, &path);
        assert_eq!(second["file"]["reset"], true);
        assert!(step(stage(&second, "mods_load"), "mod:111").is_none());
        assert!(step(stage(&second, "mods_load"), "mod:222").is_some());
        assert_eq!(second["file"]["parsed_lines"], 6);
        assert_eq!(stage(&second, "boot")["line_range"][0], 4);

        let steady = parse(&cache, &path);
        assert_eq!(steady["file"]["reset"], false);

        append(
            &path,
            "[00:00:00]: Starting Up\n\
             [00:00:01]: Mod: workshop-333 (Three) Loading modmain.lua\n",
        );
        let third = parse(&cache, &path);
        assert_eq!(third["file"]["reset"], true);
        assert!(step(stage(&third, "mods_load"), "mod:222").is_none());
        assert!(step(stage(&third, "mods_load"), "mod:333").is_some());
    }

    #[test]
    fn budget_marks_has_more_and_continues() {
        let temp = TempDir::new("budget");
        let path = temp.log();
        let mut text = String::from("shard=Master vm=jit cluster=Cluster_Test\n");
        text.push_str("[00:00:00]: Starting Up\n");
        for index in 0..12 {
            text.push_str(&format!(
                "[00:00:01]: Mod: workshop-10{index} (Mod {index}) Loading modmain.lua\n"
            ));
        }
        fs::write(&path, &text).unwrap();
        let cache = LogStructCache::new();
        let total_lines = text.lines().count() as u64;
        let first = parse_budget(&cache, &path, 120);
        assert_eq!(first["file"]["has_more"], true);
        assert!(first["file"]["parsed_offset"].as_u64().unwrap() < first["file"]["size"].as_u64().unwrap());
        let mut last = first;
        let mut rounds = 0;
        while last["file"]["has_more"] == true && rounds < 64 {
            last = parse_budget(&cache, &path, 120);
            rounds += 1;
        }
        assert!(!last["file"]["has_more"].as_bool().unwrap(), "{last}");
        assert_eq!(last["file"]["parsed_lines"].as_u64().unwrap(), total_lines);
        let mods = stage(&last, "mods_load")["steps"].as_array().unwrap();
        assert_eq!(
            mods.iter().filter(|s| s["kind"] == "mod").count(),
            12
        );
    }

    #[test]
    fn normalize_message_removes_timestamps_and_addresses() {
        let normalized = normalize_message(
            "[00:00:12]: bad argument #1 to 'unpack' at 0xdeadbeef ts=1797443601.547",
        );
        assert_eq!(
            normalized,
            "bad argument #1 to 'unpack' at 0xADDR ts=<ts>"
        );
    }

    #[test]
    fn range_reads_one_based_lines_without_whole_file_read() {
        let temp = TempDir::new("range");
        let path = temp.log();
        let text: String = (1..=10).map(|n| format!("line {n}\n")).collect();
        fs::write(&path, text).unwrap();
        assert_eq!(
            read_range_lines(&path, 3, 4),
            vec!["line 3", "line 4", "line 5", "line 6"]
        );
        assert_eq!(read_range_lines(&path, 9, 5), vec!["line 9", "line 10"]);
        assert!(read_range_lines(&path, 11, 5).is_empty());
        assert!(read_range_lines(&path, 0, 5).is_empty());
    }

    #[test]
    fn stopped_status_override_only_when_not_running() {
        let temp = TempDir::new("running");
        let path = temp.log();
        fs::write(
            &path,
            "shard=Master vm=jit cluster=Cluster_Test\n\
             [00:00:00]: Starting Up\n\
             [00:00:01]: Running main.lua\n",
        )
        .unwrap();
        let cache = LogStructCache::new();

        let running = parse_with_running(&cache, &path, true);
        assert_eq!(stage(&running, "boot")["status"], "ok");
        assert_eq!(stage(&running, "mods_index")["status"], "running");
        assert_eq!(stage(&running, "mods_load")["status"], "pending");
        assert_eq!(stage(&running, "runtime")["status"], "pending");

        let stopped = parse_with_running(&cache, &path, false);
        let stages = stopped["stages"].as_array().unwrap();
        assert_eq!(stages.len(), 6);
        assert!(
            stages.iter().all(|item| item["status"] == "stopped"),
            "{stopped}"
        );
        // stage 与 running/pending step 覆盖为 stopped；summary / file 内容保持原解析结果。
        assert_eq!(
            stage(&stopped, "mods_index")["summary"],
            stage(&running, "mods_index")["summary"]
        );
        let stopped_steps = stage(&stopped, "mods_index")["steps"].as_array().unwrap();
        let running_steps = stage(&running, "mods_index")["steps"].as_array().unwrap();
        assert_eq!(stopped_steps.len(), running_steps.len());
        assert_eq!(stopped_steps[0]["id"], running_steps[0]["id"]);
        assert_eq!(stopped_steps[0]["status"], "stopped");
        assert_eq!(running_steps[0]["status"], "running");
        assert_eq!(stopped["file"], running["file"]);

        // 运行中切回解析状态（同一缓存 offset 不重放）。
        let resumed = parse_with_running(&cache, &path, true);
        assert_eq!(stage(&resumed, "boot")["status"], "ok");
        assert_eq!(stage(&resumed, "mods_index")["status"], "running");
    }

    #[test]
    fn stopped_status_override_recurses_into_steps_and_children() {
        let temp = TempDir::new("running-steps");
        let path = temp.log();
        fs::write(
            &path,
            "shard=Master vm=jit cluster=Cluster_Test\n\
             [00:00:00]: Starting Up\n\
             [00:00:01]: Mod: workshop-111 (Mod One) Loading modworldgenmain.lua\n\
             [00:00:01]: Mod: workshop-111 (Mod One)   Mod had no modworldgenmain.lua. Skipping.\n\
             [00:00:01]: Mod: workshop-111 (Mod One) Loading modmain.lua\n\
             [00:00:02]: error calling Update in mod workshop-111 (Mod One): boom\n\
             [00:00:03]: Mod: workshop-222 (Mod Two) Loading modmain.lua\n\
             [00:00:04]: Loading world: session/X\n\
             [00:00:05]: Mod: workshop-333 (Mod Three) Loading modmain.lua\n",
        )
        .unwrap();
        let cache = LogStructCache::new();

        let running = parse_with_running(&cache, &path, true);
        assert_eq!(find_step_any(&running, "mod:111").unwrap()["status"], "error");
        assert_eq!(
            find_step_any(&running, "mod:111:modworldgenmain").unwrap()["status"],
            "skipped"
        );
        assert_eq!(
            find_step_any(&running, "mod:111:modmain").unwrap()["status"],
            "ok"
        );
        assert_eq!(find_step_any(&running, "mod:222").unwrap()["status"], "ok");
        assert_eq!(find_step_any(&running, "mod:333").unwrap()["status"], "running");
        assert_eq!(
            find_step_any(&running, "mod:333:modmain").unwrap()["status"],
            "running"
        );
        assert_eq!(find_step_any(&running, "world").unwrap()["status"], "running");
        assert!(collect_step_statuses(&running)
            .iter()
            .any(|(_, status)| status == "running"));
        assert!(collect_step_statuses(&running)
            .iter()
            .any(|(_, status)| status == "ok"));
        assert!(collect_step_statuses(&running)
            .iter()
            .any(|(_, status)| status == "error"));

        let stopped = parse_with_running(&cache, &path, false);
        assert!(stopped["stages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["status"] == "stopped"));
        let statuses = collect_step_statuses(&stopped);
        assert!(
            statuses
                .iter()
                .all(|(_, status)| status != "running" && status != "pending"),
            "{statuses:?}"
        );
        // 历史 ok / error / skipped 保留，running/pending 的子节点改为 stopped。
        assert_eq!(find_step_any(&stopped, "mod:111").unwrap()["status"], "error");
        assert_eq!(
            find_step_any(&stopped, "mod:111:modworldgenmain").unwrap()["status"],
            "skipped"
        );
        assert_eq!(
            find_step_any(&stopped, "mod:111:modmain").unwrap()["status"],
            "ok"
        );
        assert_eq!(find_step_any(&stopped, "mod:222").unwrap()["status"], "ok");
        assert_eq!(
            find_step_any(&stopped, "mod:222:modmain").unwrap()["status"],
            "ok"
        );
        assert_eq!(find_step_any(&stopped, "mod:333").unwrap()["status"], "stopped");
        assert_eq!(
            find_step_any(&stopped, "mod:333:modmain").unwrap()["status"],
            "stopped"
        );
        assert_eq!(find_step_any(&stopped, "world").unwrap()["status"], "stopped");
        // errors 内容不变。
        assert_eq!(
            find_step_any(&stopped, "mod:111").unwrap()["errors"],
            find_step_any(&running, "mod:111").unwrap()["errors"]
        );

        // 运行中切回原解析状态。
        let resumed = parse_with_running(&cache, &path, true);
        assert_eq!(find_step_any(&resumed, "mod:333").unwrap()["status"], "running");
        assert_eq!(
            find_step_any(&resumed, "mod:333:modmain").unwrap()["status"],
            "running"
        );
    }

    #[test]
    #[ignore = "需要 DSTJIT_LOG_SAMPLE 指向真实大日志样本"]
    fn parses_real_sample_in_bounded_requests() {
        let Some(sample) = std::env::var_os("DSTJIT_LOG_SAMPLE").map(PathBuf::from) else {
            return;
        };
        let cache = LogStructCache::new();
        let mut value = structured_for_path(
            &cache,
            &sample,
            "Cluster_Sample",
            "Master",
            MAX_BYTES_PER_REQUEST,
            true,
        );
        let mut rounds = 0;
        while value["file"]["has_more"] == true && rounds < 1000 {
            value = structured_for_path(
                &cache,
                &sample,
                "Cluster_Sample",
                "Master",
                MAX_BYTES_PER_REQUEST,
                true,
            );
            rounds += 1;
        }
        let json = serde_json::to_string(&value).unwrap();
        eprintln!(
            "lines={} rounds={} json_bytes={}",
            value["file"]["parsed_lines"], rounds, json.len()
        );
        assert_eq!(value["file"]["has_more"], false);
        assert!(json.len() < 4 * 1024 * 1024, "structured json={} bytes", json.len());
        assert_eq!(value["stages"].as_array().unwrap().len(), 6);
    }
}
