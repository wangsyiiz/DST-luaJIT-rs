import { useEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useConfigQuery } from '../app/queries'
import { useTheme } from '../app/theme-context'
import { useEffects } from '../app/effects'
import { useCursorFx } from '../app/cursorFx'
import { CopyIcon, PlugIcon, PlusIcon, RefreshIcon, SettingsIcon, TrashIcon } from '../components/icons'
import {
  DangerConfirmDialog,
  SchemaForm,
  WriteResultPanel,
} from '../components/schema/SchemaForm'
import { useSchemaDraft } from '../lib/useSchemaDraft'
import { Badge, type Tone } from '../components/ui/Badge'
import { Button, IconButton } from '../components/ui/Button'
import { Card, CardHeader } from '../components/ui/Card'
import { Dialog } from '../components/ui/Dialog'
import { PageHeader } from '../components/ui/PageHeader'
import { Field, TextInput, Toggle } from '../components/ui/Field'
import Stepper, { Step } from '../components/rb/Stepper/Stepper'
import { EmptyState, ErrorState, LoadingBlock, SkeletonRows } from '../components/ui/State'
import { Spinner } from '../components/ui/Spinner'
import { cn, formatUnixTime } from '../lib/format'
import { ToastOnChange } from '../components/ui/ToastOnChange'
import { toast } from '../components/ui/toast'
import { api } from '../lib/api/endpoints'
import { describeError } from '../lib/api/client'
import type {
  ApiToken,
  CreateTokenResponse,
  DoctorLevel,
  GitGlobalConfigRequest,
  GitGlobalConfigResponse,
  WriteResponse,
} from '../lib/api/types'

const DOCTOR_TONE: Record<DoctorLevel, Tone> = {
  ok: 'success',
  warn: 'warn',
  fail: 'danger',
}

const DOCTOR_LABEL: Record<DoctorLevel, string> = {
  ok: 'PASS',
  warn: 'WARN',
  fail: 'FAIL',
}

export function SettingsPage() {
  const theme = useTheme()
  const effects = useEffects()
  const cursorFx = useCursorFx()
  const queryClient = useQueryClient()
  const config = useConfigQuery()
  const schema = useQuery({
    queryKey: ['config-schema'],
    queryFn: ({ signal }) => api.configSchema(signal),
  })
  const doctor = useQuery({
    queryKey: ['doctor'],
    queryFn: ({ signal }) => api.doctor(false, signal),
    retry: false,
    refetchOnWindowFocus: false,
  })
  const doctorRefreshRef = useRef(false)
  const doctorRefresh = useMutation({
    mutationFn: () => api.doctor(true),
    onSuccess: (data) => queryClient.setQueryData(['doctor'], data),
    onError: (error) => toast.error(describeError(error)),
    onSettled: () => {
      doctorRefreshRef.current = false
    },
  })
  const doctorLoading = doctor.isPending || doctorRefresh.isPending
  function requestDoctorRefresh() {
    if (doctorRefreshRef.current) return
    doctorRefreshRef.current = true
    doctorRefresh.mutate()
  }
  const configRefreshRef = useRef(false)
  const [configRefreshing, setConfigRefreshing] = useState(false)
  async function requestConfigRefresh() {
    if (configRefreshRef.current) return
    configRefreshRef.current = true
    setConfigRefreshing(true)
    try {
      await config.refetch()
      if (!schema.data) await schema.refetch()
    } catch {
      // 查询错误由 config.error 与 ToastOnChange 呈现。
    } finally {
      configRefreshRef.current = false
      setConfigRefreshing(false)
    }
  }
  useEffect(() => {
    if (doctor.error) toast.error(describeError(doctor.error))
  }, [doctor.error])

  const fields = schema.data?.fields ?? []
  const draft = useSchemaDraft(fields, config.data?.values ?? {})
  const [result, setResult] = useState<WriteResponse | null>(null)
  const [saveError, setSaveError] = useState<string | null>(null)
  const [confirmOpen, setConfirmOpen] = useState(false)
  const [step, setStep] = useState(1)
  const basicFields = fields.filter((field) => !field.path && field.type !== 'map')
  const pathFields = fields.filter((field) => field.path)
  const advancedFields = fields.filter((field) => field.type === 'map')
  const stepFields = step === 1 ? basicFields : step === 2 ? pathFields : advancedFields
  const stepHasErrors = stepFields.some((field) => Boolean(draft.errors[field.key]))
  const nextDisabled = stepHasErrors || (step === 3 && draft.changes.length === 0)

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
      toast.success(`dstjit.json 已写入 ${(response.written ?? []).length} 项`)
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
              onClick={() => void requestConfigRefresh()}
              disabled={configRefreshing}
            >
              {configRefreshing ? <Spinner size={14} /> : <RefreshIcon size={14} />}
            </IconButton>
          </>
        }
      />

      <div className="scroll-slim min-h-0 flex-1 overflow-y-auto p-4">
        <div className="mx-auto flex max-w-4xl flex-col gap-3">
          <Card enterIndex={0} className="overflow-hidden">
            <CardHeader title="外观" subtitle="主题在右上角切换；动效与光标特效即时生效" />
            <div className="divide-y divide-line">
              <SettingRow
                label="界面动效"
                help="关闭后面板光效、进场动画与其它悬浮特效退回静态；系统 reduced-motion 同样生效。"
              >
                <Toggle checked={effects.enabled} onChange={effects.setEnabled} label="UI 动效" />
              </SettingRow>
              <SettingRow
                label="光标特效"
                help={
                  effects.motionEnabled
                    ? 'SplashCursor 光标流体；关闭后不会加载它的懒加载 chunk。'
                    : '不可用：全局「动效」已关闭，或系统开启了减少动态效果。'
                }
              >
                <Toggle
                  checked={cursorFx.enabled}
                  onChange={cursorFx.setEnabled}
                  disabled={!effects.motionEnabled}
                  label={
                    effects.motionEnabled ? '光标特效' : '光标特效（不可用：全局动效已关闭或系统减少动态效果）'
                  }
                />
              </SettingRow>
            </div>
          </Card>

          <Card enterIndex={1} className="overflow-hidden">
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
            <div className="p-3.5" aria-live="polite" aria-busy={configRefreshing}>
              {configRefreshing ? (
                <div
                  key="config-refresh-loading"
                  data-config-refresh-loading="1"
                  className={cn(effects.motionEnabled && 'animate-fade-in')}
                >
                  <SkeletonRows rows={5} animated={effects.motionEnabled} />
                </div>
              ) : config.error ? (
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
                <Stepper
                  step={step}
                  onStepChange={setStep}
                  onFinalStepCompleted={() => {
                    requestSave()
                    setStep(4)
                  }}
                  indicator="numbers"
                  orientation="horizontal"
                  transition={effects.motionEnabled ? 'slide' : 'none'}
                  linear
                  frame={false}
                  radius={12}
                  width="100%"
                  theme={theme.mode === 'dark' ? 'dark' : 'light'}
                  backButtonText="上一步"
                  nextButtonText="下一步"
                  completeButtonText={save.isPending ? '保存中…' : '保存配置'}
                  nextButtonProps={{ disabled: nextDisabled }}
                  showFooter
                  style={
                    {
                      '--stepper-frame': 'transparent',
                      '--stepper-frame-edge': 'var(--border)',
                      '--stepper-frame-highlight': 'transparent',
                      '--stepper-frame-shadow': 'none',
                      '--stepper-tile': 'transparent',
                      '--stepper-tile-edge': 'var(--border)',
                      '--stepper-tile-highlight': 'transparent',
                      '--stepper-tile-shadow': 'none',
                      '--stepper-well': 'transparent',
                      '--stepper-track': 'var(--border)',
                      '--stepper-ink': 'var(--text)',
                      '--stepper-muted': 'var(--text-muted)',
                      '--stepper-faint': 'var(--text-faint)',
                      '--stepper-ring': 'var(--focus-ring)',
                      '--stepper-solid': 'var(--accent)',
                      '--stepper-solid-ink': 'var(--accent-contrast)',
                      '--stepper-hover-fill': 'var(--hover)',
                      '--stepper-hover': 'none',
                      '--stepper-solid-hover': 'none',
                      '--stepper-press': 'none',
                    } as CSSProperties
                  }
                  completedContent={
                    <div className="flex flex-col gap-3 p-3">
                      {save.isPending ? (
                        <LoadingBlock label="保存中…" />
                      ) : saveError ? (
                        <ToastOnChange message={saveError} />
                      ) : result ? (
                        <WriteResultPanel result={result} />
                      ) : (
                        <p className="text-sm text-muted">已保存。</p>
                      )}
                      <div>
                        <Button variant="secondary" onClick={() => setStep(3)}>
                          返回修改
                        </Button>
                      </div>
                    </div>
                  }
                >
                  <Step title="基础" description="VM 与行为">
                    <SchemaForm
                      fields={basicFields}
                      current={draft.current}
                      errors={draft.errors}
                      onChange={draft.setValue}
                      disabled={save.isPending}
                    />
                  </Step>
                  <Step title="路径" description="安装与存档路径">
                    <SchemaForm
                      fields={pathFields}
                      current={draft.current}
                      errors={draft.errors}
                      onChange={draft.setValue}
                      disabled={save.isPending}
                    />
                  </Step>
                  <Step title="高级" description="relocations">
                    <SchemaForm
                      fields={advancedFields}
                      current={draft.current}
                      errors={draft.errors}
                      onChange={draft.setValue}
                      disabled={save.isPending}
                    />
                  </Step>
                </Stepper>
              )}
            </div>
          </Card>

          <Card enterIndex={2} className="overflow-hidden">
            <CardHeader
              title={
                <span className="inline-flex items-center gap-2">
                  <PlugIcon size={14} className="text-faint" />
                  doctor
                </span>
              }
              subtitle="steamcmd / platform / ports / writable / signature / wrapper / disk"
              aside={
                <div className="flex flex-wrap items-center justify-end gap-2">
                  {doctor.data ? (
                    <>
                      <Badge tone="success">PASS {doctor.data.summary.ok}</Badge>
                      <Badge tone="warn">WARN {doctor.data.summary.warn}</Badge>
                      <Badge tone="danger">FAIL {doctor.data.summary.fail}</Badge>
                    </>
                  ) : null}
                  <Button
                    size="sm"
                    variant="secondary"
                    aria-label="重新检测"
                    onClick={requestDoctorRefresh}
                    loading={doctorRefresh.isPending}
                    icon={<RefreshIcon size={13} />}
                  >
                    重新检测
                  </Button>
                </div>
              }
            />
            <div aria-live="polite" aria-busy={doctorLoading}>
              {doctorLoading ? (
                doctorRefresh.isPending ? (
                  <div
                    key="doctor-loading"
                    data-doctor-loading="1"
                    className={cn('py-1', effects.motionEnabled && 'animate-fade-in')}
                  >
                    <SkeletonRows
                      rows={Math.max(doctor.data?.checks.length ?? 4, 4)}
                      animated={effects.motionEnabled}
                    />
                  </div>
                ) : (
                  <div className="p-3.5">
                    <LoadingBlock label="运行 dstjit doctor…" />
                  </div>
                )
              ) : doctor.data ? (
                <div
                  key="doctor-results"
                  data-doctor-results="1"
                  className={cn('divide-y divide-line', effects.motionEnabled && 'animate-fade-in')}
                >
                  {doctor.data.checks.map((item) => (
                    <div key={item.name} className="flex items-start gap-3 px-3.5 py-2">
                      <Badge tone={DOCTOR_TONE[item.level]}>{DOCTOR_LABEL[item.level]}</Badge>
                      <code className="w-24 shrink-0 text-sm text-ink">{item.name}</code>
                      <span className="min-w-0 flex-1 text-sm break-words text-muted">{item.evidence}</span>
                    </div>
                  ))}
                </div>
              ) : doctor.error ? (
                <div key="doctor-error" className="p-3.5">
                  <ErrorState
                    message={describeError(doctor.error)}
                    onRetry={requestDoctorRefresh}
                  />
                </div>
              ) : (
                <div key="doctor-initial-loading" className="p-3.5">
                  <LoadingBlock label="运行 dstjit doctor…" />
                </div>
              )}
            </div>
          </Card>

          <GitGlobalSettingsCard />
          <ApiTokensCard />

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

function formatTokenTime(value: number | null | undefined): string {
  if (value === null || value === undefined) return '—'
  // 契约是 Unix 秒；若后端返回毫秒也兼容，避免显示成异常年份。
  const seconds = value > 1e12 ? Math.floor(value / 1000) : value
  return formatUnixTime(seconds)
}

async function writeClipboard(text: string): Promise<void> {
  if (navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(text)
      return
    } catch {
      // 非安全上下文或权限被拒时退回 execCommand。
    }
  }
  const area = document.createElement('textarea')
  area.value = text
  area.setAttribute('readonly', '')
  area.style.position = 'fixed'
  area.style.top = '-1000px'
  document.body.appendChild(area)
  area.select()
  try {
    if (!document.execCommand('copy')) throw new Error('浏览器拒绝复制')
  } finally {
    document.body.removeChild(area)
  }
}

function GitGlobalSettingsCard() {
  const query = useQuery({
    queryKey: ['git-global-config'],
    queryFn: ({ signal }) => api.gitGlobalConfig(signal),
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  })
  return (
    <Card enterIndex={3} className="overflow-hidden">
      <CardHeader
        title={
          <span className="inline-flex items-center gap-2">
            <SettingsIcon size={14} className="text-faint" />
            Git 全局设置
          </span>
        }
      />
      <div className="p-3.5" aria-live="polite" aria-busy={query.isFetching}>
        {query.isPending ? (
          <LoadingBlock label="读取 Git 全局设置…" />
        ) : query.error && !query.data ? (
          <ErrorState
            message={describeError(query.error)}
            onRetry={() => void query.refetch()}
          />
        ) : query.data ? (
          <GitGlobalSettingsForm initial={query.data} />
        ) : null}
      </div>
    </Card>
  )
}

function GitGlobalSettingsForm({ initial }: { initial: GitGlobalConfigResponse }) {
  const queryClient = useQueryClient()
  const [name, setName] = useState(initial.name)
  const [email, setEmail] = useState(initial.email)
  const save = useMutation({
    mutationFn: (body: GitGlobalConfigRequest) => api.putGitGlobalConfig(body),
    onSuccess: (data) => {
      const next = { name: data.name ?? '', email: data.email ?? '' }
      setName(next.name)
      setEmail(next.email)
      queryClient.setQueryData(['git-global-config'], next)
      toast.success('Git 全局设置已保存')
    },
    onError: (error) => toast.error(describeError(error)),
  })

  function submit() {
    const trimmedName = name.trim()
    const trimmedEmail = email.trim()
    save.mutate({
      name: trimmedName === '' ? null : trimmedName,
      email: trimmedEmail === '' ? null : trimmedEmail,
    })
  }

  return (
    <form
      className="grid gap-3 sm:grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto] sm:items-end"
      onSubmit={(event) => {
        event.preventDefault()
        submit()
      }}
    >
      <Field label="user.name" htmlFor="settings-git-name">
        <TextInput
          id="settings-git-name"
          value={name}
          onChange={(event) => setName(event.target.value)}
          disabled={save.isPending}
          autoComplete="off"
        />
      </Field>
      <Field label="user.email" htmlFor="settings-git-email">
        <TextInput
          id="settings-git-email"
          value={email}
          onChange={(event) => setEmail(event.target.value)}
          disabled={save.isPending}
          autoComplete="off"
        />
      </Field>
      <Button
        type="submit"
        variant="primary"
        loading={save.isPending}
        disabled={save.isPending}
        data-testid="settings-git-save"
      >
        保存
      </Button>
    </form>
  )
}

function ApiTokensCard() {
  const queryClient = useQueryClient()
  const tokensQuery = useQuery({
    queryKey: ['api-tokens'],
    queryFn: ({ signal }) => api.tokens(signal),
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  })
  const [createOpen, setCreateOpen] = useState(false)
  const [tokenName, setTokenName] = useState('')
  const [tokenNameError, setTokenNameError] = useState<string | null>(null)
  const [createdToken, setCreatedToken] = useState<CreateTokenResponse | null>(null)
  const [revokingId, setRevokingId] = useState<string | null>(null)

  const create = useMutation({
    mutationFn: (name: string) => api.createToken({ name }),
    onSuccess: (data) => {
      setCreatedToken(data)
      setTokenName('')
      setTokenNameError(null)
    },
    onError: (error) => toast.error(describeError(error)),
  })

  const tokens = tokensQuery.data?.tokens ?? []

  function openCreate() {
    create.reset()
    setTokenName('')
    setTokenNameError(null)
    setCreatedToken(null)
    setCreateOpen(true)
  }

  function closeCreate() {
    if (create.isPending) return
    const shouldRefresh = createdToken !== null
    setCreateOpen(false)
    setCreatedToken(null)
    setTokenName('')
    setTokenNameError(null)
    create.reset()
    if (shouldRefresh) void queryClient.invalidateQueries({ queryKey: ['api-tokens'] })
  }

  function submitCreate() {
    const trimmed = tokenName.trim()
    if (!trimmed) {
      setTokenNameError('名称不能为空')
      return
    }
    setTokenNameError(null)
    create.mutate(trimmed)
  }

  async function copyToken() {
    if (!createdToken) return
    try {
      await writeClipboard(createdToken.token)
      toast.success('Token 已复制')
    } catch (error) {
      toast.error(`复制失败：${describeError(error)}`)
    }
  }

  async function revoke(token: ApiToken) {
    if (revokingId) return
    setRevokingId(token.id)
    try {
      await api.deleteToken(token.id)
      toast.success(`已撤销 ${token.name}`)
      await queryClient.invalidateQueries({ queryKey: ['api-tokens'] })
    } catch (error) {
      toast.error(describeError(error))
    } finally {
      setRevokingId(null)
    }
  }

  return (
    <>
      <Card enterIndex={4} className="overflow-hidden">
        <CardHeader
          title={
            <span className="inline-flex items-center gap-2">
              <PlugIcon size={14} className="text-faint" />
              API Token
            </span>
          }
          aside={
            <Button
              size="sm"
              variant="primary"
              icon={<PlusIcon size={13} />}
              onClick={openCreate}
              data-testid="token-create-open"
            >
              创建 Token
            </Button>
          }
        />
        <div aria-live="polite" aria-busy={tokensQuery.isFetching}>
          {tokensQuery.isPending ? (
            <SkeletonRows rows={3} />
          ) : tokensQuery.error && !tokensQuery.data ? (
            <ErrorState
              message={describeError(tokensQuery.error)}
              onRetry={() => void tokensQuery.refetch()}
            />
          ) : tokens.length === 0 ? (
            <EmptyState title="还没有 API Token" />
          ) : (
            <div className="divide-y divide-line">
              {tokens.map((token) => (
                <div
                  key={token.id}
                  data-testid="token-row"
                  data-token-id={token.id}
                  className="flex flex-wrap items-center gap-x-4 gap-y-1.5 px-3.5 py-2.5"
                >
                  <span className="min-w-0 flex-1 truncate text-sm font-medium text-ink">
                    {token.name}
                  </span>
                  <span className="text-xs whitespace-nowrap text-faint">
                    创建{' '}
                    <span className="font-mono text-muted">{formatTokenTime(token.created_at)}</span>
                  </span>
                  <span className="text-xs whitespace-nowrap text-faint">
                    最近使用{' '}
                    <span className="font-mono text-muted">
                      {formatTokenTime(token.last_used_at)}
                    </span>
                  </span>
                  <Button
                    size="sm"
                    variant="danger"
                    icon={<TrashIcon size={12} />}
                    loading={revokingId === token.id}
                    disabled={revokingId !== null}
                    onClick={() => void revoke(token)}
                    data-testid="token-revoke"
                  >
                    撤销
                  </Button>
                </div>
              ))}
            </div>
          )}
        </div>
      </Card>

      <Dialog
        open={createOpen}
        onClose={closeCreate}
        title="创建 Token"
        footer={
          createdToken ? (
            <>
              <Button
                variant="secondary"
                icon={<CopyIcon size={13} />}
                onClick={() => void copyToken()}
                data-testid="token-copy"
              >
                复制
              </Button>
              <Button variant="primary" onClick={closeCreate} data-testid="token-close">
                关闭
              </Button>
            </>
          ) : (
            <>
              <Button variant="ghost" onClick={closeCreate} disabled={create.isPending}>
                取消
              </Button>
              <Button
                variant="primary"
                loading={create.isPending}
                onClick={submitCreate}
                data-testid="token-create-submit"
              >
                创建
              </Button>
            </>
          )
        }
      >
        {createdToken ? (
          <code
            data-testid="token-plaintext"
            className="block max-h-40 w-full overflow-auto rounded-lg border border-line bg-canvas p-2.5 font-mono text-sm break-all text-ink select-all"
          >
            {createdToken.token}
          </code>
        ) : (
          <Field label="名称" htmlFor="token-name" error={tokenNameError}>
            <TextInput
              id="token-name"
              value={tokenName}
              onChange={(event) => {
                setTokenName(event.target.value)
                if (tokenNameError) setTokenNameError(null)
              }}
              disabled={create.isPending}
              onKeyDown={(event) => {
                if (event.key === 'Enter') {
                  event.preventDefault()
                  submitCreate()
                }
              }}
              autoComplete="off"
            />
          </Field>
        )}
      </Dialog>
    </>
  )
}

function SettingRow({
  label,
  help,
  children,
}: {
  label: string
  help?: ReactNode
  children: ReactNode
}) {
  return (
    <div className="flex flex-col gap-1.5 px-3.5 py-3 sm:flex-row sm:items-center sm:gap-4">
      <div className="min-w-0 sm:flex-1">
        <p className="text-sm font-medium text-ink">{label}</p>
        {help ? <p className="mt-0.5 text-xs text-faint">{help}</p> : null}
      </div>
      <div className="flex shrink-0 items-center justify-end">{children}</div>
    </div>
  )
}
