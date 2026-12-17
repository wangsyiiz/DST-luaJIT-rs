import { request, requestUpload } from './client'
import type {
  ActiveSaveResponse,
  CreateTokenRequest,
  CreateTokenResponse,
  DevAddTemplateRequest,
  DevAddTemplateResponse,
  ApplySaveResponse,
  ConfigValuesResponse,
  ConsoleCmdRequest,
  ConsoleCmdResponse,
  ConsoleShardsResponse,
  ConnectResponse,
  DeleteModResponse,
  DeleteSaveResponse,
  DevProjectCreateRequest,
  DevProjectCreateResponse,
  DevProjectGitConfigRequest,
  DevProjectGitConfigResponse,
  DevProjectsResponse,
  DevTemplatesResponse,
  DevProjectUpdateRequest,
  DevProjectUpdateResponse,
  DevFileResponse,
  DevFilesResponse,
  DevFileWriteRequest,
  DevFileWriteResponse,
  DevMkdirRequest,
  DevMkdirResponse,
  DoctorResponse,
  GitGlobalConfigRequest,
  GitGlobalConfigResponse,
  HealthResponse,
  ItemsResponse,
  InstallResponse,
  JsonValue,
  LogsRangeResponse,
  LogsResponse,
  MetricsResponse,
  ModDownloadJob,
  ModDownloadStart,
  ModQueueEnqueueResponse,
  ModQueueRequest,
  ModQueueResponse,
  ModUpdatesResponse,
  ModsResponse,
  PlayersResponse,
  PluginsResponse,
  SaveEntry,
  Schedule,
  SchedulePreviewResponse,
  ScheduleRunResponse,
  SchedulesResponse,
  ScheduleWriteBody,
  SchemaResponse,
  ServerState,
  StartRequest,
  StartResponse,
  StopRequest,
  StopResponse,
  StructuredLogsResponse,
  GiveResponse,
  KickResponse,
  SaveModWriteRequest,
  SaveModsResponse,
  SystemResponse,
  TickResponse,
  TokensResponse,
  UploadSaveResponse,
  ValuesResponse,
  WriteResponse,
} from './types'

export const api = {
  health(signal?: AbortSignal) {
    return request<HealthResponse>('GET', '/api/health', { signal })
  },

  state(signal?: AbortSignal) {
    return request<ServerState>('GET', '/api/state', { signal })
  },

  metrics(window = 600, signal?: AbortSignal) {
    return request<MetricsResponse>('GET', '/api/metrics', {
      query: { window },
      signal,
    })
  },

  tick(shard: string | null, signal?: AbortSignal) {
    return request<TickResponse>('GET', '/api/tick', {
      query: { shard: shard ?? undefined },
      signal,
    })
  },

  logs(shard: string, lines = 200, signal?: AbortSignal) {
    return request<LogsResponse>('GET', '/api/logs', {
      query: { shard, lines },
      signal,
    })
  },

  logsStructured(shard: string, signal?: AbortSignal) {
    return request<StructuredLogsResponse>('GET', '/api/logs/structured', {
      query: { shard },
      signal,
    })
  },

  logsRange(shard: string, start: number, count = 200, signal?: AbortSignal) {
    return request<LogsRangeResponse>('GET', '/api/logs/range', {
      query: { shard, start, count },
      signal,
    })
  },

  consoleShards(signal?: AbortSignal) {
    return request<ConsoleShardsResponse>('GET', '/api/console/shards', { signal })
  },

  connect(signal?: AbortSignal) {
    return request<ConnectResponse>('GET', '/api/connect', { signal })
  },

  system(signal?: AbortSignal) {
    return request<SystemResponse>('GET', '/api/system', { signal })
  },

  doctor(refresh = false, signal?: AbortSignal) {
    return request<DoctorResponse>('GET', '/api/doctor', {
      query: { refresh: refresh ? 1 : undefined },
      signal,
    })
  },

  install(refresh = false, signal?: AbortSignal) {
    return request<InstallResponse>('GET', '/api/install', {
      query: { refresh: refresh ? 1 : undefined },
      signal,
    })
  },

  consoleCmd(body: ConsoleCmdRequest) {
    return request<ConsoleCmdResponse>('POST', '/api/console/cmd', { body })
  },

  start(body: StartRequest) {
    return request<StartResponse>('POST', '/api/server/start', { body })
  },

  stop(body: StopRequest = {}) {
    return request<StopResponse>('POST', '/api/server/stop', { body })
  },

  mods(signal?: AbortSignal) {
    return request<ModsResponse>('GET', '/api/mods', { signal })
  },

  addMod(body: { id: string; enable?: boolean; shard?: string }) {
    return request<ModDownloadStart>('POST', '/api/mods/add', { body })
  },

  modJob(job: string, signal?: AbortSignal) {
    return request<ModDownloadJob>('GET', `/api/mods/jobs/${encodeURIComponent(job)}`, { signal })
  },

  modQueue(signal?: AbortSignal) {
    return request<ModQueueResponse>('GET', '/api/mods/queue', { signal })
  },

  enqueueMods(body: ModQueueRequest) {
    return request<ModQueueEnqueueResponse>('POST', '/api/mods/queue', { body })
  },

  cancelModQueue(id: string) {
    return request<{ ok: boolean; id: string; cancelled: boolean }>(
      'DELETE',
      `/api/mods/queue/${encodeURIComponent(id)}`,
    )
  },

  clearModQueue() {
    return request<{ ok: boolean; cleared: number }>('DELETE', '/api/mods/queue')
  },

  deleteMod(id: string, purgeOverrides: boolean, shard: string) {
    return request<DeleteModResponse>('DELETE', `/api/mods/${encodeURIComponent(id)}`, {
      query: { purge_overrides: purgeOverrides, shard },
    })
  },

  /** `GET /api/saves` 直接返回数组。 */
  saves(signal?: AbortSignal) {
    return request<SaveEntry[]>('GET', '/api/saves', { signal })
  },

  /** 未应用存档时后端返回 404；调用方（useActiveSave）把它转成 null。 */
  activeSave(signal?: AbortSignal) {
    return request<ActiveSaveResponse>('GET', '/api/saves/active', { signal })
  },

  uploadSave(
    file: File,
    overwrite: boolean,
    onProgress?: (percent: number) => void,
    signal?: AbortSignal,
  ) {
    return requestUpload<UploadSaveResponse>('/api/saves/upload', file, {
      field: 'file',
      query: overwrite ? { overwrite: 1 } : undefined,
      onProgress,
      signal,
    })
  },

  applySave(cluster: string) {
    return request<ApplySaveResponse>('POST', `/api/saves/${encodeURIComponent(cluster)}/apply`, {
      body: {},
    })
  },

  deleteSave(cluster: string) {
    return request<DeleteSaveResponse>('DELETE', `/api/saves/${encodeURIComponent(cluster)}`)
  },

  saveSchema(cluster: string, shard: string | null, signal?: AbortSignal) {
    const path =
      shard === null
        ? `/api/saves/${encodeURIComponent(cluster)}/schema`
        : `/api/saves/${encodeURIComponent(cluster)}/${encodeURIComponent(shard)}/schema`
    return request<SchemaResponse>('GET', path, { signal })
  },

  saveValues(cluster: string, shard: string | null, signal?: AbortSignal) {
    const path =
      shard === null
        ? `/api/saves/${encodeURIComponent(cluster)}/values`
        : `/api/saves/${encodeURIComponent(cluster)}/${encodeURIComponent(shard)}/values`
    return request<ValuesResponse>('GET', path, { signal })
  },

  putSaveValues(
    cluster: string,
    shard: string | null,
    values: Record<string, JsonValue>,
    confirm: boolean,
  ) {
    const path =
      shard === null
        ? `/api/saves/${encodeURIComponent(cluster)}/values`
        : `/api/saves/${encodeURIComponent(cluster)}/${encodeURIComponent(shard)}/values`
    return request<WriteResponse>('PUT', path, {
      body: confirm ? { values, confirm: true } : { values },
    })
  },

  saveMods(cluster: string, signal?: AbortSignal) {
    return request<SaveModsResponse>(
      'GET',
      `/api/saves/${encodeURIComponent(cluster)}/mods`,
      { signal },
    )
  },

  saveModUpdates(cluster: string, refresh = false, signal?: AbortSignal) {
    return request<ModUpdatesResponse>(
      'GET',
      `/api/saves/${encodeURIComponent(cluster)}/mod-updates`,
      {
        query: { refresh: refresh ? 1 : undefined },
        signal,
      },
    )
  },

  putSaveMod(cluster: string, id: string, body: SaveModWriteRequest) {
    return request<WriteResponse>(
      'PUT',
      `/api/saves/${encodeURIComponent(cluster)}/mods/${encodeURIComponent(id)}`,
      { body },
    )
  },

  configSchema(signal?: AbortSignal) {
    return request<SchemaResponse>('GET', '/api/config/schema', { signal })
  },

  config(signal?: AbortSignal) {
    return request<ConfigValuesResponse>('GET', '/api/config', { signal })
  },

  putConfig(values: Record<string, JsonValue>) {
    return request<WriteResponse>('PUT', '/api/config', { body: { values } })
  },

  plugins(signal?: AbortSignal) {
    return request<PluginsResponse>('GET', '/api/plugins', { signal })
  },

  devProjects(signal?: AbortSignal) {
    return request<DevProjectsResponse>('GET', '/api/dev/projects', { signal })
  },

  devTemplates(signal?: AbortSignal) {
    return request<DevTemplatesResponse>('GET', '/api/dev/templates', { signal })
  },

  createDevProject(body: DevProjectCreateRequest) {
    return request<DevProjectCreateResponse>('POST', '/api/dev/projects', { body })
  },

  addDevTemplate(folder: string, body: DevAddTemplateRequest) {
    return request<DevAddTemplateResponse>(
      'POST',
      `/api/dev/projects/${encodeURIComponent(folder)}/templates`,
      { body },
    )
  },

  mkdirDevDir(folder: string, body: DevMkdirRequest) {
    return request<DevMkdirResponse>(
      'POST',
      `/api/dev/projects/${encodeURIComponent(folder)}/dirs`,
      { body },
    )
  },

  updateDevProject(folder: string, body: DevProjectUpdateRequest) {
    return request<DevProjectUpdateResponse>(
      'PATCH',
      `/api/dev/projects/${encodeURIComponent(folder)}`,
      { body },
    )
  },

  devProjectGitConfig(folder: string, signal?: AbortSignal) {
    return request<DevProjectGitConfigResponse>(
      'GET',
      `/api/dev/projects/${encodeURIComponent(folder)}/git-config`,
      { signal },
    )
  },

  putDevProjectGitConfig(folder: string, body: DevProjectGitConfigRequest) {
    return request<DevProjectGitConfigResponse>(
      'PUT',
      `/api/dev/projects/${encodeURIComponent(folder)}/git-config`,
      { body },
    )
  },

  devFiles(folder: string, signal?: AbortSignal) {
    return request<DevFilesResponse>(
      'GET',
      `/api/dev/projects/${encodeURIComponent(folder)}/files`,
      { signal },
    )
  },

  devFile(folder: string, path: string, signal?: AbortSignal) {
    return request<DevFileResponse>(
      'GET',
      `/api/dev/projects/${encodeURIComponent(folder)}/file`,
      { query: { path }, signal },
    )
  },

  writeDevFile(folder: string, body: DevFileWriteRequest) {
    return request<DevFileWriteResponse>(
      'PUT',
      `/api/dev/projects/${encodeURIComponent(folder)}/file`,
      { body },
    )
  },

  tokens(signal?: AbortSignal) {
    return request<TokensResponse>('GET', '/api/tokens', { signal })
  },

  createToken(body: CreateTokenRequest) {
    return request<CreateTokenResponse>('POST', '/api/tokens', { body })
  },

  deleteToken(id: string) {
    return request<{ ok: boolean }>('DELETE', `/api/tokens/${encodeURIComponent(id)}`)
  },

  gitGlobalConfig(signal?: AbortSignal) {
    return request<GitGlobalConfigResponse>('GET', '/api/git/global-config', { signal })
  },

  putGitGlobalConfig(body: GitGlobalConfigRequest) {
    return request<GitGlobalConfigResponse>('PUT', '/api/git/global-config', { body })
  },

  players(signal?: AbortSignal) {
    return request<PlayersResponse>('GET', '/api/players', { signal })
  },

  giveItem(body: { userid: string; prefab: string; count: number; shard: string }) {
    return request<GiveResponse>('POST', '/api/players/give', { body })
  },

  kickPlayer(body: { userid: string; shard: string }) {
    return request<KickResponse>('POST', '/api/players/kick', { body })
  },

  items(signal?: AbortSignal) {
    return request<ItemsResponse>('GET', '/api/items', { signal })
  },

  schedules(signal?: AbortSignal) {
    return request<SchedulesResponse>('GET', '/api/schedules', { signal })
  },

  schedulePreview(cron: string, count = 3, signal?: AbortSignal) {
    return request<SchedulePreviewResponse>('GET', '/api/schedules/preview', {
      query: { cron, count },
      signal,
    })
  },

  createSchedule(body: ScheduleWriteBody) {
    return request<Schedule>('POST', '/api/schedules', { body })
  },

  updateSchedule(id: string, body: Partial<ScheduleWriteBody>) {
    return request<Schedule>('PUT', `/api/schedules/${encodeURIComponent(id)}`, { body })
  },

  deleteSchedule(id: string) {
    return request<{ ok: boolean }>('DELETE', `/api/schedules/${encodeURIComponent(id)}`)
  },

  runSchedule(id: string) {
    return request<ScheduleRunResponse>('POST', `/api/schedules/${encodeURIComponent(id)}/run`, {
      body: {},
    })
  },
}

export type { SaveEntry }
