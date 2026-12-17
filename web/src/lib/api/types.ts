/** 与 `dstjit serve` 17a/17c 的最终 JSON 形状对齐（docs/19、docs/20）。 */

export type JsonValue =
  | null
  | boolean
  | number
  | string
  | JsonValue[]
  | { [key: string]: JsonValue }

export type HealthResponse = {
  ok: boolean
  version: string
  uptime_s: number
}

export type LastExit = {
  shard: string
  code: number | null
  signal: number | null
  at: number
  reason: string
}

export type ServerState = {
  running: boolean
  pids: Record<string, number>
  vm: string | null
  cluster: string | null
  dir: string
  uptime_s: number
  last_exit: LastExit | null
  /** 配置有效值：下一次 start 是否注入 tick 耗时探针。 */
  tick_probe: boolean
  /** 当前这次运行是否真的在采样（运行中且启动时探针开启）。 */
  tick_active: boolean
  /** 当前/最近一次受控运行的标识；从未启动为 0。 */
  run_id: number
}

export type MetricSample = {
  /** Unix 秒；图表上换算成相对秒。 */
  t: number
  /** 顶层总和（所有 shard）。 */
  cpu_pct: number
  rss_kb: number
  /** 分项；某个 shard 不在数组里表示该时刻没有采样，图表断线。 */
  shards?: MetricShard[]
}

export type MetricShard = {
  name: string
  cpu_pct: number
  rss_kb: number
  /** 按核心拆分；缺省时 CPU 图回退到 shard 总值。 */
  cores?: MetricCore[]
}

export type MetricCore = {
  core: number
  cpu_pct: number
}

export type ConnectResponse = {
  cluster: string
  world_name: string
  ip: string
  port: number
  command: string
  max_players: number
  shard: string
}

export type MetricsResponse = {
  samples: MetricSample[]
  interval_s: number
}

/** `/api/tick` 的一条窗口统计；单位毫秒（`max` 可能包含一次性长停顿）。 */
export type TickSample = {
  t: number
  n: number
  avg: number
  p50: number
  p95: number
  p99: number
  max: number
}

export type TickShard = {
  shard: string
  /** `series` 最后一条；没有样本时为 null。 */
  window: TickSample | null
  series: TickSample[]
  /** 正常退出后才有；运行中为 null。 */
  total: TickSample | null
}

export type TickResponse = {
  enabled: boolean
  shards: TickShard[]
}

export type SystemResponse = {
  mem_total_kb: number
  cpu_count: number
}

export type LogsResponse = {
  cluster?: string | null
  shard?: string
  path?: string
  lines: string[]
}

export type StructuredLogStatus =
  | 'pending'
  | 'running'
  | 'ok'
  | 'warn'
  | 'error'
  | 'skipped'
  | 'disabled'
  | 'stopped'

export type StructuredLogKind =
  | 'phase'
  | 'mod'
  | 'modworldgenmain'
  | 'modmain'
  | 'modimport'
  | 'hook'
  | 'world'
  | 'error'
  | 'other'

export type StructuredLogTarget = {
  workshop: string | null
  name: string | null
  path: string | null
  hook: string | null
}

export type StructuredLogError = {
  message: string
  count: number
  first_ts: string | null
  last_ts: string | null
  first_line: number
  last_line: number
  sample_lines: string[]
}

export type StructuredLogStep = {
  id: string
  parent_id: string | null
  kind: StructuredLogKind
  title: string
  target: StructuredLogTarget
  status: StructuredLogStatus
  started_at: string | null
  ended_at: string | null
  line_range: [number, number]
  count: number
  children: StructuredLogStep[]
  errors: StructuredLogError[]
}

export type StructuredLogStage = {
  id: 'boot' | 'mods_index' | 'mods_load' | 'world_load' | 'worldgen' | 'runtime'
  title: string
  status: StructuredLogStatus
  started_at: string | null
  ended_at: string | null
  line_range: [number, number]
  summary: { steps: number; ok: number; warn: number; error: number; lines: number }
  steps: StructuredLogStep[]
}

export type StructuredLogsResponse = {
  cluster?: string | null
  shard: string
  path: string
  file: {
    size: number
    mtime: number
    parsed_offset: number
    parsed_lines: number
    has_more: boolean
    reset: boolean
  }
  generated_at: number
  stages: StructuredLogStage[]
}

export type LogsRangeResponse = {
  cluster?: string | null
  shard?: string
  path?: string
  start: number
  lines: string[]
}

export type ConsoleShard = {
  name: string
  is_master: boolean
  channel_ready: boolean
  log_path: string
  log_exists: boolean
}

export type ConsoleShardsResponse = {
  cluster: string | null
  shards: ConsoleShard[]
}

export type ConsoleCmdRequest = {
  text: string
  shard: string
}

export type ConsoleCmdSent = {
  shard: string
  ok: boolean
  lines: string[]
}

export type ConsoleCmdResponse = {
  sent: ConsoleCmdSent[]
  error: string | null
}

export type ModRecord = {
  id: string
  name: string
  size_kb: number
  /** shard 名 → 是否启用。 */
  enabled: Record<string, boolean>
  installed: boolean
  /** `POST /api/mods/add` 的响应会带本次实际写入的 shard。 */
  enabled_now?: string[]
}

export type ModsResponse = {
  mods: ModRecord[]
}

export type ModDownloadState = 'pending' | 'running' | 'succeeded' | 'failed'

/** `POST /api/mods/add` 立即返回的异步下载任务。 */
export type ModDownloadStart = {
  job: string
}

/** `GET /api/mods/jobs/{job}`。 */
export type ModDownloadJob = {
  job: string
  /** 规范化后的 modid。 */
  id: string
  state: ModDownloadState
  /** Unix 秒。 */
  started_at: number
  /** Unix 秒；未结束为 null。 */
  ended_at: number | null
  /** 最近 50 行 CLI/steamcmd 输出。 */
  output_tail: string[]
  error: string | null
}

export type ModQueueAction = 'download' | 'update'

export type ModQueueRunning = {
  id: string
  action: ModQueueAction
  percent: number | null
  started_at: number
  last_progress_at: number
  deadline: number | null
}

export type ModQueuePending = {
  id: string
  action: ModQueueAction
}

export type ModQueueRecent = {
  id: string
  action: ModQueueAction
  state: 'succeeded' | 'failed'
  error: string | null
  ended_at: number
}

export type ModQueueResponse = {
  running: ModQueueRunning | null
  pending: ModQueuePending[]
  recent: ModQueueRecent[]
  stats: { done: number; failed: number }
}

export type ModQueueEnqueueResponse = {
  queued: number
  pending: number
}

export type ModQueueRequest =
  | { action: ModQueueAction; ids: string[] }
  | { action: ModQueueAction; all: true }

export type SaveShard = {
  name: string
  is_master: boolean
}

/** `GET /api/saves` 直接返回数组。 */
export type SaveEntry = {
  cluster: string
  shards: SaveShard[]
  active: boolean
  size_mb: number
  /** Unix 秒。 */
  mtime: number
  running: boolean
}

/** `GET /api/saves/active`；未应用存档时后端返回 404。 */
export type ActiveSaveResponse = {
  cluster: string
}

/** `POST /api/saves/upload?overwrite=1`：后端解包后返回新建/覆盖的存档。 */
export type UploadSaveResponse = {
  cluster?: string
  active_cluster?: string
  name?: string
  overwritten?: boolean
  size_mb?: number
}

export type ApplySaveResponse = {
  active_cluster: string
  restart_required: boolean
  message?: string
}

export type DeleteSaveResponse = {
  ok: boolean
  cluster: string
  active_cleared: boolean
}

/**
 * 17c 的字段元数据（cluster.ini / server.ini / dstjit.json 共用）。
 *
 * `range` 只用于 int/float；`options` 只用于 enum（后端当前给字符串数组）。
 * `danger` 字段提交时必须带 `confirm: true`。
 */
export type FieldType = 'bool' | 'int' | 'enum' | 'string' | 'float' | 'map'

export type FieldSchema = {
  key: string
  /** 部分来源与 key 同名；label 为空时作为回退文案。 */
  name?: string
  section: string
  type: FieldType
  default?: JsonValue
  range?: { min: number; max: number }
  options?: Array<string | number | { value: string | number; label: string }>
  label: string
  help?: string
  edit: 'editable' | 'readonly'
  restart: boolean
  danger: boolean
  /** `dstjit.json` 的路径类字段：后端会做存在性校验。 */
  path?: boolean
}

export type SchemaResponse = {
  kind?: string
  file?: string
  path?: string
  cluster?: string
  shard?: string
  fields: FieldSchema[]
}

export type ValuesResponse = {
  kind?: string
  file?: string
  path?: string
  cluster?: string
  shard?: string
  exists?: boolean
  values: Record<string, JsonValue>
}

export type ConfigValuesResponse = {
  path: string
  exists: boolean
  values: Record<string, JsonValue>
}

export type WriteResponse = {
  written: string[]
  restart_required: boolean
  backup: string | null
  /** 旧版后端可能省略；渲染前按空数组处理。 */
  backups?: string[]
  ok?: boolean
  shards?: string[]
  errors?: Array<{ shard: string; error: string }>
}

export type ModOptionChoice =
  | string
  | number
  | {
      value?: string | number
      data?: string | number | boolean | null
      label?: string
      description?: string
    }

export type ModOptionType = 'number' | 'string' | 'boolean' | 'select' | 'multi'

/** `GET /api/saves/{cluster}/{shard}/mods` 里每个模组的设置项元数据。 */
export type ModOption = {
  key?: string
  name?: string
  label?: string
  type?: ModOptionType | string
  default?: JsonValue
  options?: ModOptionChoice[]
  range?: { min: number; max: number }
  min?: number
  max?: number
}

export type SaveMod = {
  id: string
  name?: string
  enabled: boolean
  installed?: boolean
  mismatch?: string[]
  options?: ModOption[] | Record<string, Omit<ModOption, 'key'>>
  values?: Record<string, JsonValue>
  /** 兼容 configuration_options 命名。 */
  configuration_options?: Record<string, JsonValue>
}

export type SaveModsResponse = {
  cluster?: string
  shards?: string[]
  inconsistent?: boolean
  inconsistent_shards?: string[]
  mods?: SaveMod[] | Record<string, Omit<SaveMod, 'id'>>
}

export type ModUpdateInfo = {
  id: string
  installed_manifest: string | null
  latest_manifest: string | null
  latest_time_updated: number | null
  update_available: boolean
}

export type ModUpdatesResponse = {
  mods: ModUpdateInfo[]
  checked_at: number
}

export type SaveModWriteRequest = {
  enabled?: boolean
  options?: Record<string, JsonValue>
}

export type PluginsResponse = {
  plugins: string[]
}

export type DevProject = {
  folder: string
  path: string
  name: string
  description: string
  author: string
  version: string
  api_version: number | string | null
  client_only_mod: boolean
  all_clients_require_mod: boolean
  valid: boolean
  errors: string[]
}

export type DevProjectsResponse = {
  projects: DevProject[]
}

export type DevTemplate = {
  id: string
  title: string
  files: string[]
  addable: boolean
  creatable?: boolean
  fields: string[]
}

export type DevTemplatesResponse = {
  templates: DevTemplate[]
}

export type DevProjectType = 'all_clients' | 'server_only'

export type DevProjectCreateRequest = {
  folder: string
  name?: string
  description?: string
  author?: string
  version?: string
  type: DevProjectType
  template?: string
  prefabName?: string
  widgetName?: string
  charName?: string
  gitName?: string
  gitEmail?: string
}

export type DevProjectCreateResponse = {
  ok: boolean
  folder: string
  path: string
  files: string[]
  name?: string
  description?: string
  author?: string
  version?: string
  api_version?: number
  client_only_mod?: boolean
  all_clients_require_mod?: boolean
}

export type DevProjectUpdateRequest = {
  name?: string
  description?: string
  author?: string
  version?: string
  type?: DevProjectType
}

export type DevProjectUpdateResponse = DevProject & {
  ok: boolean
}

export type DevAddTemplateRequest = {
  template: string
  name?: string
}

export type DevAddTemplateResponse = {
  ok: boolean
  folder: string
  template: string
  name?: string
  path: string
  files: string[]
  open?: string
  modmain_updated?: boolean
}

export type DevMkdirRequest = {
  path: string
}

export type DevMkdirResponse = {
  ok: boolean
  path: string
}

export type DevFileEntry = {
  path: string
  type: 'file' | 'dir'
  size: number
}

export type DevFilesResponse = {
  files: DevFileEntry[]
}

export type DevFileResponse = {
  path: string
  content: string
  size: number
}

export type DevFileWriteRequest = {
  path: string
  content: string
}

export type DevFileWriteResponse = {
  ok: boolean
  path: string
  size: number
}

export type ApiToken = {
  id: string
  name: string
  /** Unix 秒。 */
  created_at: number
  /** Unix 秒；从未使用为 null。 */
  last_used_at: number | null
}

export type TokensResponse = {
  tokens: ApiToken[]
}

export type CreateTokenRequest = {
  name: string
}

export type CreateTokenResponse = {
  id: string
  name: string
  /** 明文只在创建响应返回一次。 */
  token: string
  /** Unix 秒。 */
  created_at: number
}

export type GitIdentity = {
  name: string
  email: string
}

export type GitGlobalConfigResponse = GitIdentity

export type GitGlobalConfigRequest = {
  name?: string | null
  email?: string | null
}

export type DevProjectGitConfigResponse = {
  folder: string
  local: GitIdentity
  global: GitIdentity
  effective: GitIdentity
}

export type DevProjectGitConfigRequest = {
  name?: string | null
  email?: string | null
  useGlobal?: boolean
}

export type Player = {
  shard: string
  userid: string
  name: string
  prefab: string
  admin: boolean
  onworld: boolean
}

export type PlayersResponse = {
  shards: string[]
  players: Player[]
  errors: Array<{ shard: string; error: string }>
}

export type Item = {
  prefab: string
  name_en: string
  name_zh: string
  icon?: string
  atlas?: string
  uv?: [number, number, number, number]
}

export type ItemsResponse = {
  count: number
  items: Item[]
}

export type GiveResponse = {
  result: string
  userid: string
  prefab: string
  count: number
  shard: string
}

export type KickResponse = {
  result: 'OK' | 'ERR_PLAYER' | string
  userid: string
  shard: string
}

export type ScheduleStatus = 'ok' | 'skipped' | 'error'

export type ScheduleLastRun = {
  at: number
  status: ScheduleStatus
  error: string | null
  output?: string
}

export type Schedule = {
  id: string
  name: string
  type: 'lua'
  cron: string
  enabled: boolean
  target: { shard: string }
  script: string
  created_at?: number
  updated_at?: number
  next_run: number | null
  last_run: ScheduleLastRun | null
}

export type SchedulesResponse = {
  schedules: Schedule[]
}

export type SchedulePreviewResponse = {
  next: number[]
}

export type ScheduleRunResponse = {
  status: ScheduleStatus
  error?: string | null
}

export type ScheduleWriteBody = {
  name: string
  cron: string
  script: string
  target: { shard: string }
  enabled?: boolean
  type?: 'lua'
}

export type StartRequest = {
  vm?: 'jit' | 'puc'
  /** 新契约：要启动的 shard 列表。 */
  shards?: string[]
  /** 兼容 17a 的单 shard/``all`` 参数。 */
  shard?: string
  cluster?: string
  skip_sign?: boolean
}

export type StopRequest = {
  /** 只停这些 shard；缺省停全部。 */
  shards?: string[]
  graceful?: boolean
  timeout_s?: number
}

export type StartResponse = {
  ok: boolean
  running: boolean
  pids: Record<string, number>
  vm: string
  cluster: string
}

export type StopResponse = {
  ok: boolean
  last_exit: LastExit | null
}

export type DeleteModResponse = {
  ok: boolean
  id: string
  removed: boolean
  purged: string[]
}

/** `dstjit doctor --json` 的单项结果（`level` 与 PASS/WARN/FAIL 一一对应）。 */
export type DoctorLevel = 'ok' | 'warn' | 'fail'

export type DoctorCheck = {
  name: string
  level: DoctorLevel
  evidence: string
}

export type DoctorSummary = {
  ok: number
  warn: number
  fail: number
}

/** `GET /api/doctor`。 */
export type DoctorResponse = {
  ok: boolean
  checks: DoctorCheck[]
  summary: DoctorSummary
  raw_exit: number
  /** 子进程 stderr 尾部；为普通样例时可能缺省。 */
  stderr_tail?: string
}

/** `GET /api/install`：`dstjit status --json` 的安装态字段 + `ok`。 */
export type InstallResponse = {
  ok: boolean
  dir: string
  installed: boolean
  wrapper: boolean
  real_elf: boolean
  libs: {
    injector: boolean
    host: boolean
    luajit: boolean
  }
  signatures: boolean
  config: boolean
  binary_sha256: string | null
  build_id: string | null
}
