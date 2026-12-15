import type {
  ApiToken,
  ConsoleCmdResponse,
  ConsoleShardsResponse,
  CreateTokenResponse,
  DoctorCheck,
  DevProject,
  DevProjectGitConfigResponse,
  DevTemplate,
  FieldSchema,
  GitIdentity,
  Item,
  JsonValue,
  LogsResponse,
  MetricsResponse,
  ModOption,
  ModRecord,
  Player,
  PlayersResponse,
  SaveMod,
  SaveModsResponse,
  Schedule,
  SchedulePreviewResponse,
  ScheduleRunResponse,
  ScheduleWriteBody,
  SaveEntry,
  SchemaResponse,
  TickResponse,
  TickSample,
  ValuesResponse,
  WriteResponse,
} from '../lib/api/types'

const nowSec = () => Math.floor(Date.now() / 1000)

function field(input: Partial<FieldSchema> & Pick<FieldSchema, 'key' | 'section' | 'type' | 'label'>): FieldSchema {
  return {
    default: '',
    help: '',
    edit: 'editable',
    restart: true,
    danger: false,
    ...input,
  }
}

/* ── 存档与 shard ───────────────────────────────────────────────────── */

export const CLUSTERS = ['Cluster_Alpha', 'Cluster_Beta', 'Cluster_Winter'] as const
export type ClusterName = (typeof CLUSTERS)[number]

export const SHARDS = [
  { name: 'Master', is_master: true },
  { name: 'Caves', is_master: false },
]

const SAVE_META: Record<ClusterName, { size_mb: number; mtime: number }> = {
  Cluster_Alpha: { size_mb: 182.44, mtime: nowSec() - 3600 * 5 },
  Cluster_Beta: { size_mb: 96.12, mtime: nowSec() - 3600 * 26 },
  Cluster_Winter: { size_mb: 244.03, mtime: nowSec() - 3600 * 72 },
}

const UPLOADED_SAVES: SaveEntry[] = []

export type MockServer = {
  running: boolean
  pids: Record<string, number>
  vm: string
  cluster: string | null
  uptimeStart: number
  metricsEnd: number
  /** 当前/最近一次运行标识；每次 start 递增。 */
  runId: number
  /** 停机时冻结的曲线；下次 start 时清空。 */
  metricsFrozen: MetricsResponse | null
  lastExit: {
    shard: string
    code: number | null
    signal: number | null
    at: number
    reason: string
  } | null
  activeCluster: string | null
  mods: ModRecord[]
}

export const server: MockServer = {
  running: true,
  pids: { Master: 42117, Caves: 42118 },
  vm: 'jit',
  cluster: 'Cluster_Alpha',
  uptimeStart: nowSec() - 3 * 3600 - 42 * 60,
  metricsEnd: nowSec(),
  runId: 1,
  metricsFrozen: null,
  lastExit: {
    shard: 'Caves',
    code: 1,
    signal: null,
    at: nowSec() - 3600 * 4,
    reason: 'exited',
  },
  activeCluster: 'Cluster_Alpha',
  mods: [
    {
      id: '378160973',
      name: 'Global Positions',
      size_kb: 842,
      enabled: { Master: true, Caves: true },
      installed: true,
    },
    {
      id: '351325790',
      name: 'Combined Status',
      size_kb: 316,
      enabled: { Master: true, Caves: false },
      installed: true,
    },
    {
      id: '378160974',
      name: 'Show Me',
      size_kb: 1204,
      enabled: { Master: false, Caves: true },
      installed: true,
    },
    {
      id: '1595631294',
      name: 'Insight',
      size_kb: 2280,
      enabled: { Master: true, Caves: true },
      installed: false,
    },
    {
      id: 'workshop-1595631295',
      name: 'Workshop Insight',
      size_kb: 2280,
      enabled: { Master: false, Caves: false },
      installed: false,
    },
  ],
}

export function saves(): SaveEntry[] {
  const known = CLUSTERS.map((cluster) => ({
    cluster,
    shards: SHARDS,
    active: server.activeCluster === cluster,
    size_mb: SAVE_META[cluster].size_mb,
    mtime: SAVE_META[cluster].mtime,
    running: server.running && server.cluster === cluster,
  }))
  return [...known, ...UPLOADED_SAVES].sort((left, right) =>
    left.cluster.localeCompare(right.cluster),
  )
}

export function uploadSave(
  filename: string,
  size: number,
  overwrite: boolean,
): { result?: { cluster: string; overwritten: boolean; size_mb: number }; error?: { status: number; message: string } } {
  if (!/\.zip$/i.test(filename)) {
    return { error: { status: 400, message: 'only .zip archives are accepted' } }
  }
  const base = filename.replace(/\.zip$/i, '').trim()
  if (!base) return { error: { status: 400, message: 'empty archive name' } }
  const cluster = base.startsWith('Cluster_') ? base : `Cluster_${base}`
  const exists = saves().some((save) => save.cluster === cluster)
  if (exists && !overwrite) {
    return { error: { status: 409, message: `存档已存在: ${cluster}` } }
  }
  const sizeMb = Math.max(0.01, Math.round((size / 1_048_576) * 100) / 100)
  if ((CLUSTERS as readonly string[]).includes(cluster)) {
    SAVE_META[cluster as ClusterName] = { size_mb: sizeMb, mtime: nowSec() }
    return { result: { cluster, overwritten: exists && overwrite, size_mb: sizeMb } }
  }
  const existing = UPLOADED_SAVES.find((save) => save.cluster === cluster)
  if (existing) {
    existing.size_mb = sizeMb
    existing.mtime = nowSec()
  } else {
    UPLOADED_SAVES.push({
      cluster,
      shards: SHARDS,
      active: server.activeCluster === cluster,
      size_mb: sizeMb,
      mtime: nowSec(),
      running: false,
    })
  }
  return { result: { cluster, overwritten: exists && overwrite, size_mb: sizeMb } }
}

/* ── 指标与日志 ─────────────────────────────────────────────────────── */

export function metrics(window: number): MetricsResponse {
  const names = Object.keys(server.pids).sort()
  const end = nowSec()
  const count = Math.max(1, Math.min(600, Math.floor(window) || 600))
  if (!server.running || names.length === 0) {
    // 后端 stop 只冻结采样：保留停机前曲线；从未启动时为空。
    return server.metricsFrozen ?? { samples: [], interval_s: 1 }
  }
  const samples = []
  for (let i = 0; i < count; i += 1) {
    const phase = i - (count - 1)
    const cpu =
      46 +
      17 * Math.sin(i / 37) +
      8 * Math.sin(i / 11 + 1.3) +
      5 * Math.sin(i / 5.3) +
      (i > count - 90 ? 6 : 0)
    const rssKb =
      548 * 1024 +
      18 * 1024 * Math.sin(i / 83) +
      7 * 1024 * Math.sin(i / 19 + 0.8) +
      (i > count - 120 ? 9 * 1024 : 0)
    const firstRatio = names.length === 1 ? 1 : 0.68
    const shards = names.flatMap((name, index) => {
      const ratio = names.length === 1 ? 1 : index === 0 ? firstRatio : 0.32 / (names.length - 1)
      // 偶尔缺一个非首个 shard：验证 connectNulls=false 的断线行为。
      if (index > 0 && i % 47 === 0 && i <= count - 5) return []
      return [
        {
          name,
          cpu_pct: Math.max(1, Math.round(cpu * ratio * 10) / 10),
          rss_kb: Math.round(rssKb * ratio),
          cores: (() => {
            const shardCpu = Math.max(1, Math.round(cpu * ratio * 10) / 10)
            const coreCount = names.length === 1 ? 4 : 2
            return Array.from({ length: coreCount }, (_, core) => {
              const share = 1 / coreCount
              const wobble = 1 + 0.35 * Math.sin(i / (7 + core * 3) + core * 1.7)
              return {
                core,
                cpu_pct: Math.max(0.1, Math.round(shardCpu * share * wobble * 10) / 10),
              }
            })
          })(),
        },
      ]
    })
    samples.push({
      t: end + phase,
      cpu_pct: Math.max(2, Math.round(shards.reduce((sum, item) => sum + item.cpu_pct, 0) * 10) / 10),
      rss_kb: Math.max(64 * 1024, shards.reduce((sum, item) => sum + item.rss_kb, 0)),
      shards,
    })
  }
  return { samples, interval_s: 1 }
}

/* ── tick 耗时探针 ──────────────────────────────────────────────────── */

/** mock 探针开关；改 false 可验证 `/api/tick` 的关闭样例与空态。 */
export const mockTick = { enabled: true }

function mockTickSample(index: number, t: number): TickSample {
  const wave = (period: number, phase: number) => Math.sin(index / period + phase)
  const p50 = Math.max(0.05, 0.215 + 0.025 * wave(9, 0.3))
  const p95 = Math.max(p50, 0.45 + 0.16 * wave(17, 1.1))
  const spike = index > 0 && index % 31 === 0 ? 2.6 : 0
  const p99 = Math.max(p95, 0.78 + 0.32 * wave(23, 2.2) + spike)
  const avg = Math.max(p50, 0.28 + 0.04 * wave(13, 0.7) + spike * 0.05)
  const max = Math.max(p99, index % 47 === 0 ? 118.256 : p99 * 1.8)
  return {
    t,
    n: 600,
    avg: Math.round(avg * 1000) / 1000,
    p50: Math.round(p50 * 1000) / 1000,
    p95: Math.round(p95 * 1000) / 1000,
    p99: Math.round(p99 * 1000) / 1000,
    max: Math.round(max * 1000) / 1000,
  }
}

/** `/api/tick` 开启样例：按 serve 的每 600 tick 一个窗口生成固定序列。 */
export function tickEnabledSample(shard: string | null): TickResponse {
  const running = Object.keys(server.pids).sort()
  if (shard && !running.includes(shard)) return { enabled: true, shards: [] }
  const names = shard ? [shard] : running
  const end = nowSec()
  const count = 42
  const shards = names.map((name) => {
    const offset = name === 'Master' ? 0 : 5
    const series = Array.from({ length: count }, (_, index) =>
      mockTickSample(index + offset, end - (count - 1 - index) * 20),
    )
    const window = series[series.length - 1] ?? null
    const total: TickSample = {
      t: end,
      n: name === 'Master' ? 17926 : 8940,
      avg: 0.306,
      p50: 0.224,
      p95: 0.573,
      p99: 1.047,
      max: 301.962,
    }
    return { shard: name, window, series, total }
  })
  return { enabled: true, shards }
}

/** `/api/tick` 关闭样例。 */
export function tickDisabledSample(): TickResponse {
  return { enabled: false, shards: [] }
}

export function tick(shard: string | null): TickResponse {
  // `enabled` 与实际采集一致：探针开启且实例运行中。
  if (!mockTick.enabled || !server.running) return tickDisabledSample()
  return tickEnabledSample(shard)
}

export function systemInfo() {
  return { mem_total_kb: 16 * 1024 * 1024, cpu_count: 8 }
}

/** /api/connect 的 mock：没有运行中的实例时返回 null（handler 转 404）。 */
export function connectInfo() {
  if (!server.running || !server.activeCluster) return null
  const ip = '127.0.0.1'
  const port = 10999
  return {
    cluster: server.activeCluster,
    world_name: 'DSTJIT World',
    ip,
    port,
    command: `c_connect("${ip}", ${port})`,
    max_players: 8,
    shard: 'Master',
  }
}

const LOG_TEMPLATES: Array<[level: string, text: string]> = [
  ['INFO', 'dstjit-host: config: lua_vm_type=jit disable_jit_when_server=true fail_safe=run_game_and_log_error'],
  ['INFO', 'dstjit-host: injector startup hook armed at chdir("../data")'],
  ['INFO', 'dstjit-host: Inject start, anchor lua_newstate resolved'],
  ['INFO', 'dstjit-vm: CreateLuaStateForCurrentVm(vm=jit) -> LuaJIT state'],
  ['INFO', 'dstjit-compat: string.dump PUC 5.1 bytecode bridge active'],
  ['INFO', 'dstjit-compat: require hooked, relocations=1'],
  ['INFO', 'world: World generated with seed 1697842113'],
  ['INFO', 'sim: 44 entities simulated, 0 errors'],
  ['INFO', 'net: client connected (1/8)'],
  ['WARN', 'dstjit-sig: signature build_id differs from binary; fallback to PUC for this start'],
  ['WARN', 'net: heartbeat latency 182ms above soft threshold'],
  ['ERROR', 'mod: protected mod tried to call luaL_loadbuffer directly; masked by compat layer'],
  ['DEBUG', 'dstjit-vm: lua_pcall trap=0 stack=6'],
  ['INFO', 'shard: autosave complete in 82ms'],
]

export function logs(shard: string, lines: number): LogsResponse {
  const count = Math.max(1, Math.min(10000, lines))
  const end = nowSec()
  const seed = shard === 'Caves' ? 5 : 0
  const result: string[] = []
  for (let i = 0; i < count; i += 1) {
    const [level, text] = LOG_TEMPLATES[(i * 3 + seed) % LOG_TEMPLATES.length]
    const at = new Date((end - (count - i)) * 1000)
    const stamp = at.toTimeString().slice(0, 8)
    const shardText = shard === 'Caves' && i % 42 === 0 ? ' caves: cave worldgen chunk 0x3f ready' : ''
    const masterText = shard === 'Master' && i % 57 === 0 ? ' world: The Constant loaded' : ''
    result.push(`${stamp} ${level.padEnd(5)} [${shard}] ${text}${shardText}${masterText}`)
  }
  const cluster = server.activeCluster ?? server.cluster ?? 'Cluster_Alpha'
  return {
    cluster,
    shard,
    path: `/srv/dst/bin64/lib64/dstjit/DSTJIT_${cluster}_${shard}.log`,
    lines: result,
  }
}

export function consoleShards(): ConsoleShardsResponse {
  const cluster = server.activeCluster ?? null
  if (!cluster) return { cluster: null, shards: [] }
  return {
    cluster,
    shards: SHARDS.map((shard) => ({
      name: shard.name,
      is_master: shard.is_master,
      channel_ready: server.running && Boolean(server.pids[shard.name]),
      log_path: `/srv/dst/bin64/lib64/dstjit/DSTJIT_${cluster}_${shard.name}.log`,
      log_exists: server.running,
    })),
  }
}

export type ConsoleCmdResult =
  | { result: ConsoleCmdResponse }
  | { error: { status: number; message: string } }

export function consoleCmd(text: string, shard: string): ConsoleCmdResult {
  const command = text.trim()
  if (!command) return { error: { status: 400, message: 'text is empty' } }
  if (!server.running || !server.pids[shard]) {
    return {
      error: {
        status: 409,
        message: 'console channel not found',
      },
    }
  }

  const lines = [`> ${command}`]
  if (command.includes('c_save')) {
    lines.push('[console] Saving...', '[console] Save complete')
  } else if (command.includes('c_shutdown')) {
    lines.push('[console] Shutdown requested')
  } else if (command.includes('c_listallplayers')) {
    lines.push('[console] 1 players connected', '  1  Wilson <host>')
  } else if (command.includes('c_reset')) {
    lines.push('[console] World reset requested')
  } else {
    lines.push(`[console] command dispatched to ${shard}`)
  }
  return { result: { sent: [{ shard, ok: true, lines }], error: null } }
}

/* ── cluster.ini ────────────────────────────────────────────────────── */

export const CLUSTER_SCHEMA: FieldSchema[] = [
  field({ key: 'max_players', section: 'GAMEPLAY', type: 'int', default: 6, range: { min: 1, max: 64 }, label: '最大玩家数', help: '1–64；0 会被后端拒绝' }),
  field({ key: 'game_mode', section: 'GAMEPLAY', type: 'enum', default: 'survival', options: ['survival', 'endless', 'wilderness'], label: '游戏模式', help: 'survival / endless / wilderness' }),
  field({ key: 'pvp', section: 'GAMEPLAY', type: 'bool', default: false, label: 'PvP' }),
  field({ key: 'pause_when_empty', section: 'GAMEPLAY', type: 'bool', default: true, label: '无人时暂停' }),
  field({ key: 'vote_kick_enabled', section: 'GAMEPLAY', type: 'bool', default: true, label: '允许投票踢人' }),
  field({ key: 'autosave_interval', section: 'GAMEPLAY', type: 'int', default: 300, range: { min: 60, max: 3600 }, label: '自动存档间隔（秒）' }),

  field({ key: 'cluster_name', section: 'NETWORK', type: 'string', default: 'DSTJIT Server', label: '存档名' }),
  field({ key: 'cluster_description', section: 'NETWORK', type: 'string', default: '', label: '存档描述' }),
  field({ key: 'cluster_password', section: 'NETWORK', type: 'string', default: '', label: '存档密码', danger: true, help: '改动后需要二次确认' }),
  field({ key: 'cluster_intention', section: 'NETWORK', type: 'enum', default: 'cooperative', options: ['cooperative', 'competitive', 'social', 'madness'], label: '游玩意图' }),
  field({ key: 'cluster_language', section: 'NETWORK', type: 'enum', default: 'zh', options: ['zh', 'en', 'de', 'fr', 'ru'], label: '语言' }),
  field({ key: 'tick_rate', section: 'NETWORK', type: 'int', default: 30, range: { min: 15, max: 60 }, label: 'Tick Rate' }),
  field({ key: 'offline_cluster', section: 'NETWORK', type: 'bool', default: false, label: '离线模式' }),
  field({ key: 'lan_only_cluster', section: 'NETWORK', type: 'bool', default: false, label: '仅局域网' }),
  field({ key: 'max_snapshots', section: 'NETWORK', type: 'int', default: 5, range: { min: 1, max: 50 }, label: '最大快照数' }),
  field({ key: 'console_enabled', section: 'NETWORK', type: 'bool', default: true, label: '启用控制台' }),

  field({ key: 'shard_enabled', section: 'SHARD', type: 'bool', default: true, label: '启用 shard', edit: 'readonly', restart: false }),
  field({ key: 'master_ip', section: 'SHARD', type: 'string', default: '127.0.0.1', label: 'Master IP', edit: 'readonly', restart: false }),
  field({ key: 'master_port', section: 'SHARD', type: 'int', default: 10888, label: 'Master 端口', edit: 'readonly', restart: false }),
  field({ key: 'cluster_key', section: 'SHARD', type: 'string', default: '', label: 'Cluster Key', edit: 'readonly', restart: false }),

  field({ key: 'steam_group_only', section: 'STEAM', type: 'bool', default: false, label: '仅 Steam 组' }),
  field({ key: 'steam_group_id', section: 'STEAM', type: 'string', default: '', label: 'Steam 组 ID' }),
  field({ key: 'steam_group_admins', section: 'STEAM', type: 'bool', default: false, label: 'Steam 组管理员' }),
]

const CLUSTER_VALUES: Record<ClusterName, Record<string, JsonValue>> = {
  Cluster_Alpha: {
    max_players: 8,
    game_mode: 'survival',
    pvp: false,
    pause_when_empty: true,
    vote_kick_enabled: true,
    autosave_interval: 300,
    cluster_name: 'Alpha · 冬季长档',
    cluster_description: '主服，长期开荒',
    cluster_password: '',
    cluster_intention: 'cooperative',
    cluster_language: 'zh',
    tick_rate: 30,
    offline_cluster: false,
    lan_only_cluster: false,
    max_snapshots: 5,
    console_enabled: true,
    shard_enabled: true,
    master_ip: '127.0.0.1',
    master_port: 10888,
    cluster_key: 'alpha-key',
    steam_group_only: false,
    steam_group_id: '',
    steam_group_admins: false,
  },
  Cluster_Beta: {
    max_players: 4,
    game_mode: 'endless',
    pvp: true,
    pause_when_empty: false,
    vote_kick_enabled: false,
    autosave_interval: 600,
    cluster_name: 'Beta · 测试档',
    cluster_description: '用于验证 mod 兼容性',
    cluster_password: 'beta',
    cluster_intention: 'competitive',
    cluster_language: 'en',
    tick_rate: 45,
    offline_cluster: false,
    lan_only_cluster: true,
    max_snapshots: 3,
    console_enabled: true,
    shard_enabled: true,
    master_ip: '127.0.0.1',
    master_port: 10889,
    cluster_key: 'beta-key',
    steam_group_only: false,
    steam_group_id: '',
    steam_group_admins: true,
  },
  Cluster_Winter: {
    max_players: 6,
    game_mode: 'wilderness',
    pvp: false,
    pause_when_empty: true,
    vote_kick_enabled: true,
    autosave_interval: 120,
    cluster_name: 'Winter · 公共档',
    cluster_description: '公共冬季服',
    cluster_password: '',
    cluster_intention: 'social',
    cluster_language: 'zh',
    tick_rate: 30,
    offline_cluster: false,
    lan_only_cluster: false,
    max_snapshots: 10,
    console_enabled: false,
    shard_enabled: true,
    master_ip: '127.0.0.1',
    master_port: 10890,
    cluster_key: 'winter-key',
    steam_group_only: true,
    steam_group_id: '11223344',
    steam_group_admins: false,
  },
}

export function clusterSchema(cluster: string): SchemaResponse {
  return {
    cluster,
    kind: 'cluster',
    file: 'cluster.ini',
    path: `/home/dst/.klei/DoNotStarveTogether/${cluster}/cluster.ini`,
    fields: CLUSTER_SCHEMA,
  }
}

export function clusterValues(cluster: ClusterName): { values: Record<string, JsonValue>; path: string } {
  return {
    path: `/home/dst/.klei/DoNotStarveTogether/${cluster}/cluster.ini`,
    values: { ...CLUSTER_VALUES[clusterProfile(cluster)] },
  }
}

function clusterProfile(cluster: string): ClusterName {
  return (CLUSTERS as readonly string[]).includes(cluster)
    ? (cluster as ClusterName)
    : 'Cluster_Alpha'
}

/* ── server.ini ─────────────────────────────────────────────────────── */

function baseShardSchema(cluster: ClusterName, shard: string): FieldSchema[] {
  const clusterPort = CLUSTER_VALUES[clusterProfile(cluster)].master_port as number
  return [
    field({ key: 'is_master', section: 'SHARD', type: 'bool', default: shard === 'Master', label: '是否 Master', edit: 'readonly', restart: false }),
    field({ key: 'name', section: 'SHARD', type: 'string', default: shard, label: 'Shard 名称', edit: 'readonly', restart: false }),
    field({ key: 'id', section: 'SHARD', type: 'string', default: shard === 'Master' ? '1' : '2', label: 'Shard ID', edit: 'readonly', restart: false }),
    field({ key: 'shard_enabled', section: 'SHARD', type: 'bool', default: true, label: '启用 shard', edit: 'readonly', restart: false }),
    field({ key: 'bind_ip', section: 'SHARD', type: 'string', default: '0.0.0.0', label: '绑定 IP' }),
    field({ key: 'master_ip', section: 'SHARD', type: 'string', default: '127.0.0.1', label: 'Master IP', edit: 'readonly', restart: false }),
    field({ key: 'master_port', section: 'SHARD', type: 'int', default: clusterPort, label: 'Master 端口', edit: 'readonly', restart: false }),
    field({ key: 'cluster_key', section: 'SHARD', type: 'string', default: `${cluster}-key`, label: 'Cluster Key', edit: 'readonly', restart: false }),

    field({ key: 'encode_user_path', section: 'ACCOUNT', type: 'bool', default: false, label: '编码用户路径' }),

    field({ key: 'authentication_port', section: 'STEAM', type: 'int', default: 8768, label: '认证端口', edit: 'readonly', restart: false }),
    field({ key: 'master_server_port', section: 'STEAM', type: 'int', default: 27018, label: 'Master Server 端口', edit: 'readonly', restart: false }),
    ...server.mods.map((mod) =>
      field({
        key: `mod:${mod.id}:enabled`,
        section: 'MODS',
        type: 'bool',
        default: false,
        label: mod.name || mod.id,
        help: `Workshop ${mod.id} · 只写 modoverrides.lua 的 enabled`,
      }),
    ),
  ]
}

export function shardSchema(cluster: string, shard: string): SchemaResponse {
  return {
    cluster,
    shard,
    kind: 'shard',
    file: 'server.ini',
    path: `/home/dst/.klei/DoNotStarveTogether/${cluster}/${shard}/server.ini`,
    fields: baseShardSchema(cluster as ClusterName, shard),
  }
}

export function shardValues(cluster: ClusterName, shard: string): ValuesResponse {
  const key = `${cluster}/${shard}`
  const stored = SHARD_VALUES[key]
  if (stored) {
    return {
      cluster,
      shard,
      file: 'server.ini',
      path: `/home/dst/.klei/DoNotStarveTogether/${cluster}/${shard}/server.ini`,
      values: { ...stored },
    }
  }
  const values = baseShardValues(cluster, shard)
  SHARD_VALUES[key] = values
  return {
    cluster,
    shard,
    file: 'server.ini',
    path: `/home/dst/.klei/DoNotStarveTogether/${cluster}/${shard}/server.ini`,
    values: { ...values },
  }
}

const SHARD_VALUES: Record<string, Record<string, JsonValue>> = {}

function baseShardValues(cluster: ClusterName, shard: string): Record<string, JsonValue> {
  const port = CLUSTER_VALUES[clusterProfile(cluster)].master_port as number
  const mods: Record<string, JsonValue> = {}
  for (const mod of server.mods) {
    mods[`mod:${mod.id}:enabled`] = Boolean(mod.enabled[shard])
  }
  return {
    is_master: shard === 'Master',
    name: shard,
    id: shard === 'Master' ? '1' : '2',
    shard_enabled: true,
    bind_ip: '0.0.0.0',
    master_ip: '127.0.0.1',
    master_port: port,
    cluster_key: `${cluster}-key`,
    encode_user_path: false,
    authentication_port: 8768,
    master_server_port: 27018,
    ...mods,
  }
}

/* ── dstjit.json ────────────────────────────────────────────────────── */

export const CONFIG_SCHEMA: FieldSchema[] = [
  field({ key: 'steamcmd', section: 'CONFIG', type: 'string', default: '', label: 'steamcmd 路径', help: 'steamcmd 可执行文件', path: true }),
  field({ key: 'server_dir', section: 'CONFIG', type: 'string', default: '', label: '服务器目录', help: 'DST 专服安装根目录', path: true }),
  field({ key: 'saves_root', section: 'CONFIG', type: 'string', default: '', label: '存档根目录', help: '包含 Cluster_* 的目录', path: true }),
  field({ key: 'lua_vm_type', section: 'CONFIG', type: 'enum', default: 'jit', options: ['jit', 'puc', 'game'], label: 'Lua VM', help: 'jit（LuaJIT）或 puc（游戏自带 Lua 5.1）' }),
  field({ key: 'disable_jit_when_server', section: 'CONFIG', type: 'bool', default: false, label: '专服禁用 JIT', help: '专服模式下不使用 JIT' }),
  field({ key: 'disable_game_scripts_zip', section: 'CONFIG', type: 'bool', default: false, label: '禁用游戏 scripts.zip', help: '把 databundles/scripts.zip 原地重定向' }),
  field({ key: 'fail_safe', section: 'CONFIG', type: 'enum', default: 'run_game_and_log_error', options: ['run_game_and_log_error'], label: '失败策略', help: '签名/接管失败时记录 Error 并按 PUC 继续' }),
  field({ key: 'log_level', section: 'CONFIG', type: 'enum', default: 'info', options: ['error', 'warn', 'info', 'debug', 'trace'], label: '日志级别' }),
  field({ key: 'signatures', section: 'CONFIG', type: 'string', default: '', label: '签名库', help: 'signatures_server.json 路径', path: true }),
  field({ key: 'sentinel_dir', section: 'CONFIG', type: 'string', default: '', label: '哨兵目录', help: 'dstjit.alive 所在目录', path: true }),
  field({ key: 'relocations', section: 'CONFIG', type: 'map', default: {}, label: '重定位表', help: '一层 文件名 → 文件名 的 Lua 重定向' }),
]

const MOCK_CONFIG_KEY = 'dstjit.mock.config'

function initialConfigValues(): Record<string, JsonValue> {
  const values: Record<string, JsonValue> = {
    steamcmd: '/usr/bin/steamcmd',
    server_dir: '/srv/dst',
    saves_root: '/home/dst/.klei/DoNotStarveTogether',
    lua_vm_type: 'jit',
    disable_jit_when_server: true,
    disable_game_scripts_zip: false,
    fail_safe: 'run_game_and_log_error',
    log_level: 'info',
    signatures: '/srv/dst/bin64/lib64/dstjit/signatures_server.json',
    sentinel_dir: '/srv/dst/bin64/unsafedata',
    relocations: {
      'klei/scripts/require.lua': 'scripts/require.lua',
    },
  }
  try {
    if (typeof localStorage !== 'undefined') {
      const saved = localStorage.getItem(MOCK_CONFIG_KEY)
      if (saved) Object.assign(values, JSON.parse(saved) as Record<string, JsonValue>)
    }
  } catch {
    // Mock 持久化只是开发便利；坏数据或不可用存储时退回默认值。
  }
  return values
}

export const configValues: Record<string, JsonValue> = initialConfigValues()

export const CONFIG_PATH = '/srv/dst/bin64/lib64/dstjit/dstjit.json'

export const DOCTOR: DoctorCheck[] = [
  { name: 'steamcmd', level: 'ok', evidence: '/usr/bin/steamcmd' },
  { name: 'platform', level: 'ok', evidence: 'x86_64 glibc (Fedora 44)' },
  { name: 'ports', level: 'warn', evidence: '10999 可能被运行中的服务器占用' },
  { name: 'writable', level: 'ok', evidence: '/srv/dst 与 dstjit 目录可写' },
  { name: 'signature', level: 'fail', evidence: 'build_id 不匹配：db=7f3a… vs bin=91c2…；先跑 dstjit update 重签' },
  { name: 'wrapper', level: 'ok', evidence: '入口是 wrapper，_1 备份存在' },
  { name: 'disk', level: 'ok', evidence: '可用 18.4 GiB' },
]

/* ── 角色控制台（17h） ─────────────────────────────────────────────── */

export const mockPlayers: Player[] = [
  {
    shard: 'Master',
    userid: 'KU_alpha_01',
    name: 'Alice',
    prefab: 'wilson',
    admin: true,
    onworld: true,
  },
  {
    shard: 'Master',
    userid: 'KU_beta_02',
    name: 'Bob',
    prefab: 'wendy',
    admin: false,
    onworld: false,
  },
  {
    shard: 'Caves',
    userid: 'KU_gamma_03',
    name: 'Charlie',
    prefab: 'wolfgang',
    admin: false,
    onworld: true,
  },
]

export const PLAYERS_ERRORS = [{ shard: 'Forest', error: 'console channel not found' }]

function item(prefab: string, name_en: string, name_zh: string, uvIndex: number): Item {
  const u = (uvIndex % 8) * 0.125
  return {
    prefab,
    name_en,
    name_zh,
    icon: prefab,
    atlas: 'inventoryimages',
    uv: [u, u + 0.1, 0.95, 1],
  }
}

export const MOCK_ITEMS: Item[] = [
  item('axe', 'Axe', '斧头', 1),
  item('goldnugget', 'Gold Nugget', '金块', 2),
  item('torch', 'Torch', '火炬', 3),
  item('campfire', 'Campfire', '营火', 4),
  item('healing_salve', 'Healing Salve', '治疗药膏', 5),
  item('spear', 'Spear', '长矛', 6),
  item('armor_wood', 'Log Suit', '木甲', 7),
  item('backpack', 'Backpack', '背包', 8),
  item('berries', 'Berries', '浆果', 9),
  item('carrot', 'Carrot', '胡萝卜', 10),
  item('meat', 'Meat', '肉', 11),
  item('cookedmeat', 'Cooked Meat', '熟肉', 12),
  item('goldenaxe', 'Golden Axe', '黄金斧', 13),
  item('nightsword', 'Night Sword', '暗影剑', 14),
  item('armor_dragonfly', 'Scalemail（超长名字示例）', '龙鳞护甲（超长名称用于测试截断）', 15),
  item('thulecite', 'Thulecite', '铥矿', 16),
  item('purplegem', 'Purple Gem', '紫宝石', 17),
  item('lifeamulet', 'Life Giving Amulet', '生命护符', 18),
  item('firestaff', 'Fire Staff', '火魔杖', 19),
  item('icestaff', 'Ice Staff', '冰魔杖', 20),
]

export function playersResponse(): PlayersResponse {
  if (!server.running) return { shards: [], players: [], errors: [] }
  return {
    shards: ['Caves', 'Forest', 'Master'],
    players: mockPlayers.map((player) => ({ ...player })),
    errors: PLAYERS_ERRORS.map((error) => ({ ...error })),
  }
}

/* ── 定时任务（17k） ─────────────────────────────────────────────── */

export const mockSchedules: Schedule[] = [
  {
    id: 'sch_1a2b3c4d',
    name: '每天凌晨存档',
    type: 'lua',
    cron: '0 4 * * *',
    enabled: true,
    target: { shard: 'master' },
    script: 'c_save()',
    created_at: nowSec() - 86400 * 7,
    updated_at: nowSec() - 86400,
    next_run: nowSec() + 3600,
    last_run: { at: nowSec() - 7200, status: 'ok', error: null, output: '' },
  },
  {
    id: 'sch_2b3c4d5e',
    name: '每 10 分钟检查玩家',
    type: 'lua',
    cron: '*/10 * * * *',
    enabled: true,
    target: { shard: 'Caves' },
    script: 'c_listallplayers()',
    created_at: nowSec() - 86400 * 3,
    updated_at: nowSec() - 600,
    next_run: nowSec() + 420,
    last_run: {
      at: nowSec() - 300,
      status: 'skipped',
      error: 'console channel not found',
      output: '',
    },
  },
  {
    id: 'sch_3c4d5e6f',
    name: '每周重启',
    type: 'lua',
    cron: '0 3 * * 0',
    enabled: false,
    target: { shard: 'master' },
    script: 'c_restart()',
    created_at: nowSec() - 86400 * 14,
    updated_at: nowSec() - 86400 * 2,
    next_run: null,
    last_run: {
      at: nowSec() - 86400 * 2,
      status: 'error',
      error: 'console send failed: broken pipe',
      output: '',
    },
  },
  {
    id: 'sch_4d5e6f70',
    name: '整点公告',
    type: 'lua',
    cron: '0 * * * *',
    enabled: true,
    target: { shard: 'master' },
    script: 'c_announce("整点报时")',
    created_at: nowSec() - 86400 * 5,
    updated_at: nowSec() - 3600,
    next_run: nowSec() + 1800,
    last_run: null,
  },
]

export function schedulePreview(cron: string, count: number): SchedulePreviewResponse | { error: string; detail: string } {
  const fields = cron.trim().split(/\s+/).filter(Boolean)
  if (fields.length !== 5 && fields.length !== 6) {
    return { error: 'invalid cron', detail: 'cron 必须是 5 或 6 段（秒 分 时 日 月 周）' }
  }
  const minute = fields.length === 6 ? fields[1] : fields[0]
  const step = minute.startsWith('*/') ? Number(minute.slice(2)) : 0
  const base = nowSec()
  const interval = (step > 0 ? step * 60 : minute === '*' ? 60 : 3600) * 1000
  return { next: Array.from({ length: count }, (_, index) => base + Math.round((interval * (index + 1)) / 1000)) }
}

export function runScheduleRecord(id: string): { result?: ScheduleRunResponse; error?: { status: number; message: string } } {
  const schedule = mockSchedules.find((item) => item.id === id)
  if (!schedule) return { error: { status: 404, message: `schedule not found: ${id}` } }
  const pids = server.running ? Object.keys(server.pids) : []
  const shard =
    schedule.target.shard === 'master'
      ? pids.find((name) => name.toLowerCase() === 'master') ?? pids[0]
      : schedule.target.shard
  let status: ScheduleRunResponse['status']
  let error: string | null = null
  if (!server.running) {
    status = 'skipped'
    error = 'no running instance'
  } else if (!shard || !pids.includes(shard)) {
    status = 'skipped'
    error = 'console channel not found'
  } else {
    status = 'ok'
  }
  schedule.last_run = {
    at: nowSec(),
    status,
    error,
    output: status === 'ok' ? `> ${schedule.script.split('\n')[0]}` : '',
  }
  return { result: { status, error } }
}

export function createScheduleRecord(body: ScheduleWriteBody): Schedule {
  const record: Schedule = {
    id: `sch_${Math.random().toString(16).slice(2, 10).padEnd(8, '0')}`,
    name: body.name,
    type: 'lua',
    cron: body.cron,
    enabled: body.enabled ?? true,
    target: { shard: body.target.shard },
    script: body.script,
    created_at: nowSec(),
    updated_at: nowSec(),
    next_run: (body.enabled ?? true) ? nowSec() + 3600 : null,
    last_run: null,
  }
  mockSchedules.push(record)
  return record
}

export function updateScheduleRecord(id: string, body: ScheduleWriteBody): Schedule | null {
  const index = mockSchedules.findIndex((item) => item.id === id)
  if (index < 0) return null
  const previous = mockSchedules[index]
  const next: Schedule = {
    ...previous,
    name: body.name,
    cron: body.cron,
    script: body.script,
    target: { shard: body.target.shard },
    enabled: body.enabled ?? previous.enabled,
    updated_at: nowSec(),
    next_run: (body.enabled ?? previous.enabled) ? nowSec() + 3600 : null,
  }
  mockSchedules[index] = next
  return next
}

/* ── 写盘模拟 ───────────────────────────────────────────────────────── */

function backupPaths(path: string): { backup: string; backups: string[] } {
  const stamp = new Date().toISOString().replace(/[-:.]/g, '').replace('T', 'T').slice(0, 15)
  const first = `${path}.bak.${stamp}Z`
  return { backup: first, backups: [first] }
}

function validateWrite(
  fields: FieldSchema[],
  values: Record<string, JsonValue>,
  confirm: boolean,
): string | null {
  for (const [key, value] of Object.entries(values)) {
    const schema = fields.find((item) => item.key === key)
    if (!schema) return `未知配置键: ${key}`
    if (schema.edit === 'readonly') return `只读字段不可写: ${key}`
    if (schema.danger && !confirm) return `危险字段 ${key} 需要 confirm=true`
    if (schema.type === 'int' || schema.type === 'float') {
      const number = typeof value === 'number' ? value : Number(value)
      if (!Number.isFinite(number)) return `${key} 需要数字`
      if (schema.type === 'int' && !Number.isInteger(number)) return `${key} 需要整数`
      if (schema.range && (number < schema.range.min || number > schema.range.max)) {
        return `${key} 超出范围 ${schema.range.min}–${schema.range.max}`
      }
      if (key === 'max_players' && number < 1) return 'max_players 必须在 1–64 之间'
    }
    if (schema.type === 'enum' && Array.isArray(schema.options)) {
      const allowed = schema.options.map((option) =>
        typeof option === 'object' ? String(option.value) : String(option),
      )
      if (!allowed.includes(String(value))) return `${key} 不在可选项内`
    }
    if (schema.type === 'bool' && typeof value !== 'boolean') return `${key} 需要 bool`
    if (schema.type === 'map') {
      if (value === null || typeof value !== 'object' || Array.isArray(value)) return `${key} 需要对象`
    }
  }
  return null
}

export type WriteResult = { result?: WriteResponse; error?: { status: number; message: string } }

export function putClusterValues(
  cluster: string,
  values: Record<string, JsonValue>,
  confirm: boolean,
): WriteResult {
  const error = validateWrite(CLUSTER_SCHEMA, values, confirm)
  if (error) return { error: { status: 400, message: error } }
  const name = cluster as ClusterName
  const existing = CLUSTER_VALUES[clusterProfile(name)]
  if (!existing) return { error: { status: 404, message: `存档不存在: ${cluster}` } }
  Object.assign(existing, values)
  const restart = CLUSTER_SCHEMA.some((fieldDef) => fieldDef.key in values && fieldDef.restart)
  return {
    result: {
      written: Object.keys(values),
      restart_required: restart,
      ...backupPaths(`/home/dst/.klei/DoNotStarveTogether/${cluster}/cluster.ini`),
    },
  }
}

export function putShardValues(
  cluster: string,
  shard: string,
  values: Record<string, JsonValue>,
  confirm: boolean,
): WriteResult {
  const schema = baseShardSchema(cluster as ClusterName, shard)
  const error = validateWrite(schema, values, confirm)
  if (error) return { error: { status: 400, message: error } }
  const key = `${cluster}/${shard}`
  const current = shardValues(cluster as ClusterName, shard).values
  const modEdits = Object.entries(values).filter(([key]) => key.startsWith('mod:'))
  for (const [key, value] of Object.entries(values)) {
    if (!key.startsWith('mod:')) continue
    const id = key.slice(4, -':enabled'.length)
    const mod = server.mods.find((item) => item.id === id)
    if (!mod) return { error: { status: 400, message: `未知 mod key: ${key}` } }
    mod.enabled[shard] = Boolean(value)
  }
  Object.assign(current, Object.fromEntries(Object.entries(values).filter(([key]) => !key.startsWith('mod:'))))
  SHARD_VALUES[key] = current
  const restart = schema.some((fieldDef) => fieldDef.key in values && fieldDef.restart)
  return {
    result: {
      written: Object.keys(values),
      restart_required: restart || modEdits.length > 0,
      ...backupPaths(`/home/dst/.klei/DoNotStarveTogether/${cluster}/${shard}/server.ini`),
    },
  }
}

/* ── 存档模组设置（17c 扩展） ───────────────────────────────────────── */

const SAVE_MOD_OPTIONS: Record<string, ModOption[]> = {
  '378160973': [
    { key: 'show_health', label: '显示血量', type: 'boolean', default: true },
    { key: 'refresh_rate', label: '刷新间隔', type: 'number', default: 2, range: { min: 1, max: 10 } },
    {
      key: 'display_mode',
      label: '显示模式',
      type: 'select',
      default: 'compact',
      options: [
        { value: 'compact', label: '紧凑' },
        { value: 'full', label: '完整' },
      ],
    },
  ],
  '351325790': [
    { key: 'theme', label: '主题', type: 'string', default: 'dark' },
    {
      key: 'show_status',
      label: '显示项目',
      type: 'multi',
      default: ['health', 'hunger'],
      options: [
        { value: 'health', label: '生命' },
        { value: 'hunger', label: '饥饿' },
        { value: 'sanity', label: '理智' },
      ],
    },
  ],
  'workshop-1595631295': [
    { key: 'show_health', label: '显示血量', type: 'boolean', default: true },
    { key: 'refresh_rate', label: '刷新间隔', type: 'number', default: 2, range: { min: 1, max: 10 } },
  ],
}

const SAVE_MOD_VALUES: Record<string, Record<string, JsonValue>> = {}
const SAVE_MOD_SHARDS = SHARDS.map((shard) => shard.name)

function modValuesKey(cluster: string, id: string) {
  return `${cluster}/${id}`
}

function optionDefault(option: ModOption): JsonValue {
  if (option.default !== undefined) return option.default
  if (option.type === 'boolean') return false
  if (option.type === 'number') return 0
  if (option.type === 'multi') return []
  return ''
}

export function saveMods(cluster: string): SaveModsResponse {
  if (cluster === 'Cluster_Winter') {
    return {
      cluster,
      shards: SAVE_MOD_SHARDS,
      inconsistent: false,
      inconsistent_shards: [],
      mods: [],
    }
  }
  const mods: SaveMod[] = server.mods.map((mod) => {
    const installed = Boolean(mod.installed)
    const options = installed ? (SAVE_MOD_OPTIONS[mod.id] ?? []) : []
    const key = modValuesKey(cluster, mod.id)
    let values = SAVE_MOD_VALUES[key]
    if (!values) {
      values = installed
        ? Object.fromEntries(options.map((option) => [String(option.key), optionDefault(option)]))
        : {}
      SAVE_MOD_VALUES[key] = values
    }
    return {
      id: mod.id,
      name: installed ? mod.name : undefined,
      enabled: Boolean(mod.enabled.Master),
      installed,
      options,
      values,
    }
  })
  return {
    cluster,
    shards: SAVE_MOD_SHARDS,
    inconsistent: false,
    inconsistent_shards: [],
    mods,
  }
}

export function putSaveMod(
  cluster: string,
  id: string,
  body: { enabled?: boolean; options?: Record<string, JsonValue> },
): WriteResult {
  if (cluster === 'Cluster_Winter') {
    return { error: { status: 404, message: `模组不存在: ${id}` } }
  }
  const mod = server.mods.find((item) => item.id === id)
  if (!mod) return { error: { status: 404, message: `模组不存在: ${id}` } }
  const installed = Boolean(mod.installed)
  if (body.options && !installed) {
    return { error: { status: 400, message: '模组未下载，不能修改 options' } }
  }
  const options = installed ? (SAVE_MOD_OPTIONS[id] ?? []) : []
  const values = body.options ?? {}
  for (const [key, value] of Object.entries(values)) {
    const option = options.find((item) => item.key === key)
    if (!option) return { error: { status: 400, message: `未知设置项: ${key}` } }
    if (option.type === 'boolean' && typeof value !== 'boolean') {
      return { error: { status: 400, message: `${key} 需要 bool` } }
    }
    if (option.type === 'number') {
      const number = typeof value === 'number' ? value : Number(value)
      if (!Number.isFinite(number)) return { error: { status: 400, message: `${key} 需要数字` } }
      if (option.range && (number < option.range.min || number > option.range.max)) {
        return {
          error: {
            status: 400,
            message: `${key} 超出范围 ${option.range.min}–${option.range.max}`,
          },
        }
      }
    }
    if (option.type === 'string' && typeof value !== 'string') {
      return { error: { status: 400, message: `${key} 需要字符串` } }
    }
    if (option.type === 'select') {
      const allowed = (option.options ?? []).map((choice) =>
        typeof choice === 'object' ? String(choice.value) : String(choice),
      )
      if (!allowed.includes(String(value))) {
        return { error: { status: 400, message: `${key} 不在可选项内` } }
      }
    }
    if (option.type === 'multi') {
      const allowed = (option.options ?? []).map((choice) =>
        typeof choice === 'object' ? String(choice.value) : String(choice),
      )
      if (!Array.isArray(value) || value.some((item) => !allowed.includes(String(item)))) {
        return { error: { status: 400, message: `${key} 含不可选项` } }
      }
    }
  }
  if (body.options) {
    SAVE_MOD_VALUES[modValuesKey(cluster, id)] = {
      ...SAVE_MOD_VALUES[modValuesKey(cluster, id)],
      ...values,
    }
  }
  if (typeof body.enabled === 'boolean') {
    for (const shard of SAVE_MOD_SHARDS) mod.enabled[shard] = body.enabled
  }
  const backup = backupPaths(
    `/home/dst/.klei/DoNotStarveTogether/${cluster}/modoverrides.lua`,
  ).backup
  const written = [
    ...(typeof body.enabled === 'boolean' ? ['enabled'] : []),
    ...(body.options ? Object.keys(body.options).map((key) => `options.${key}`) : []),
  ]
  return {
    result: {
      ok: true,
      written,
      shards: SAVE_MOD_SHARDS,
      restart_required: true,
      backup,
      backups: [backup],
      errors: [],
    },
  }
}

export function putConfigValues(values: Record<string, JsonValue>): WriteResult {
  const error = validateWrite(CONFIG_SCHEMA, values, true)
  if (error) return { error: { status: 400, message: error } }
  for (const [key, value] of Object.entries(values)) {
    const schema = CONFIG_SCHEMA.find((item) => item.key === key)
    if (schema?.path && (typeof value !== 'string' || value.trim() === '')) {
      return { error: { status: 400, message: `路径类字段不能为空: ${key}` } }
    }
  }
  Object.assign(configValues, values)
  try {
    if (typeof localStorage !== 'undefined') {
      localStorage.setItem(MOCK_CONFIG_KEY, JSON.stringify(configValues))
    }
  } catch {
    // 存储不可用时只影响 mock 刷新后的持久化。
  }
  const restart = CONFIG_SCHEMA.some((fieldDef) => fieldDef.key in values && fieldDef.restart)
  return {
    result: {
      written: Object.keys(values),
      restart_required: restart,
      ...backupPaths(CONFIG_PATH),
    },
  }
}

/* ── API Token / Git 配置 / 模组开发工程 ─────────────────────────────── */

type MockError = { status: number; message: string }

function mockHex(bytes: number): string {
  let out = ''
  for (let index = 0; index < bytes; index += 1) {
    out += Math.floor(Math.random() * 256)
      .toString(16)
      .padStart(2, '0')
  }
  return out
}

const mockTokens: ApiToken[] = [
  {
    id: 'tok_laptop',
    name: 'laptop',
    created_at: nowSec() - 86400,
    last_used_at: nowSec() - 3600,
  },
  {
    id: 'tok_ci',
    name: 'ci',
    created_at: nowSec() - 7200,
    last_used_at: null,
  },
]

export function listMockTokens(): { tokens: ApiToken[] } {
  return {
    tokens: [...mockTokens].sort((left, right) => right.created_at - left.created_at),
  }
}

export function createMockToken(rawName: unknown): {
  result?: CreateTokenResponse
  error?: MockError
} {
  if (typeof rawName !== 'string') {
    return { error: { status: 400, message: 'name 必须是字符串' } }
  }
  if (rawName.includes('\0') || rawName.includes('\n') || rawName.includes('\r')) {
    return { error: { status: 400, message: 'name 不能包含 NUL 或换行' } }
  }
  const name = rawName.trim()
  if (!name) return { error: { status: 400, message: 'name 不能为空' } }
  if ([...name].length > 64) {
    return { error: { status: 400, message: 'name 长度不能超过 64 个字符' } }
  }
  if (mockTokens.some((token) => token.name === name)) {
    return { error: { status: 409, message: `token 名称已存在: ${name}` } }
  }
  const maxCreated = Math.max(0, ...mockTokens.map((token) => token.created_at))
  const created_at = Math.max(nowSec(), maxCreated + 1)
  const id = `tok_${mockHex(8)}`
  const token = `dst_${mockHex(32)}`
  mockTokens.push({ id, name, created_at, last_used_at: null })
  return { result: { id, name, token, created_at } }
}

export function deleteMockToken(id: string): { result?: { ok: true }; error?: MockError } {
  const index = mockTokens.findIndex((token) => token.id === id)
  if (index < 0) return { error: { status: 404, message: `token 不存在: ${id}` } }
  mockTokens.splice(index, 1)
  return { result: { ok: true } }
}

let mockGitGlobal: GitIdentity = {
  name: 'Serve Dev',
  email: 'serve@example.test',
}

function validateMockGitIdentity(
  label: string,
  raw: string,
  max: number,
): { value?: string; error?: string } {
  if (raw.includes('\0') || raw.includes('\n') || raw.includes('\r')) {
    return { error: `git ${label} 不能包含 NUL 或换行` }
  }
  const trimmed = raw.trim()
  if ([...trimmed].length > max) {
    return { error: `git ${label} 长度不能超过 ${max} 个字符` }
  }
  return { value: trimmed }
}

export function getMockGitGlobal(): GitIdentity {
  return { ...mockGitGlobal }
}

export function putMockGitGlobal(body: unknown): {
  result?: GitIdentity
  error?: MockError
} {
  if (!body || typeof body !== 'object' || Array.isArray(body)) {
    return { error: { status: 400, message: '请求体必须是 JSON 对象' } }
  }
  const record = body as Record<string, unknown>
  const next: GitIdentity = { ...mockGitGlobal }
  const fields = [
    ['name', 'user.name', 100],
    ['email', 'user.email', 200],
  ] as const
  for (const [key, label, max] of fields) {
    if (!(key in record)) continue
    const raw = record[key]
    if (raw === null) {
      next[key] = ''
      continue
    }
    if (typeof raw !== 'string') {
      return { error: { status: 400, message: `${key} 必须是字符串或 null` } }
    }
    const validated = validateMockGitIdentity(label, raw, max)
    if (validated.error) return { error: { status: 400, message: validated.error } }
    next[key] = validated.value ?? ''
  }
  mockGitGlobal = next
  return { result: { ...mockGitGlobal } }
}

type MockDevProject = {
  project: DevProject
  localGit: GitIdentity
}

const mockDevProjects: MockDevProject[] = [
  {
    project: {
      folder: 'example_mod',
      path: '/srv/dst/dev_mods/example_mod',
      name: 'Example Mod',
      description: '示例模组',
      author: 'dev',
      version: '0.1.0',
      api_version: 10,
      client_only_mod: false,
      all_clients_require_mod: true,
      valid: true,
      errors: [],
    },
    localGit: { name: 'Local Dev', email: 'local@example.test' },
  },
]

export const MOCK_DEV_TEMPLATES: DevTemplate[] = [
  { id: 'blank', title: '空白', files: ['modmain.lua'], addable: true, creatable: true, fields: [] },
  { id: 'server', title: '仅服务端', files: ['modmain.lua'], addable: true, creatable: true, fields: [] },
  {
    id: 'prefab',
    title: 'Prefab',
    files: ['scripts/prefabs/example.lua'],
    addable: true,
    creatable: true,
    fields: ['prefabName'],
  },
  {
    id: 'ui',
    title: 'UI Widget',
    files: ['scripts/widgets/example.lua'],
    addable: true,
    creatable: true,
    fields: ['widgetName'],
  },
  {
    id: 'character',
    title: '角色',
    files: ['scripts/prefabs/example.lua'],
    addable: true,
    creatable: true,
    fields: ['charName'],
  },
]

export function listMockDevProjects(): { projects: DevProject[] } {
  return { projects: mockDevProjects.map((entry) => ({ ...entry.project })) }
}

export function createMockDevProject(body: unknown): {
  result?: DevProject & { ok: true; git: DevProjectGitConfigResponse }
  error?: MockError
} {
  if (!body || typeof body !== 'object' || Array.isArray(body)) {
    return { error: { status: 400, message: '请求体必须是 JSON 对象' } }
  }
  const record = body as Record<string, unknown>
  const folder = typeof record.folder === 'string' ? record.folder : ''
  if (!/^[A-Za-z0-9_-]{1,64}$/.test(folder)) {
    return { error: { status: 400, message: 'folder 必须匹配 [A-Za-z0-9_-]{1,64}' } }
  }
  if (folder.startsWith('workshop-')) {
    return { error: { status: 400, message: 'folder 不能以 workshop- 开头' } }
  }
  if (mockDevProjects.some((entry) => entry.project.folder === folder)) {
    return { error: { status: 409, message: `模组工程已存在: ${folder}` } }
  }
  const type = record.type === 'server_only' ? 'server_only' : 'all_clients'
  let localName = mockGitGlobal.name
  let localEmail = mockGitGlobal.email
  for (const [key, max, label] of [
    ['gitName', 100, 'user.name'],
    ['gitEmail', 200, 'user.email'],
  ] as const) {
    if (!(key in record)) continue
    const raw = record[key]
    if (raw !== null && typeof raw !== 'string') {
      return { error: { status: 400, message: `${key} 必须是字符串或 null` } }
    }
    let value = ''
    if (typeof raw === 'string') {
      const validated = validateMockGitIdentity(label, raw, max)
      if (validated.error) return { error: { status: 400, message: validated.error } }
      value = validated.value ?? ''
    }
    if (key === 'gitName') localName = value
    else localEmail = value
  }
  const text = (key: string) => (typeof record[key] === 'string' ? (record[key] as string) : '')
  const project: DevProject = {
    folder,
    path: `/srv/dst/dev_mods/${folder}`,
    name: text('name') || folder,
    description: text('description'),
    author: text('author'),
    version: text('version') || '0.1.0',
    api_version: 10,
    client_only_mod: false,
    all_clients_require_mod: type === 'all_clients',
    valid: true,
    errors: [],
  }
  mockDevProjects.push({ project, localGit: { name: localName, email: localEmail } })
  const git = getMockProjectGitConfig(folder).result!
  return { result: { ok: true, ...project, git } }
}

export function updateMockDevProject(
  folder: string,
  body: unknown,
): { result?: DevProject & { ok: true }; error?: MockError } {
  const entry = mockDevProjects.find((item) => item.project.folder === folder)
  if (!entry) return { error: { status: 404, message: `模组工程不存在: ${folder}` } }
  const record = (body ?? {}) as Record<string, unknown>
  if (typeof record.name === 'string') entry.project.name = record.name
  if (typeof record.description === 'string') entry.project.description = record.description
  if (typeof record.author === 'string') entry.project.author = record.author
  if (typeof record.version === 'string') entry.project.version = record.version
  if (record.type === 'all_clients' || record.type === 'server_only') {
    entry.project.all_clients_require_mod = record.type === 'all_clients'
  }
  return { result: { ok: true, ...entry.project } }
}

export function getMockProjectGitConfig(folder: string): {
  result?: DevProjectGitConfigResponse
  error?: MockError
} {
  const entry = mockDevProjects.find((item) => item.project.folder === folder)
  if (!entry) return { error: { status: 404, message: `模组工程不存在: ${folder}` } }
  const local = { ...entry.localGit }
  const global = getMockGitGlobal()
  return {
    result: {
      folder,
      local,
      global,
      effective: {
        name: local.name || global.name,
        email: local.email || global.email,
      },
    },
  }
}

export function putMockProjectGitConfig(
  folder: string,
  body: unknown,
): { result?: DevProjectGitConfigResponse; error?: MockError } {
  const entry = mockDevProjects.find((item) => item.project.folder === folder)
  if (!entry) return { error: { status: 404, message: `模组工程不存在: ${folder}` } }
  if (!body || typeof body !== 'object' || Array.isArray(body)) {
    return { error: { status: 400, message: '请求体必须是 JSON 对象' } }
  }
  const record = body as Record<string, unknown>
  if (record.useGlobal !== undefined && typeof record.useGlobal !== 'boolean') {
    return { error: { status: 400, message: 'useGlobal 必须是布尔值' } }
  }
  const updates: Partial<Record<'name' | 'email', string>> = {}
  for (const [key, max, label] of [
    ['name', 100, 'user.name'],
    ['email', 200, 'user.email'],
  ] as const) {
    if (!(key in record)) continue
    const raw = record[key]
    if (raw === null) {
      updates[key] = ''
      continue
    }
    if (typeof raw !== 'string') {
      return { error: { status: 400, message: `${key} 必须是字符串或 null` } }
    }
    const validated = validateMockGitIdentity(label, raw, max)
    if (validated.error) return { error: { status: 400, message: validated.error } }
    updates[key] = validated.value ?? ''
  }
  if (record.useGlobal === true) {
    entry.localGit = getMockGitGlobal()
  }
  if ('name' in updates) entry.localGit.name = updates.name ?? ''
  if ('email' in updates) entry.localGit.email = updates.email ?? ''
  return getMockProjectGitConfig(folder)
}
