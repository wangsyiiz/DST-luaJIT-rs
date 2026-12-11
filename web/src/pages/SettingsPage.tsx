import { useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useConfigQuery } from '../app/queries'
import { useTheme, type ThemeMode } from '../app/theme-context'
import { PlugIcon, RefreshIcon, SettingsIcon } from '../components/icons'
import {
  DangerConfirmDialog,
  SchemaForm,
  WriteResultPanel,
} from '../components/schema/SchemaForm'
import { useSchemaDraft } from '../lib/useSchemaDraft'
import { Badge, type Tone } from '../components/ui/Badge'
import { Button, IconButton } from '../components/ui/Button'
import { Card, CardHeader } from '../components/ui/Card'
import { PageHeader } from '../components/ui/PageHeader'
import { SegmentedTabs } from '../components/ui/SegmentedTabs'
import { ErrorBanner, ErrorState, LoadingBlock } from '../components/ui/State'
import { toast } from '../components/ui/toast'
import { api } from '../lib/api/endpoints'
import { describeError } from '../lib/api/client'
import type { DoctorStatus, WriteResponse } from '../lib/api/types'

const DOCTOR_TONE: Record<DoctorStatus, Tone> = {
  PASS: 'success',
  WARN: 'warn',
  FAIL: 'danger',
}

export function SettingsPage() {
  const theme = useTheme()
  const queryClient = useQueryClient()
  const config = useConfigQuery()
  const schema = useQuery({
    queryKey: ['config-schema'],
    queryFn: ({ signal }) => api.configSchema(signal),
  })

  const fields = schema.data?.fields ?? []
  const draft = useSchemaDraft(fields, config.data?.values ?? {})
  const [result, setResult] = useState<WriteResponse | null>(null)
  const [saveError, setSaveError] = useState<string | null>(null)
  const [confirmOpen, setConfirmOpen] = useState(false)

  const save = useMutation({
    mutationFn: () => api.putConfig(draft.valuesForSubmit),
  })

  async function submit() {
    if (Object.keys(draft.errors).length > 0 || draft.changes.length === 0) return
    setSaveError(null)
    try {
      const response = await save.mutateAsync()
      setResult(response)
      setConfirmOpen(false)
      draft.reset()
      toast.success(`dstjit.json 已写入 ${response.written.length} 项`)
      await queryClient.invalidateQueries({ queryKey: ['config'] })
    } catch (error) {
      setSaveError(describeError(error))
    }
  }

  function requestSave() {
    if (Object.keys(draft.errors).length > 0 || draft.changes.length === 0) return
    if (draft.dangerFields.length > 0) {
      setConfirmOpen(true)
      return
    }
    void submit()
  }

  return (
    <div className="flex h-full flex-col">
      <PageHeader
        eyebrow="Settings"
        title="Settings"
        description="dstjit.json 基础配置与 doctor 自检；配置管理只在这一页。"
        actions={
          <>
            <Badge tone={draft.changes.length > 0 ? 'warn' : 'neutral'}>
              {draft.changes.length > 0 ? `${draft.changes.length} 项待保存` : '无改动'}
            </Badge>
            <IconButton
              label="刷新配置"
              onClick={() => {
                void config.refetch()
                void schema.refetch()
              }}
            >
              <RefreshIcon size={14} />
            </IconButton>
          </>
        }
      />

      <div className="scroll-slim min-h-0 flex-1 overflow-y-auto p-4">
        <div className="mx-auto flex max-w-4xl flex-col gap-3">
          <Card className="overflow-hidden">
            <CardHeader title="外观" subtitle="主题会立即生效并保存在本机" />
            <div className="p-3.5">
              <SegmentedTabs
                ariaLabel="主题"
                items={[
                  { value: 'system', label: '跟随系统' },
                  { value: 'light', label: '浅色' },
                  { value: 'dark', label: '深色' },
                ]}
                value={theme.mode}
                onChange={(next) => theme.setMode(next as ThemeMode)}
              />
            </div>
          </Card>

          <Card className="overflow-hidden">
            <CardHeader
              title={
                <span className="inline-flex items-center gap-2">
                  <SettingsIcon size={14} className="text-faint" />
                  dstjit.json
                </span>
              }
              subtitle={
                config.data?.path ? (
                  <span className="font-mono text-xs">{config.data.path}</span>
                ) : (
                  'steamcmd / server_dir / saves_root / lua_vm_type / … / relocations'
                )
              }
              aside={
                config.data ? (
                  <Badge tone={config.data.exists ? 'success' : 'warn'}>
                    {config.data.exists ? '存在' : '缺失'}
                  </Badge>
                ) : null
              }
            />
            <div className="p-3.5">
              {config.error ? (
                <ErrorState
                  message={describeError(config.error)}
                  onRetry={() => void config.refetch()}
                />
              ) : schema.error ? (
                <ErrorState
                  message={describeError(schema.error)}
                  onRetry={() => void schema.refetch()}
                />
              ) : config.isPending || schema.isPending ? (
                <LoadingBlock label="读取 /api/config 与 schema…" />
              ) : (
                <div className="flex flex-col gap-3">
                  {saveError ? <ErrorBanner message={saveError} /> : null}
                  {result ? <WriteResultPanel result={result} /> : null}
                  <SchemaForm
                    fields={fields}
                    current={draft.current}
                    errors={draft.errors}
                    onChange={draft.setValue}
                    disabled={save.isPending}
                  />
                  <div className="flex flex-wrap items-center justify-between gap-2 border-t border-line pt-3">
                    <p className="text-sm text-faint">
                      只提交改动过的键；路径类字段由后端做存在性校验（不存在返回 400）。
                    </p>
                    <Button
                      variant="primary"
                      loading={save.isPending}
                      disabled={draft.changes.length === 0 || Object.keys(draft.errors).length > 0}
                      onClick={requestSave}
                    >
                      保存配置 {draft.changes.length > 0 ? `(${draft.changes.length})` : ''}
                    </Button>
                  </div>
                </div>
              )}
            </div>
          </Card>

          <Card className="overflow-hidden">
            <CardHeader
              title={
                <span className="inline-flex items-center gap-2">
                  <PlugIcon size={14} className="text-faint" />
                  doctor
                </span>
              }
              subtitle="steamcmd / platform / ports / writable / signature / wrapper / disk"
            />
            {config.data?.doctor && config.data.doctor.length > 0 ? (
              <div className="divide-y divide-line">
                {config.data.doctor.map((item) => (
                  <div key={item.name} className="flex items-start gap-3 px-3.5 py-2">
                    <Badge tone={DOCTOR_TONE[item.status]}>{item.status}</Badge>
                    <code className="w-24 shrink-0 text-sm text-ink">{item.name}</code>
                    <span className="min-w-0 flex-1 text-sm break-words text-muted">{item.detail}</span>
                  </div>
                ))}
              </div>
            ) : (
              <div className="p-3.5 text-sm text-faint">
                当前后端响应里没有 doctor 结果。17c 的 HTTP API 未定义 doctor 端点；
                若部署版本没有附带，这里会保持为不可用状态。
              </div>
            )}
          </Card>

          <Card className="overflow-hidden">
            <CardHeader title="插件" subtitle="v1 只有接口占位，不做功能" />
            <div className="p-3.5 text-sm text-muted">
              后端返回 <code className="font-mono text-xs">{"{plugins:[]}"}</code>；插件路由约定挂在{' '}
              <code className="font-mono text-xs">/api/plugins/&lt;name&gt;/...</code>。本页不做插件管理。
            </div>
          </Card>
        </div>
      </div>

      <DangerConfirmDialog
        open={confirmOpen}
        fields={draft.dangerFields}
        current={draft.current}
        valuesForSubmit={draft.valuesForSubmit}
        pending={save.isPending}
        onClose={() => setConfirmOpen(false)}
        onConfirm={() => void submit()}
      />
    </div>
  )
}
