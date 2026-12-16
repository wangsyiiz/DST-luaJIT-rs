import { useEffect, useRef, useState, type ChangeEvent, type DragEvent } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useSearchParams } from 'react-router-dom'
import { useActiveSaveQuery, useSavesQuery } from '../app/queries'
import { useEffects } from '../app/effects'
import {
  ArchiveIcon,
  RefreshIcon,
  SearchIcon,
  TrashIcon,
  UploadIcon,
  XIcon,
} from '../components/icons'
import { Badge, StatusDot } from '../components/ui/Badge'
import { Button, IconButton } from '../components/ui/Button'
import { Card, CardHeader } from '../components/ui/Card'
import { Dialog } from '../components/ui/Dialog'
import { TextInput } from '../components/ui/Field'
import { PageHeader } from '../components/ui/PageHeader'
import { SegmentedTabs } from '../components/ui/SegmentedTabs'
import { Spinner } from '../components/ui/Spinner'
import { EmptyState, ErrorState, SkeletonRows } from '../components/ui/State'
import { ToastOnChange } from '../components/ui/ToastOnChange'
import { toast } from '../components/ui/toast'
import { SaveConfigPanel } from '../features/saves/SaveConfigPanel'
import { SaveModsPanel } from '../features/saves/SaveModsPanel'
import { api } from '../lib/api/endpoints'
import { ApiError, describeError } from '../lib/api/client'
import type { SaveEntry } from '../lib/api/types'
import { useDebouncedValue } from '../lib/useDebouncedValue'
import { cn, formatKB, formatMB, formatTimeAgo, formatUnixTime } from '../lib/format'

export function SavesPage() {
  const queryClient = useQueryClient()
  const effects = useEffects()
  const saves = useSavesQuery()
  const active = useActiveSaveQuery()
  const [searchParams, setSearchParams] = useSearchParams()
  const urlCluster = searchParams.get('cluster')
  const [sortAsc, setSortAsc] = useState(false)
  const [configTab, setConfigTab] = useState<{ cluster: string | null; tab: string }>({
    cluster: null,
    tab: 'cluster',
  })
  const [search, setSearch] = useState('')
  const listRef = useRef<HTMLDivElement | null>(null)
  const [uploadOpen, setUploadOpen] = useState(false)
  const [uploadFile, setUploadFile] = useState<File | null>(null)
  const [uploadError, setUploadError] = useState<string | null>(null)
  const [uploadConflict, setUploadConflict] = useState(false)
  const [uploadProgress, setUploadProgress] = useState(0)
  const [dragActive, setDragActive] = useState(false)
  const [deleteTarget, setDeleteTarget] = useState<SaveEntry | null>(null)
  const uploadInput = useRef<HTMLInputElement | null>(null)
  const savesRefreshRef = useRef(false)
  const [savesRefreshing, setSavesRefreshing] = useState<'list' | 'current' | null>(null)

  const list = saves.data ?? []
  const debouncedSearch = useDebouncedValue(search, 250).trim().toLowerCase()
  const filteredList = debouncedSearch
    ? list.filter((save) => save.cluster.toLowerCase().includes(debouncedSearch))
    : list
  const sortedList = [...filteredList].sort((left, right) =>
    sortAsc ? left.mtime - right.mtime : right.mtime - left.mtime,
  )
  // 选中项以 URL 的 cluster 参数为准；参数失效或未提供时回落到 active 存档。
  const derived =
    urlCluster && list.some((save) => save.cluster === urlCluster)
      ? urlCluster
      : active.data && list.some((save) => save.cluster === active.data)
        ? active.data
        : null
  const selectedSave = list.find((save) => save.cluster === derived) ?? null

  function selectSave(cluster: string) {
    const next = new URLSearchParams(searchParams)
    next.set('cluster', cluster)
    setSearchParams(next, { replace: true })
  }

  // 列表刷新/上传/删除后 URL 里的 cluster 可能已不存在：清掉参数并回落到 active。
  useEffect(() => {
    if (!urlCluster || !saves.data) return
    if (saves.data.some((save) => save.cluster === urlCluster)) return
    const next = new URLSearchParams(searchParams)
    next.delete('cluster')
    setSearchParams(next, { replace: true })
  }, [urlCluster, saves.data, searchParams, setSearchParams])
  const configTabs = selectedSave
    ? [
        {
          value: 'cluster',
          label: (
            <span className="inline-flex items-center gap-1.5">
              集群配置
              <span className="text-xs opacity-70">cluster.ini</span>
            </span>
          ),
        },
        ...selectedSave.shards.map((shard) => ({
          value: shard.name,
          label: (
            <span className="inline-flex items-center gap-1.5">
              {shard.name}
              <span className="text-xs opacity-70">server.ini</span>
            </span>
          ),
        })),
        {
          value: 'mods',
          label: '模组',
        },
      ]
    : []
  // 切到别的 cluster 时 derive 回「集群配置」，不需要 effect 里 setState。
  const activeTab =
    configTab.cluster === selectedSave?.cluster &&
    (configTab.tab === 'mods' ||
      (configTab.tab !== 'cluster' &&
        selectedSave?.shards.some((shard) => shard.name === configTab.tab)))
      ? configTab.tab
      : 'cluster'

  function focusRow(index: number) {
    const rows = listRef.current?.querySelectorAll<HTMLButtonElement>('[data-save-row]')
    if (!rows || rows.length === 0) return
    rows[Math.max(0, Math.min(rows.length - 1, index))]?.focus()
  }

  async function refreshSaves(target: 'list' | 'current') {
    if (savesRefreshRef.current) return
    savesRefreshRef.current = true
    setSavesRefreshing(target)
    try {
      const result = await saves.refetch()
      if (result.data) {
        const cluster = result.data.find((save) => save.active)?.cluster ?? null
        queryClient.setQueryData(['saves', 'active'], cluster)
      }
    } catch {
      // 查询错误由 ToastOnChange 呈现。
    } finally {
      savesRefreshRef.current = false
      setSavesRefreshing(null)
    }
  }

  const apply = useMutation({
    mutationFn: (cluster: string) => api.applySave(cluster),
    onSuccess: async (result) => {
      const text = result.restart_required
        ? `已应用 ${result.active_cluster}${result.message ? `：${result.message}` : '；先停再启才会生效。'}`
        : `已应用 ${result.active_cluster}。监控页的启停控制台现在会以它启动。`
      if (result.restart_required) toast.warn(text)
      else toast.success(text)
      await queryClient.invalidateQueries({ queryKey: ['saves'] })
      await queryClient.invalidateQueries({ queryKey: ['state'] })
      await queryClient.invalidateQueries({ queryKey: ['metrics'] })
    },
    onError: (error) => {
      toast.error(describeError(error))
    },
  })

  const remove = useMutation({
    mutationFn: (cluster: string) => api.deleteSave(cluster),
    onSuccess: async (result) => {
      setDeleteTarget(null)
      toast.success(`已删除存档 ${result.cluster}`)
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: ['saves'] }),
        queryClient.invalidateQueries({ queryKey: ['saves', 'active'] }),
        queryClient.invalidateQueries({ queryKey: ['state'] }),
      ])
    },
    onError: (error) => {
      toast.error(describeError(error))
    },
  })

  const upload = useMutation({
    mutationFn: (input: { file: File; overwrite: boolean }) =>
      api.uploadSave(input.file, input.overwrite, setUploadProgress),
    onSuccess: async (result, input) => {
      const cluster =
        result.cluster ??
        result.active_cluster ??
        result.name ??
        input.file.name.replace(/\.zip$/i, '')
      setUploadError(null)
      setUploadConflict(false)
      setUploadProgress(100)
      toast.success(`已上传存档 ${cluster}`)
      await queryClient.invalidateQueries({ queryKey: ['saves'], refetchType: 'none' })
      await Promise.all([saves.refetch(), active.refetch()])
      selectSave(cluster)
      setConfigTab({ cluster, tab: 'cluster' })
      setUploadOpen(false)
      setUploadFile(null)
      setUploadProgress(0)
    },
    onError: (error) => {
      setUploadProgress(0)
      setUploadError(describeError(error))
      setUploadConflict(error instanceof ApiError && error.status === 409)
    },
  })

  function openUpload() {
    setUploadOpen(true)
    setUploadFile(null)
    setUploadError(null)
    setUploadConflict(false)
    setUploadProgress(0)
  }

  function startUpload(file: File) {
    setUploadFile(file)
    setUploadError(null)
    setUploadConflict(false)
    setUploadProgress(0)
    upload.mutate({ file, overwrite: false })
  }

  function acceptFiles(files: File[]) {
    if (files.length === 0) return
    const zip = files.find((file) => /\.zip$/i.test(file.name))
    if (files.some((file) => !/\.zip$/i.test(file.name))) {
      toast.error('只接受 .zip')
    }
    if (zip) startUpload(zip)
  }

  function chooseUploadFile(event: ChangeEvent<HTMLInputElement>) {
    const files = Array.from(event.target.files ?? [])
    event.target.value = ''
    acceptFiles(files)
  }

  function handleDrop(event: DragEvent<HTMLDivElement>) {
    event.preventDefault()
    setDragActive(false)
    acceptFiles(Array.from(event.dataTransfer.files))
  }

  return (
    <div className="flex h-full min-h-0 flex-col">
      <PageHeader
        eyebrow="Saves"
        title="存档"
        description="saves-root 下的 Cluster_*；应用后监控页的启停控制台会使用 active_cluster。"
        actions={
          <>
            <Badge tone={active.data ? 'success' : 'warn'}>
              <StatusDot tone={active.data ? 'success' : 'warn'} />
              {active.data ? `当前应用存档-${active.data}` : '当前应用存档-未应用'}
            </Badge>
          </>
        }
      />

      <div className="min-h-0 flex-1 p-4">
        <div className="mx-auto flex h-full min-h-0 max-w-[1500px] flex-col gap-3">
          <ToastOnChange
            message={saves.error ? describeError(saves.error) : null}
            onceKey="saves"
          />
          {!active.data && !active.isPending ? (
            <div className="shrink-0 rounded-lg border border-warn/35 border-l-[3px] bg-transparent px-3.5 py-2.5 text-base text-ink">
              当前没有已应用的存档；监控页的启动按钮会保持禁用。在右侧列表点「应用」选择一个 Cluster_*。
            </div>
          ) : null}

          {saves.error && !saves.data ? (
            <ErrorState message={describeError(saves.error)} onRetry={() => void saves.refetch()} />
          ) : (
            <div className="grid min-h-0 flex-1 grid-rows-[minmax(0,0.85fr)_minmax(0,1.15fr)] gap-3 xl:grid-cols-[380px_minmax(0,1fr)] xl:grid-rows-1">
              <Card enterIndex={0} className="flex min-h-0 flex-col overflow-hidden">
                <CardHeader
                  title="存档列表"
                  subtitle={`当前应用存档-${active.data ?? '未应用'}`}
                  aside={
                    <div className="flex items-center gap-2">
                      <Badge tone="neutral">{list.length} clusters</Badge>
                      <IconButton
                        label="刷新存档列表"
                        disabled={savesRefreshing !== null}
                        onClick={() => void refreshSaves('list')}
                      >
                        {savesRefreshing === 'list' ? (
                          <Spinner size={14} />
                        ) : (
                          <RefreshIcon size={14} />
                        )}
                      </IconButton>
                    </div>
                  }
                />
                <div className="shrink-0 border-b border-line p-2">
                  <div className="flex items-center gap-2">
                    <div className="relative min-w-0 flex-1">
                      <SearchIcon
                        size={14}
                        className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-faint"
                      />
                      <TextInput
                        value={search}
                        placeholder="搜索 cluster…"
                        aria-label="搜索存档"
                        className="pr-8 pl-8"
                        onChange={(event) => setSearch(event.target.value)}
                        onKeyDown={(event) => {
                          if (event.key === 'ArrowDown') {
                            event.preventDefault()
                            focusRow(0)
                          } else if (event.key === 'Enter' && sortedList.length > 0) {
                            event.preventDefault()
                            selectSave(sortedList[0].cluster)
                            focusRow(0)
                          } else if (event.key === 'Escape') {
                            setSearch('')
                          }
                        }}
                      />
                      {search ? (
                        <button
                          type="button"
                          aria-label="清空搜索"
                          title="清空搜索"
                          onClick={() => setSearch('')}
                          className="absolute top-1/2 right-1.5 inline-flex size-6 -translate-y-1/2 items-center justify-center rounded-md text-faint hover:bg-hover/30 hover:text-ink"
                        >
                          <XIcon size={13} />
                        </button>
                      ) : null}
                    </div>
                    <IconButton
                      label={sortAsc ? '升序' : '降序'}
                      onClick={() => setSortAsc((current) => !current)}
                    >
                      {sortAsc ? '↑' : '↓'}
                    </IconButton>
                  </div>
                  <Button
                    variant="secondary"
                    icon={<UploadIcon size={13} />}
                    className="mt-1.5 w-full"
                    onClick={openUpload}
                  >
                    上传存档
                  </Button>
                  <p className="mt-1.5 px-0.5 text-xs text-faint">
                    匹配 {filteredList.length} / 共 {list.length}
                  </p>
                </div>
                <div ref={listRef} className="scroll-slim min-h-0 flex-1 overflow-y-auto p-2">
                  <div aria-live="polite" aria-busy={savesRefreshing === 'list'}>
                  {savesRefreshing === 'list' ? (
                    <div
                      key="saves-list-refresh-loading"
                      data-saves-list-refresh-loading="1"
                      className={cn(effects.motionEnabled && 'animate-fade-in')}
                    >
                      <SkeletonRows rows={5} animated={effects.motionEnabled} />
                    </div>
                  ) : saves.isPending ? (
                    <SkeletonRows rows={5} />
                  ) : list.length === 0 ? (
                    <EmptyState
                      icon={<ArchiveIcon size={36} />}
                      title="saves-root 下没有 Cluster_*"
                      description="用 dstjit serve --saves-root 指向包含 Cluster_* 的目录；也可以先用一份现成存档。"
                    />
                  ) : filteredList.length === 0 ? (
                    <EmptyState
                      icon={<SearchIcon size={32} />}
                      title="没有匹配的存档"
                      description={`没有 cluster 名包含 “${search.trim()}”。`}
                      action={
                        <Button size="sm" variant="secondary" onClick={() => setSearch('')}>
                          清空搜索
                        </Button>
                      }
                    />
                  ) : (
                    <div className="flex flex-col gap-1.5">
                      {sortedList.map((save, index) => (
                        <SaveRow
                          key={save.cluster}
                          index={index}
                          save={save}
                          selected={save.cluster === derived}
                          applying={apply.isPending && apply.variables === save.cluster}
                          deleting={remove.isPending && remove.variables === save.cluster}
                          onSelect={() => selectSave(save.cluster)}
                          onApply={() => apply.mutate(save.cluster)}
                          onDelete={() => setDeleteTarget(save)}
                          onNavigate={focusRow}
                        />
                      ))}
                    </div>
                  )}
                  </div>
                </div>
              </Card>

              {selectedSave ? (
                <Card enterIndex={1} className="flex min-h-0 flex-col overflow-hidden">
                  <div className="flex flex-wrap items-center gap-x-2 gap-y-1.5 border-b border-line px-3.5 py-2">
                    <span
                      className="min-w-0 truncate text-md font-semibold text-ink"
                      title={selectedSave.cluster}
                    >
                      {selectedSave.cluster}
                    </span>
                    {selectedSave.running ? (
                      <Badge tone="info" className="shrink-0">
                        <StatusDot tone="info" pulse />
                        running
                      </Badge>
                    ) : null}
                    {savesRefreshing === 'current' ? (
                      <div
                        data-saves-current-refresh-loading="1"
                        className={cn('min-w-0 flex-1', effects.motionEnabled && 'animate-fade-in')}
                      >
                        <SkeletonRows rows={1} animated={effects.motionEnabled} />
                      </div>
                    ) : (
                      <span className="min-w-0 truncate text-sm text-faint">
                        {selectedSave.shards.length} shards · {formatMB(selectedSave.size_mb)} ·{' '}
                        {formatTimeAgo(selectedSave.mtime)}
                      </span>
                    )}
                    <div className="ml-auto flex shrink-0 items-center gap-2">
                      {selectedSave.active ? (
                        <Badge tone="success">已应用</Badge>
                      ) : (
                        <Button
                          size="sm"
                          variant="primary"
                          loading={apply.isPending && apply.variables === selectedSave.cluster}
                          onClick={() => apply.mutate(selectedSave.cluster)}
                        >
                          应用此存档
                        </Button>
                      )}
                      <IconButton
                        label="刷新当前存档"
                        onClick={() => void refreshSaves('current')}
                        disabled={savesRefreshing !== null}
                      >
                        {savesRefreshing === 'current' ? (
                          <Spinner size={14} />
                        ) : (
                          <RefreshIcon size={14} />
                        )}
                      </IconButton>
                    </div>
                  </div>
                  <div className="flex shrink-0 items-center gap-2 border-b border-line px-3 py-2">
                    <SegmentedTabs
                      ariaLabel="存档表单"
                      items={configTabs}
                      value={activeTab}
                      onChange={(next) => setConfigTab({ cluster: selectedSave.cluster, tab: next })}
                    />
                  </div>
                  <div className="scroll-slim flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-2">
                    <Card enterIndex={0} className="shrink-0">
                      {activeTab === 'mods' ? (
                        <SaveModsPanel
                          key={`${selectedSave.cluster}:mods`}
                          cluster={selectedSave.cluster}
                        />
                      ) : (
                        <SaveConfigPanel
                          key={activeTab}
                          cluster={selectedSave.cluster}
                          shard={activeTab === 'cluster' ? null : activeTab}
                        />
                      )}
                    </Card>
                  </div>
                </Card>
              ) : (
                <Card enterIndex={1} className="grid min-h-0 place-items-center overflow-hidden">
                  <EmptyState
                    icon={<ArchiveIcon size={40} />}
                    title="选中一个存档"
                    description="左侧列表选中 cluster 后，这里会显示 cluster.ini 与各 shard 的 server.ini 表单。"
                  />
                </Card>
              )}
            </div>
          )}
        </div>
      </div>

      <Dialog
        open={uploadOpen}
        onClose={() => {
          if (!upload.isPending) setUploadOpen(false)
        }}
        title="上传存档"
        footer={
          <>
            <Button
              variant="secondary"
              onClick={() => uploadInput.current?.click()}
              disabled={upload.isPending}
            >
              手动上传
            </Button>
            {uploadConflict ? (
              <Button
                variant="danger"
                loading={upload.isPending}
                disabled={!uploadFile}
                onClick={() => uploadFile && upload.mutate({ file: uploadFile, overwrite: true })}
              >
                覆盖
              </Button>
            ) : null}
            <Button
              variant="ghost"
              onClick={() => setUploadOpen(false)}
              disabled={upload.isPending}
            >
              取消
            </Button>
          </>
        }
      >
        <div className="grid gap-3">
          <ToastOnChange message={uploadError} />
          <input
            ref={uploadInput}
            type="file"
            accept=".zip,application/zip"
            className="hidden"
            onChange={chooseUploadFile}
          />
          <div
            aria-label="拖放上传"
            onDragEnter={(event) => {
              event.preventDefault()
              setDragActive(true)
            }}
            onDragOver={(event) => {
              event.preventDefault()
              setDragActive(true)
            }}
            onDragLeave={(event) => {
              if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
                setDragActive(false)
              }
            }}
            onDrop={handleDrop}
            className={cn(
              'relative grid place-items-center gap-2 overflow-hidden rounded-lg border border-dashed px-4 py-6 transition-colors',
              dragActive ? 'border-accent bg-hover/30' : 'border-line',
            )}
          >
            <span
              aria-hidden="true"
              className="state-grid pointer-events-none absolute inset-0"
            />
            {uploadFile ? (
              <span
                className="relative max-w-full truncate text-sm text-muted"
                title={uploadFile.name}
              >
                {uploadFile.name} · {formatUploadSize(uploadFile.size)}
              </span>
            ) : (
              <UploadIcon size={22} className="relative text-faint" />
            )}
            {upload.isPending ? (
              <div className="relative grid w-full gap-1">
                <div
                  className="h-1.5 overflow-hidden rounded-full bg-hover/70"
                  role="progressbar"
                  aria-label="上传进度"
                  aria-valuenow={uploadProgress}
                  aria-valuemin={0}
                  aria-valuemax={100}
                >
                  <div
                    className="h-full rounded-full bg-accent transition-[width] duration-150"
                    style={{ width: `${uploadProgress}%` }}
                  />
                </div>
                <span className="tnum text-center text-xs text-faint">{uploadProgress}%</span>
              </div>
            ) : null}
          </div>
        </div>
      </Dialog>

      <Dialog
        open={deleteTarget !== null}
        onClose={() => {
          if (!remove.isPending) setDeleteTarget(null)
        }}
        title="删除存档"
        footer={
          <>
            <Button
              variant="ghost"
              onClick={() => setDeleteTarget(null)}
              disabled={remove.isPending}
            >
              取消
            </Button>
            <Button
              variant="danger"
              loading={remove.isPending}
              onClick={() => deleteTarget && remove.mutate(deleteTarget.cluster)}
            >
              删除
            </Button>
          </>
        }
      >
        <p className="text-sm text-muted">
          确认删除{' '}
          <span className="font-mono break-all text-ink">{deleteTarget?.cluster}</span>？
        </p>
      </Dialog>
    </div>
  )
}

function formatUploadSize(bytes: number) {
  return bytes < 1024 ? `${bytes} B` : formatKB(bytes / 1024)
}

function SaveRow({
  index,
  save,
  selected,
  applying,
  deleting,
  onSelect,
  onApply,
  onDelete,
  onNavigate,
}: {
  index: number
  save: SaveEntry
  selected: boolean
  applying: boolean
  deleting: boolean
  onSelect: () => void
  onApply: () => void
  onDelete: () => void
  onNavigate: (index: number) => void
}) {
  return (
    <div
      className={cn(
        'rounded-lg border transition-colors',
        selected ? 'border-accent/40 bg-hover/40' : 'border-line bg-transparent hover:bg-hover/25',
      )}
    >
      <div className="flex items-start gap-2 p-2.5">
        <button
          type="button"
          data-save-row={index}
          className="min-w-0 flex-1 rounded text-left focus-visible:outline-2 focus-visible:outline-offset-2"
          onClick={onSelect}
          onKeyDown={(event) => {
            if (event.key === 'ArrowDown') {
              event.preventDefault()
              onNavigate(index + 1)
            } else if (event.key === 'ArrowUp') {
              event.preventDefault()
              onNavigate(index - 1)
            }
          }}
        >
          <div className="flex flex-wrap items-center gap-1.5">
            <span className="truncate text-sm font-semibold text-ink">{save.cluster}</span>
            {save.active ? <Badge tone="success">当前应用</Badge> : null}
            {save.running ? (
              <Badge tone="info">
                <StatusDot tone="info" pulse />
                RUNNING
              </Badge>
            ) : null}
          </div>
          <p className="mt-1 text-xs text-faint">
            {save.shards.length} shards · {formatMB(save.size_mb)} · {formatUnixTime(save.mtime)}
          </p>
          <div className="mt-1.5 flex flex-wrap gap-1">
            {save.shards.map((shard) => (
              <span
                key={shard.name}
                className="rounded border border-line bg-transparent px-1.5 py-px font-mono text-xs text-muted"
              >
                {shard.name}
                {shard.is_master ? ' · master' : ''}
              </span>
            ))}
          </div>
        </button>
        <div className="flex shrink-0 items-center gap-1">
          <Button
            size="sm"
            variant={save.active ? 'ghost' : 'secondary'}
            loading={applying}
            disabled={save.active || applying || deleting}
            onClick={onApply}
          >
            {save.active ? '已应用' : '应用'}
          </Button>
          <IconButton
            label={save.running ? '运行中不可删除' : '删除存档'}
            disabled={save.running || applying || deleting}
            onClick={onDelete}
          >
            {deleting ? <Spinner size={14} /> : <TrashIcon size={14} />}
          </IconButton>
        </div>
      </div>
    </div>
  )
}
