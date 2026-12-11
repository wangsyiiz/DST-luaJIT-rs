import type { JsonValue } from '../lib/api/types'
import {
  CONFIG_PATH,
  CONFIG_SCHEMA,
  DOCTOR,
  clusterSchema,
  clusterValues,
  consoleCmd,
  consoleShards,
  configValues,
  MOCK_ITEMS,
  mockPlayers,
  logs,
  metrics,
  playersResponse,
  putClusterValues,
  putConfigValues,
  putShardValues,
  saves,
  server,
  shardSchema,
  shardValues,
} from './data'
import type { ClusterName } from './data'

export type MockResponse = {
  status: number
  body: unknown
}

const now = () => Math.floor(Date.now() / 1000)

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
  }
}

function ok(body: unknown): MockResponse {
  return { status: 200, body }
}

function err(status: number, message: string): MockResponse {
  return { status, body: { error: message } }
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
  await sleep(path.startsWith('/api/metrics') ? 35 : 90, signal)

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

  if (group === 'metrics' && method === 'GET') {
    const window = Number(url.searchParams.get('window') ?? 600)
    return ok(metrics(window))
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
    if (rest[0] === 'add' && method === 'POST') {
      const record = (body ?? {}) as Record<string, unknown>
      const raw = String(record.id ?? '').trim()
      const id = raw.replace(/\D/g, '') || raw
      if (!id) return err(400, '缺少 mod id（字符串）')
      const enable = record.enable === true
      const shard = typeof record.shard === 'string' ? record.shard : 'all'
      const targets = shard === 'all' ? ['Master', 'Caves'] : [shard]
      let mod = server.mods.find((item) => item.id === id)
      if (!mod) {
        mod = {
          id,
          name: `Workshop ${id}`,
          size_kb: 0,
          enabled: { Master: false, Caves: false },
          installed: false,
        }
        server.mods.push(mod)
      } else {
        mod.installed = true
      }
      if (enable) for (const target of targets) mod.enabled[target] = true
      return ok({ ...mod, enabled_now: enable ? targets : [] })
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
      return ok({ path: CONFIG_PATH, exists: true, values: configValues, doctor: DOCTOR })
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

  return err(404, `mock: 未实现 ${method} ${url.pathname}`)
}

function hasCluster(cluster: string): boolean {
  return saves().some((save) => save.cluster === cluster)
}
