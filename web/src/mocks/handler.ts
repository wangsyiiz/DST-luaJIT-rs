import type { JsonValue, ScheduleWriteBody } from '../lib/api/types'
import {
  CONFIG_PATH,
  CONFIG_SCHEMA,
  DOCTOR,
  clusterSchema,
  clusterValues,
  consoleCmd,
  consoleShards,
  connectInfo,
  configValues,
  createMockDevProject,
  createMockToken,
  deleteMockToken,
  getMockGitGlobal,
  getMockProjectGitConfig,
  listMockDevProjects,
  listMockTokens,
  MOCK_DEV_TEMPLATES,
  MOCK_ITEMS,
  mockPlayers,
  mockSchedules,
  putMockGitGlobal,
  putMockProjectGitConfig,
  schedulePreview,
  createScheduleRecord,
  updateScheduleRecord,
  updateMockDevProject,
  runScheduleRecord,
  logs,
  metrics,
  mockTick,
  playersResponse,
  putClusterValues,
  putConfigValues,
  putSaveMod,
  putShardValues,
  saveMods,
  saves,
  server,
  shardSchema,
  shardValues,
  systemInfo,
  tick,
  uploadSave,
} from './data'
import type { ClusterName } from './data'

export type MockResponse = {
  status: number
  body: unknown
}

const now = () => Math.floor(Date.now() / 1000)

const mockModJobs = new Map<string, { job: string; id: string; started_at: number; ended_at: number }>()
let mockModJobSeq = 0

function sleep(ms: number, signal?: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    if (signal?.aborted) {
      reject(new DOMException('Aborted', 'AbortError'))
      return
    }
    const timer = setTimeout(resolve, ms)
    signal?.addEventListener(
      'abort',
      () => {
        clearTimeout(timer)
        reject(new DOMException('Aborted', 'AbortError'))
      },
      { once: true },
    )
  })
}

function stateJson() {
  return {
    running: server.running,
    pids: server.running ? server.pids : {},
    vm: server.vm,
    cluster: server.cluster,
    dir: '/srv/dst',
    uptime_s: server.running ? Math.max(0, now() - server.uptimeStart) : 0,
    last_exit: server.lastExit,
    tick_probe: mockTick.enabled,
    tick_active: server.running && mockTick.enabled,
    metrics_active: server.running,
    run_id: server.runId,
  }
}

function ok(body: unknown): MockResponse {
  return { status: 200, body }
}

function err(status: number, message: string, detail?: string): MockResponse {
  return { status, body: detail ? { error: message, detail } : { error: message } }
}

function asValues(body: unknown): { values: Record<string, JsonValue>; confirm: boolean } {
  const record = (body ?? {}) as Record<string, unknown>
  const values = (record.values ?? {}) as Record<string, JsonValue>
  return { values, confirm: record.confirm === true }
}

export async function mockRequest(
  method: string,
  path: string,
  body: unknown,
  signal?: AbortSignal,
): Promise<MockResponse> {
  await sleep(
    path.startsWith('/api/saves/upload') ? 700 : path.startsWith('/api/metrics') ? 35 : 90,
    signal,
  )

  const url = new URL(path, 'http://mock.local')
  const parts = url.pathname.split('/').filter(Boolean)
  const [root, group, ...rest] = parts
  if (root !== 'api') return err(404, 'not found')

  if (group === 'health' && method === 'GET') {
    return ok({ ok: true, version: '0.1.0-mock', uptime_s: 98765 })
  }

  if (group === 'state' && method === 'GET') {
    return ok(stateJson())
  }

  if (group === 'doctor' && method === 'GET') {
    const summary = {
      ok: DOCTOR.filter((check) => check.level === 'ok').length,
      warn: DOCTOR.filter((check) => check.level === 'warn').length,
      fail: DOCTOR.filter((check) => check.level === 'fail').length,
    }
    return ok({
      ok: summary.fail === 0,
      checks: DOCTOR,
      summary,
      raw_exit: summary.fail === 0 ? 0 : 5,
    })
  }

  if (group === 'metrics' && method === 'GET') {
    const window = Number(url.searchParams.get('window') ?? 600)
    return ok(metrics(window))
  }

  if (group === 'tick' && method === 'GET') {
    const shard = url.searchParams.get('shard')
    return ok(tick(shard))
  }

  if (group === 'connect' && method === 'GET') {
    const info = connectInfo()
    return info ? ok(info) : err(404, 'no active instance')
  }

  if (group === 'system' && method === 'GET') {
    return ok(systemInfo())
  }

  if (group === 'logs' && method === 'GET') {
    const shard = url.searchParams.get('shard') ?? ''
    if (!shard) return err(400, '缺少 shard 参数')
    if (!server.activeCluster) return err(400, '尚无 cluster 信息（先 start 一次）')
    const lines = Number(url.searchParams.get('lines') ?? 200)
    return ok(logs(shard, lines))
  }

  if (group === 'console' && rest[0] === 'shards' && method === 'GET') {
    return ok(consoleShards())
  }

  if (group === 'console' && rest[0] === 'cmd' && method === 'POST') {
    const record = (body ?? {}) as Record<string, unknown>
    const text = typeof record.text === 'string' ? record.text : ''
    const shard = typeof record.shard === 'string' ? record.shard : ''
    const result = consoleCmd(text, shard)
    if ('error' in result) return err(result.error.status, result.error.message)
    return ok(result.result)
  }

  if (group === 'server' && rest[0] === 'start' && method === 'POST') {
    const record = (body ?? {}) as Record<string, unknown>
    if (!server.activeCluster) return err(409, 'select a save first')
    if (server.running) return err(409, 'server already running')
    const requested = Array.isArray(record.shards)
      ? record.shards.filter((item): item is string => typeof item === 'string')
      : typeof record.shard === 'string' && record.shard !== 'all'
        ? [record.shard]
        : ['Master', 'Caves']
    const names = requested.length > 0 ? requested : ['Master', 'Caves']
    server.running = true
    server.cluster = server.activeCluster
    server.vm = record.vm === 'puc' ? 'puc' : 'jit'
    server.pids = Object.fromEntries(names.map((name, index) => [name, 51001 + index]))
    server.uptimeStart = now()
    server.metricsEnd = now()
    server.runId += 1
    server.metricsFrozen = null
    return ok({
      ok: true,
      running: true,
      pids: server.pids,
      vm: server.vm,
      cluster: server.cluster,
    })
  }

  if (group === 'server' && rest[0] === 'stop' && method === 'POST') {
    if (!server.running) return err(409, 'server is not running')
    const beforeStop = metrics(600)
    const record = (body ?? {}) as Record<string, unknown>
    const requested = Array.isArray(record.shards)
      ? record.shards.filter((item): item is string => typeof item === 'string')
      : []
    const stopNames = requested.length > 0 ? requested : Object.keys(server.pids)
    const remaining = Object.fromEntries(
      Object.entries(server.pids).filter(([name]) => !stopNames.includes(name)),
    )
    server.pids = remaining
    server.running = Object.keys(remaining).length > 0
    server.metricsEnd = now()
    if (!server.running) {
      server.metricsFrozen = beforeStop
      server.lastExit = {
        shard: stopNames[0] ?? 'Master',
        code: null,
        signal: 15,
        at: now(),
        reason: 'stopped',
      }
    }
    return ok({ ok: true, last_exit: server.running ? null : server.lastExit })
  }

  if (group === 'mods') {
    if (rest.length === 0 && method === 'GET') return ok({ mods: server.mods })
    if (rest[0] === 'jobs' && rest[1] && method === 'GET') {
      const job = mockModJobs.get(decodeURIComponent(rest[1]))
      if (!job) return err(404, `下载任务不存在: ${rest[1]}`)
      return ok({
        job: job.job,
        id: job.id,
        state: 'succeeded',
        started_at: job.started_at,
        ended_at: job.ended_at,
        output_tail: [],
        error: null,
      })
    }
    if (rest[0] === 'add' && method === 'POST') {
      const record = (body ?? {}) as Record<string, unknown>
      const raw = String(record.id ?? '').trim()
      const fromUrl = raw.match(/[?&]id=(\d+)/)?.[1]
      const fromWorkshop = raw.match(/^workshop-(\d+)$/)?.[1]
      const numeric = fromUrl ?? fromWorkshop ?? (raw.match(/^\d+$/) ? raw : '')
      if (!numeric) return err(400, '缺少 mod id（字符串）')
      const enable = record.enable === true
      const shard = typeof record.shard === 'string' ? record.shard : 'all'
      const targets = shard === 'all' ? ['Master', 'Caves'] : [shard]
      let mod = server.mods.find(
        (item) =>
          item.id === raw ||
          item.id === numeric ||
          item.id === `workshop-${numeric}`,
      )
      if (!mod) {
        mod = {
          id: raw,
          name: `Workshop ${numeric}`,
          size_kb: 0,
          enabled: { Master: false, Caves: false },
          installed: false,
        }
        server.mods.push(mod)
      } else {
        mod.installed = true
      }
      if (enable) for (const target of targets) mod.enabled[target] = true
      mockModJobSeq += 1
      const job = `job-${mockModJobSeq}`
      const at = now()
      mockModJobs.set(job, { job, id: numeric, started_at: at, ended_at: at })
      return { status: 202, body: { job } }
    }
    if (rest.length === 1 && method === 'DELETE') {
      const id = decodeURIComponent(rest[0])
      const mod = server.mods.find((item) => item.id === id)
      server.mods = server.mods.filter((item) => item.id !== id)
      const purge = url.searchParams.get('purge_overrides') === 'true'
      return ok({
        ok: true,
        id,
        removed: Boolean(mod),
        purged: purge && mod ? Object.keys(mod.enabled) : [],
      })
    }
  }

  if (group === 'saves') {
    if (rest.length === 0 && method === 'GET') return ok(saves())
    if (rest[0] === 'active' && method === 'GET') {
      if (!server.activeCluster) return err(404, 'no active save selected')
      return ok({ cluster: server.activeCluster })
    }
    if (rest[0] === 'upload' && method === 'POST') {
      const record = (body ?? {}) as {
        file?: { name?: string; size?: number }
      }
      const name = typeof record.file?.name === 'string' ? record.file.name : ''
      const size = typeof record.file?.size === 'number' ? record.file.size : 0
      if (!name) return err(400, 'file is required')
      const overwrite = url.searchParams.get('overwrite') === '1'
      const result = uploadSave(name, size, overwrite)
      if (result.error) return err(result.error.status, result.error.message)
      return ok(result.result)
    }
    const cluster = rest[0] ? decodeURIComponent(rest[0]) : ''
    if (rest[1] === 'apply' && method === 'POST') {
      if (!hasCluster(cluster)) return err(404, `存档不存在: ${cluster}`)
      server.activeCluster = cluster
      const restartRequired = server.running && server.cluster !== cluster
      return ok({
        active_cluster: cluster,
        restart_required: restartRequired,
        ...(restartRequired ? { message: 'restart to take effect（先 stop 再 start）' } : {}),
      })
    }
    if (rest[1] === 'schema' && method === 'GET') {
      if (!hasCluster(cluster)) return err(404, `存档不存在: ${cluster}`)
      return ok(clusterSchema(cluster))
    }
    if (rest[1] === 'values' && method === 'GET') {
      if (!hasCluster(cluster)) return err(404, `存档不存在: ${cluster}`)
      return ok(clusterValues(cluster as ClusterName))
    }
    if (rest[1] === 'values' && method === 'PUT') {
      const { values, confirm } = asValues(body)
      const result = putClusterValues(cluster, values, confirm)
      if (result.error) return err(result.error.status, result.error.message)
      return ok(result.result)
    }
    if (rest[1] === 'mods' && method === 'GET') {
      if (!hasCluster(cluster)) return err(404, `存档不存在: ${cluster}`)
      return ok(saveMods(cluster))
    }
    if (rest[1] === 'mod-updates' && method === 'GET') {
      if (!hasCluster(cluster)) return err(404, `存档不存在: ${cluster}`)
      return ok({ mods: [], checked_at: Math.floor(Date.now() / 1000) })
    }
    if (rest[1] === 'mods' && method === 'PUT' && rest[2]) {
      if (!hasCluster(cluster)) return err(404, `存档不存在: ${cluster}`)
      const id = decodeURIComponent(rest[2])
      const record = (body ?? {}) as {
        enabled?: boolean
        options?: Record<string, JsonValue>
      }
      const result = putSaveMod(cluster, id, record)
      if (result.error) return err(result.error.status, result.error.message)
      return ok(result.result)
    }
    const shard = rest[1] ? decodeURIComponent(rest[1]) : ''
    if (rest[2] === 'schema' && method === 'GET') {
      if (!hasCluster(cluster)) return err(404, `存档不存在: ${cluster}`)
      return ok(shardSchema(cluster, shard))
    }
    if (rest[2] === 'values' && method === 'GET') {
      if (!hasCluster(cluster)) return err(404, `存档不存在: ${cluster}`)
      return ok(shardValues(cluster as ClusterName, shard))
    }
    if (rest[2] === 'values' && method === 'PUT') {
      const { values, confirm } = asValues(body)
      const result = putShardValues(cluster, shard, values, confirm)
      if (result.error) return err(result.error.status, result.error.message)
      return ok(result.result)
    }
  }

  if (group === 'config') {
    if (rest[0] === 'schema' && method === 'GET') {
      return ok({ kind: 'dstjit', path: CONFIG_PATH, fields: CONFIG_SCHEMA })
    }
    if (rest.length === 0 && method === 'GET') {
      return ok({ path: CONFIG_PATH, exists: true, values: configValues })
    }
    if (rest.length === 0 && method === 'PUT') {
      const { values } = asValues(body)
      const result = putConfigValues(values)
      if (result.error) return err(result.error.status, result.error.message)
      return ok(result.result)
    }
  }

  if (group === 'plugins' && method === 'GET') {
    return ok({ plugins: [] })
  }

  if (group === 'tokens') {
    if (rest.length === 0 && method === 'GET') {
      return ok(listMockTokens())
    }
    if (rest.length === 0 && method === 'POST') {
      const record = (body ?? {}) as Record<string, unknown>
      const result = createMockToken(record.name)
      if (result.error) return err(result.error.status, result.error.message)
      return { status: 201, body: result.result }
    }
    if (rest.length === 1 && method === 'DELETE') {
      const result = deleteMockToken(decodeURIComponent(rest[0]))
      if (result.error) return err(result.error.status, result.error.message)
      return ok(result.result)
    }
  }

  if (group === 'git' && rest[0] === 'global-config') {
    if (method === 'GET') return ok(getMockGitGlobal())
    if (method === 'PUT') {
      const result = putMockGitGlobal(body)
      if (result.error) return err(result.error.status, result.error.message)
      return ok(result.result)
    }
  }

  if (group === 'dev') {
    if (rest[0] === 'templates' && method === 'GET') {
      return ok({ templates: MOCK_DEV_TEMPLATES })
    }
    if (rest[0] === 'projects') {
      if (rest.length === 1 && method === 'GET') {
        return ok(listMockDevProjects())
      }
      if (rest.length === 1 && method === 'POST') {
        const result = createMockDevProject(body)
        if (result.error) return err(result.error.status, result.error.message)
        return { status: 201, body: result.result }
      }
      const folder = rest[1] ? decodeURIComponent(rest[1]) : ''
      if (rest.length === 2 && method === 'PATCH') {
        const result = updateMockDevProject(folder, body)
        if (result.error) return err(result.error.status, result.error.message)
        return ok(result.result)
      }
      if (rest.length === 3 && rest[2] === 'git-config') {
        if (method === 'GET') {
          const result = getMockProjectGitConfig(folder)
          if (result.error) return err(result.error.status, result.error.message)
          return ok(result.result)
        }
        if (method === 'PUT') {
          const result = putMockProjectGitConfig(folder, body)
          if (result.error) return err(result.error.status, result.error.message)
          return ok(result.result)
        }
      }
    }
  }

  if (group === 'players') {
    if (rest.length === 0 && method === 'GET') {
      return ok(playersResponse())
    }
    if (rest[0] === 'give' && method === 'POST') {
      if (!server.running) return err(409, 'console channel not found')
      const record = (body ?? {}) as Record<string, unknown>
      const userid = String(record.userid ?? '')
      const prefab = String(record.prefab ?? '')
      const count = Number(record.count ?? 1)
      const player = mockPlayers.find((item) => item.userid === userid)
      if (!player) return err(404, 'player not found in any shard')
      if (!player.onworld) {
        return ok({ result: 'ERR_PLAYER', userid, prefab, count, shard: player.shard })
      }
      if (!MOCK_ITEMS.some((item) => item.prefab === prefab)) {
        return ok({ result: 'ERR_PREFAB', userid, prefab, count, shard: player.shard })
      }
      return ok({ result: 'OK', userid, prefab, count, shard: player.shard })
    }
    if (rest[0] === 'kick' && method === 'POST') {
      if (!server.running) return err(409, 'console channel not found')
      const record = (body ?? {}) as Record<string, unknown>
      const userid = String(record.userid ?? '')
      const index = mockPlayers.findIndex((item) => item.userid === userid)
      if (index < 0) return err(404, 'player not found in any shard')
      const player = mockPlayers[index]
      if (!player.onworld) {
        return ok({ result: 'ERR_PLAYER', userid, shard: player.shard })
      }
      mockPlayers.splice(index, 1)
      return ok({ result: 'OK', userid, shard: player.shard })
    }
  }

  if (group === 'items' && method === 'GET') {
    return ok({ count: MOCK_ITEMS.length, items: MOCK_ITEMS })
  }

  if (group === 'schedules') {
    if (rest.length === 0 && method === 'GET') {
      const list = [...mockSchedules].sort((left, right) => {
        if (left.next_run === null && right.next_run === null) return left.id.localeCompare(right.id)
        if (left.next_run === null) return 1
        if (right.next_run === null) return -1
        return left.next_run - right.next_run
      })
      return ok({ schedules: list })
    }
    if (rest[0] === 'preview' && method === 'GET') {
      const cron = url.searchParams.get('cron') ?? ''
      const count = Number(url.searchParams.get('count') ?? 3)
      const result = schedulePreview(cron, Math.min(10, Math.max(1, count || 3)))
      if ('error' in result) return err(400, result.error, result.detail)
      return ok(result)
    }
    if (rest.length === 0 && method === 'POST') {
      const record = (body ?? {}) as unknown as ScheduleWriteBody
      const validation = validateScheduleBody(record)
      if (validation) return err(400, validation.error, validation.detail)
      return ok(createScheduleRecord(record))
    }
    const id = rest[0] ? decodeURIComponent(rest[0]) : ''
    if (rest.length === 1 && method === 'PUT') {
      const existing = mockSchedules.find((item) => item.id === id)
      if (!existing) return err(404, `schedule not found: ${id}`)
      const patch = (body ?? {}) as Partial<ScheduleWriteBody>
      const record: ScheduleWriteBody = {
        name: existing.name,
        cron: existing.cron,
        script: existing.script,
        target: existing.target,
        enabled: existing.enabled,
        type: 'lua',
        ...patch,
      }
      const validation = validateScheduleBody(record)
      if (validation) return err(400, validation.error, validation.detail)
      const updated = updateScheduleRecord(id, record)
      return updated ? ok(updated) : err(404, `schedule not found: ${id}`)
    }
    if (rest.length === 1 && method === 'DELETE') {
      const index = mockSchedules.findIndex((item) => item.id === id)
      if (index < 0) return err(404, `schedule not found: ${id}`)
      mockSchedules.splice(index, 1)
      return ok({ ok: true })
    }
    if (rest[1] === 'run' && method === 'POST') {
      const result = runScheduleRecord(id)
      if (result.error) return err(result.error.status, result.error.message)
      return ok(result.result)
    }
  }

  return err(404, `mock: 未实现 ${method} ${url.pathname}`)
}

function validateScheduleBody(body: ScheduleWriteBody): { error: string; detail?: string } | null {
  if (typeof body.name !== 'string' || !body.name.trim()) {
    return { error: 'name is required' }
  }
  if (body.name.length > 100) return { error: 'name must be at most 100 characters' }
  if (typeof body.cron !== 'string' || !body.cron.trim()) {
    return { error: 'invalid cron', detail: 'cron is empty' }
  }
  const cron = schedulePreview(body.cron, 1)
  if ('error' in cron) return { error: cron.error, detail: cron.detail }
  if (typeof body.script !== 'string') return { error: 'script is required' }
  if (new TextEncoder().encode(body.script).length > 8192) {
    return { error: 'script must be at most 8KB' }
  }
  if (!body.target || typeof body.target.shard !== 'string' || !body.target.shard) {
    return { error: 'target.shard is required' }
  }
  if (body.type !== undefined && body.type !== 'lua') return { error: 'invalid type (only lua)' }
  return null
}

function hasCluster(cluster: string): boolean {
  return saves().some((save) => save.cluster === cluster)
}
