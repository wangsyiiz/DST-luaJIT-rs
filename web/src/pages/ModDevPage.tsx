import { useEffect, useState, type CSSProperties } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useEffects } from '../app/effects'
import { useIsDark } from '../app/useIsDark'
import {
  AlertIcon,
  CopyIcon,
  DevIcon,
  EditIcon,
  ExternalIcon,
  FolderIcon,
  PlusIcon,
  SettingsIcon,
} from '../components/icons'
import Stepper, { Step } from '../components/rb/Stepper/Stepper'
import { Badge } from '../components/ui/Badge'
import { Button } from '../components/ui/Button'
import { Card, CardHeader } from '../components/ui/Card'
import { Dialog } from '../components/ui/Dialog'
import { Field, Textarea, TextInput } from '../components/ui/Field'
import { PageHeader } from '../components/ui/PageHeader'
import { SegmentedTabs } from '../components/ui/SegmentedTabs'
import { EmptyState, ErrorState, LoadingBlock } from '../components/ui/State'
import { ToastOnChange } from '../components/ui/ToastOnChange'
import { toast } from '../components/ui/toast'
import { describeError } from '../lib/api/client'
import { api } from '../lib/api/endpoints'
import { writeClipboard } from '../lib/clipboard'
import type {
  DevProject,
  DevProjectCreateRequest,
  DevProjectGitConfigRequest,
  DevProjectGitConfigResponse,
  DevProjectType,
  DevProjectUpdateRequest,
  DevTemplate,
  GitGlobalConfigResponse,
} from '../lib/api/types'

function emptyForm() {
  return {
    name: '',
    description: '',
    author: '',
    version: '0.1.0',
    type: 'all_clients' as DevProjectType,
    prefabName: '',
    widgetName: '',
    charName: '',
  }
}

const TEMPLATE_NAME_ERROR = '必须匹配 [A-Za-z0-9_-]{1,64}'
const GIT_NAME_MAX_CHARS = 100
const GIT_EMAIL_MAX_CHARS = 200

function validateGitIdentity(raw: string, required: boolean, label: string, max: number): string | null {
  if (raw.includes('\0') || raw.includes('\n') || raw.includes('\r')) {
    return `${label} 不能包含 NUL 或换行`
  }
  const trimmed = raw.trim()
  if (required && !trimmed) return `${label} 不能为空`
  if ([...trimmed].length > max) return `${label} 长度不能超过 ${max} 个字符`
  return null
}

function validateGitName(raw: string, required: boolean): string | null {
  return validateGitIdentity(raw, required, 'user.name', GIT_NAME_MAX_CHARS)
}

function validateGitEmail(raw: string, required: boolean): string | null {
  return validateGitIdentity(raw, required, 'user.email', GIT_EMAIL_MAX_CHARS)
}

function defaultExtraName(kind: 'prefab' | 'ui' | 'character', folder: string): string {
  if (!folder) return ''
  if (kind === 'ui') return `${folder}_widget`
  return folder
}

function validTemplateName(value: string): boolean {
  return /^[A-Za-z0-9_-]{1,64}$/.test(value)
}

function editFormFrom(project: DevProject) {
  return {
    name: project.name,
    description: project.description,
    author: project.author,
    version: project.version,
    type: (project.all_clients_require_mod ? 'all_clients' : 'server_only') as DevProjectType,
    prefabName: '',
    widgetName: '',
    charName: '',
  }
}

export function ModDevPage() {
  const queryClient = useQueryClient()
  const dark = useIsDark()
  const effects = useEffects()
  const projectsQuery = useQuery({
    queryKey: ['dev-projects'],
    queryFn: ({ signal }) => api.devProjects(signal),
  })
  const templatesQuery = useQuery({
    queryKey: ['dev-templates'],
    queryFn: ({ signal }) => api.devTemplates(signal),
  })
  const projects = projectsQuery.data?.projects ?? []
  const createTemplates = (templatesQuery.data?.templates ?? []).filter((template) =>
    template.creatable !== undefined
      ? template.creatable
      : template.id !== 'component' && template.id !== 'widget',
  )
  const [open, setOpen] = useState(false)
  const [step, setStep] = useState<1 | 2 | 3>(1)
  const [selectedTemplateId, setSelectedTemplateId] = useState<string | null>(null)
  const [form, setForm] = useState(emptyForm)
  const [nameError, setNameError] = useState<string | null>(null)
  const [extraErrors, setExtraErrors] = useState<Record<string, string>>({})
  const [gitMode, setGitMode] = useState<'global' | 'custom'>('global')
  const [gitName, setGitName] = useState('')
  const [gitEmail, setGitEmail] = useState('')
  const [gitErrors, setGitErrors] = useState<{ name?: string; email?: string }>({})
  const [globalGit, setGlobalGit] = useState<GitGlobalConfigResponse | null>(null)
  const [globalGitError, setGlobalGitError] = useState<string | null>(null)
  const [globalGitReload, setGlobalGitReload] = useState(0)
  const [gitProject, setGitProject] = useState<DevProject | null>(null)
  const [editing, setEditing] = useState<DevProject | null>(null)
  const [editForm, setEditForm] = useState(emptyForm)
  const [editNameError, setEditNameError] = useState<string | null>(null)

  const selectedTemplate =
    createTemplates.find((template) => template.id === selectedTemplateId) ?? null

  function resetCreate() {
    setStep(1)
    setSelectedTemplateId(null)
    setForm(emptyForm())
    setNameError(null)
    setExtraErrors({})
    setGitMode('global')
    setGitName('')
    setGitEmail('')
    setGitErrors({})
    setGlobalGit(null)
    setGlobalGitError(null)
  }

  useEffect(() => {
    if (!open || step !== 3) return undefined
    let cancelled = false
    const controller = new AbortController()
    api
      .gitGlobalConfig(controller.signal)
      .then((data) => {
        if (!cancelled) setGlobalGit(data)
      })
      .catch((error) => {
        if (cancelled) return
        if (error instanceof DOMException && error.name === 'AbortError') return
        setGlobalGitError(describeError(error))
      })
    return () => {
      cancelled = true
      controller.abort()
    }
  }, [open, step, globalGitReload])

  const globalGitLoading = step === 3 && globalGit === null && globalGitError === null

  const create = useMutation({
    mutationFn: (body: DevProjectCreateRequest) => api.createDevProject(body),
    onSuccess: async (result) => {
      setOpen(false)
      resetCreate()
      toast.success(`已创建 ${result.folder}`)
      await queryClient.invalidateQueries({ queryKey: ['dev-projects'] })
    },
    onError: (error) => toast.error(describeError(error)),
  })

  const update = useMutation({
    mutationFn: ({ folder, body }: { folder: string; body: DevProjectUpdateRequest }) =>
      api.updateDevProject(folder, body),
    onSuccess: async (result) => {
      setEditing(null)
      setEditNameError(null)
      toast.success(`已更新 ${result.folder}`)
      await queryClient.invalidateQueries({ queryKey: ['dev-projects'] })
    },
    onError: (error) => toast.error(describeError(error)),
  })

  function openCreate() {
    resetCreate()
    setOpen(true)
  }

  function closeCreate() {
    if (!create.isPending) setOpen(false)
  }

  function selectTemplate(template: DevTemplate) {
    setSelectedTemplateId(template.id)
    setExtraErrors({})
    setForm((prev) => {
      const next = { ...prev }
      next.type = template.id === 'server' ? 'server_only' : 'all_clients'
      if (template.id === 'prefab') {
        next.prefabName = prev.prefabName || defaultExtraName('prefab', prev.name)
      }
      if (template.id === 'ui') {
        next.widgetName = prev.widgetName || defaultExtraName('ui', prev.name)
      }
      if (template.id === 'character') {
        next.charName = prev.charName || defaultExtraName('character', prev.name)
      }
      return next
    })
  }

  function updateName(value: string) {
    setForm((prev) => {
      const next = { ...prev, name: value }
      if (selectedTemplate?.id === 'prefab' && (!prev.prefabName || prev.prefabName === prev.name)) {
        next.prefabName = value
      }
      if (
        selectedTemplate?.id === 'ui' &&
        (!prev.widgetName || prev.widgetName === defaultExtraName('ui', prev.name))
      ) {
        next.widgetName = defaultExtraName('ui', value)
      }
      if (
        selectedTemplate?.id === 'character' &&
        (!prev.charName || prev.charName === prev.name)
      ) {
        next.charName = value
      }
      return next
    })
    if (nameError) setNameError(null)
  }

  function goNext() {
    if (!selectedTemplate) return
    setForm((prev) => {
      const next = { ...prev }
      if (selectedTemplate.id === 'prefab' && !next.prefabName) {
        next.prefabName = defaultExtraName('prefab', next.name)
      }
      if (selectedTemplate.id === 'ui' && !next.widgetName) {
        next.widgetName = defaultExtraName('ui', next.name)
      }
      if (selectedTemplate.id === 'character' && !next.charName) {
        next.charName = defaultExtraName('character', next.name)
      }
      return next
    })
    setStep(2)
  }

  function validateInfoStep(): boolean {
    if (!/^[A-Za-z0-9_-]{1,64}$/.test(form.name)) {
      setNameError('名称必须匹配 [A-Za-z0-9_-]{1,64}')
      return false
    }
    if (form.name.startsWith('workshop-')) {
      setNameError('名称不能以 workshop- 开头')
      return false
    }
    setNameError(null)
    const errors: Record<string, string> = {}
    if (selectedTemplate?.id === 'prefab' && !validTemplateName(form.prefabName)) {
      errors.prefabName = TEMPLATE_NAME_ERROR
    }
    if (selectedTemplate?.id === 'ui' && !validTemplateName(form.widgetName)) {
      errors.widgetName = TEMPLATE_NAME_ERROR
    }
    if (selectedTemplate?.id === 'character' && !validTemplateName(form.charName)) {
      errors.charName = TEMPLATE_NAME_ERROR
    }
    setExtraErrors(errors)
    return Object.keys(errors).length === 0
  }

  function goInfoNext() {
    if (!validateInfoStep()) return
    setGlobalGit(null)
    setGlobalGitError(null)
    setStep(3)
  }

  function submitCreate() {
    if (!validateInfoStep()) {
      setStep(2)
      return
    }
    if (gitMode === 'custom') {
      const nameError = validateGitName(gitName, true)
      const emailError = validateGitEmail(gitEmail, true)
      setGitErrors({
        name: nameError ?? undefined,
        email: emailError ?? undefined,
      })
      if (nameError || emailError) return
    } else {
      setGitErrors({})
    }
    const body: DevProjectCreateRequest = {
      folder: form.name,
      name: form.name,
      description: form.description,
      author: form.author,
      version: form.version,
      type: form.type,
      template: selectedTemplate?.id ?? 'blank',
    }
    if (selectedTemplate?.id === 'prefab') body.prefabName = form.prefabName
    if (selectedTemplate?.id === 'ui') body.widgetName = form.widgetName
    if (selectedTemplate?.id === 'character') body.charName = form.charName
    if (gitMode === 'custom') {
      body.gitName = gitName.trim()
      body.gitEmail = gitEmail.trim()
    }
    create.mutate(body)
  }

  function openEdit(project: DevProject) {
    setEditForm(editFormFrom(project))
    setEditNameError(null)
    setEditing(project)
  }

  function closeEdit() {
    if (!update.isPending) setEditing(null)
  }

  function submitEdit() {
    if (!editing) return
    if (!editForm.name.trim()) {
      setEditNameError('名称不能为空')
      return
    }
    setEditNameError(null)
    const body: DevProjectUpdateRequest = {
      name: editForm.name,
      description: editForm.description,
      author: editForm.author,
      version: editForm.version,
      type: editForm.type,
    }
    update.mutate({ folder: editing.folder, body })
  }

  return (
    <div className="flex h-full flex-col">
      <PageHeader
        title="模组开发"
        actions={
          <>
            <a
              href="steam://openurl/https://store.steampowered.com/app/245850/"
              data-testid="dev-official-tools-link"
              className="inline-flex h-8 shrink-0 items-center justify-center gap-2 rounded-lg border border-[color:var(--action-control-border)] bg-[var(--action-control-bg)] px-3 text-sm font-medium whitespace-nowrap text-ink transition-colors hover:bg-[var(--action-control-hover)]"
            >
              <ExternalIcon size={14} />
              官方模组工具
            </a>
            <Button
              variant="primary"
              icon={<PlusIcon size={14} />}
              onClick={openCreate}
            >
              创建模组
            </Button>
          </>
        }
      />
      <div className="scroll-slim min-h-0 flex-1 overflow-y-auto p-4">
        <ToastOnChange
          message={projectsQuery.error ? describeError(projectsQuery.error) : null}
          onceKey="dev-projects"
        />
        {projectsQuery.isLoading ? (
          <LoadingBlock />
        ) : projectsQuery.error && !projectsQuery.data ? (
          <ErrorState
            message={describeError(projectsQuery.error)}
            onRetry={() => void projectsQuery.refetch()}
          />
        ) : (
          <div
            data-testid="dev-projects-grid"
            className="grid grid-cols-1 gap-3 min-[600px]:grid-cols-2 min-[900px]:grid-cols-3 min-[1200px]:grid-cols-4"
          >
            {projects.length === 0 ? (
              <div className="col-span-full flex flex-col items-center gap-3">
                <EmptyState
                  className="w-full"
                  icon={<DevIcon size={40} />}
                  title="还没有模组工程"
                />
                <Button
                  variant="primary"
                  icon={<PlusIcon size={14} />}
                  onClick={openCreate}
                >
                  创建模组
                </Button>
              </div>
            ) : (
              projects.map((project, index) => (
                <ProjectCard
                  key={project.folder}
                  project={project}
                  index={index}
                  onEdit={openEdit}
                  onGit={setGitProject}
                />
              ))
            )}
          </div>
        )}
      </div>

      <Dialog
        open={open}
        onClose={closeCreate}
        title="创建模组"
        size="wide"
        footer={
          step === 1 ? (
            <>
              <Button variant="ghost" onClick={closeCreate} disabled={create.isPending}>
                取消
              </Button>
              <Button
                variant="primary"
                disabled={!selectedTemplate}
                onClick={goNext}
                data-testid="dev-create-next"
              >
                下一步
              </Button>
            </>
          ) : step === 2 ? (
            <>
              <Button
                variant="ghost"
                onClick={() => setStep(1)}
                disabled={create.isPending}
                data-testid="dev-create-back"
              >
                上一步
              </Button>
              <Button
                variant="primary"
                onClick={goInfoNext}
                disabled={create.isPending}
                data-testid="dev-create-next"
              >
                下一步
              </Button>
            </>
          ) : (
            <>
              <Button
                variant="ghost"
                onClick={() => setStep(2)}
                disabled={create.isPending}
                data-testid="dev-create-back"
              >
                上一步
              </Button>
              <Button
                variant="primary"
                loading={create.isPending}
                onClick={submitCreate}
                data-testid="dev-create-submit"
              >
                创建
              </Button>
            </>
          )
        }
      >
        <div data-testid="dev-create-stepper" data-step={step}>
          <Stepper
            step={step}
            onStepChange={(next) => setStep(next >= 3 ? 3 : next === 2 ? 2 : 1)}
            indicator="numbers"
            orientation="horizontal"
            transition={effects.motionEnabled ? 'slide' : 'none'}
            linear
            disableStepIndicators
            showFooter={false}
            frame={false}
            radius={12}
            width="100%"
            theme={dark ? 'dark' : 'light'}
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
          >
            <Step title="选择模板">
              {templatesQuery.isLoading ? (
                <LoadingBlock />
              ) : templatesQuery.error && !templatesQuery.data ? (
                <ErrorState
                  message={describeError(templatesQuery.error)}
                  onRetry={() => void templatesQuery.refetch()}
                />
              ) : (
                <div
                  data-testid="dev-template-grid"
                  role="radiogroup"
                  aria-label="模板"
                  className="grid grid-cols-1 gap-2.5 sm:grid-cols-2 min-[900px]:grid-cols-3"
                >
                  {createTemplates.map((template) => (
                    <TemplateCard
                      key={template.id}
                      template={template}
                      selected={template.id === selectedTemplateId}
                      onSelect={() => selectTemplate(template)}
                    />
                  ))}
                </div>
              )}
            </Step>
            <Step title="模组信息">
              <div className="grid gap-3">
                <Field
                  label="名称"
                  htmlFor="dev-name"
                  hint="[A-Za-z0-9_-]{1,64}"
                  error={nameError}
                >
                  <TextInput
                    id="dev-name"
                    value={form.name}
                    onChange={(event) => updateName(event.target.value)}
                  />
                </Field>
                {selectedTemplate?.id === 'prefab' ? (
                  <Field
                    label="Prefab 名称"
                    htmlFor="dev-prefab-name"
                    error={extraErrors.prefabName}
                  >
                    <TextInput
                      id="dev-prefab-name"
                      value={form.prefabName}
                      onChange={(event) => {
                        setForm((prev) => ({ ...prev, prefabName: event.target.value }))
                        if (extraErrors.prefabName) setExtraErrors({})
                      }}
                    />
                  </Field>
                ) : null}
                {selectedTemplate?.id === 'ui' ? (
                  <Field
                    label="Widget 名称"
                    htmlFor="dev-widget-name"
                    error={extraErrors.widgetName}
                  >
                    <TextInput
                      id="dev-widget-name"
                      value={form.widgetName}
                      onChange={(event) => {
                        setForm((prev) => ({ ...prev, widgetName: event.target.value }))
                        if (extraErrors.widgetName) setExtraErrors({})
                      }}
                    />
                  </Field>
                ) : null}
                {selectedTemplate?.id === 'character' ? (
                  <Field
                    label="角色名"
                    htmlFor="dev-char-name"
                    error={extraErrors.charName}
                  >
                    <TextInput
                      id="dev-char-name"
                      value={form.charName}
                      onChange={(event) => {
                        setForm((prev) => ({ ...prev, charName: event.target.value }))
                        if (extraErrors.charName) setExtraErrors({})
                      }}
                    />
                  </Field>
                ) : null}
                <Field label="描述" htmlFor="dev-description">
                  <Textarea
                    id="dev-description"
                    className="min-h-[72px]"
                    value={form.description}
                    onChange={(event) =>
                      setForm((prev) => ({ ...prev, description: event.target.value }))
                    }
                  />
                </Field>
                <Field label="作者" htmlFor="dev-author">
                  <TextInput
                    id="dev-author"
                    value={form.author}
                    onChange={(event) =>
                      setForm((prev) => ({ ...prev, author: event.target.value }))
                    }
                  />
                </Field>
                <Field label="版本" htmlFor="dev-version">
                  <TextInput
                    id="dev-version"
                    value={form.version}
                    onChange={(event) =>
                      setForm((prev) => ({ ...prev, version: event.target.value }))
                    }
                  />
                </Field>
                <Field label="类型">
                  <SegmentedTabs
                    ariaLabel="类型"
                    items={[
                      { value: 'all_clients', label: '所有客户端必需' },
                      { value: 'server_only', label: '仅服务端' },
                    ]}
                    value={form.type}
                    onChange={(next) =>
                      setForm((prev) => ({ ...prev, type: next as DevProjectType }))
                    }
                  />
                </Field>
                <Field label="api_version" readonly htmlFor="dev-api-version">
                  <TextInput id="dev-api-version" value="10" readOnly />
                </Field>
              </div>
            </Step>
            <Step title="Git 配置">
              <div className="grid gap-3">
                <Field label="模式">
                  <SegmentedTabs
                    ariaLabel="Git 配置模式"
                    items={[
                      { value: 'global', label: '使用全局配置' },
                      { value: 'custom', label: '自定义' },
                    ]}
                    value={gitMode}
                    onChange={(next) => {
                      setGitMode(next as 'global' | 'custom')
                      setGitErrors({})
                    }}
                    disabled={create.isPending}
                  />
                </Field>
                {gitMode === 'global' ? (
                  globalGitLoading ? (
                    <LoadingBlock label="读取 Git 全局配置…" />
                  ) : globalGitError ? (
                    <ErrorState
                      message={globalGitError}
                      onRetry={() => {
                        setGlobalGitError(null)
                        setGlobalGitReload((count) => count + 1)
                      }}
                    />
                  ) : (
                    <div className="grid gap-3 sm:grid-cols-2" data-testid="dev-wizard-global-git">
                      <Field label="user.name" readonly htmlFor="dev-wizard-global-name">
                        <TextInput
                          id="dev-wizard-global-name"
                          value={globalGit?.name || '—'}
                          readOnly
                        />
                      </Field>
                      <Field label="user.email" readonly htmlFor="dev-wizard-global-email">
                        <TextInput
                          id="dev-wizard-global-email"
                          value={globalGit?.email || '—'}
                          readOnly
                        />
                      </Field>
                    </div>
                  )
                ) : (
                  <div className="grid gap-3 sm:grid-cols-2">
                    <Field label="user.name" htmlFor="dev-wizard-git-name" error={gitErrors.name}>
                      <TextInput
                        id="dev-wizard-git-name"
                        value={gitName}
                        onChange={(event) => {
                          setGitName(event.target.value)
                          if (gitErrors.name) setGitErrors((prev) => ({ ...prev, name: undefined }))
                        }}
                        disabled={create.isPending}
                      />
                    </Field>
                    <Field label="user.email" htmlFor="dev-wizard-git-email" error={gitErrors.email}>
                      <TextInput
                        id="dev-wizard-git-email"
                        value={gitEmail}
                        onChange={(event) => {
                          setGitEmail(event.target.value)
                          if (gitErrors.email) {
                            setGitErrors((prev) => ({ ...prev, email: undefined }))
                          }
                        }}
                        disabled={create.isPending}
                      />
                    </Field>
                  </div>
                )}
              </div>
            </Step>
          </Stepper>
        </div>
      </Dialog>

      {gitProject ? (
        <ProjectGitDialog
          key={gitProject.folder}
          project={gitProject}
          onClose={() => setGitProject(null)}
          onSaved={async () => {
            await queryClient.invalidateQueries({ queryKey: ['dev-projects'] })
          }}
        />
      ) : null}

      <Dialog
        open={editing !== null}
        onClose={closeEdit}
        title="编辑模组信息"
        size="wide"
        footer={
          <>
            <Button variant="ghost" onClick={closeEdit} disabled={update.isPending}>
              取消
            </Button>
            <Button variant="primary" loading={update.isPending} onClick={submitEdit}>
              保存
            </Button>
          </>
        }
      >
        <div className="grid gap-3">
          <Field label="名称" htmlFor="dev-edit-name" error={editNameError}>
            <TextInput
              id="dev-edit-name"
              value={editForm.name}
              onChange={(event) => {
                setEditForm((prev) => ({ ...prev, name: event.target.value }))
                if (editNameError) setEditNameError(null)
              }}
            />
          </Field>
          <Field label="描述" htmlFor="dev-edit-description">
            <Textarea
              id="dev-edit-description"
              className="min-h-[72px]"
              value={editForm.description}
              onChange={(event) =>
                setEditForm((prev) => ({ ...prev, description: event.target.value }))
              }
            />
          </Field>
          <Field label="作者" htmlFor="dev-edit-author">
            <TextInput
              id="dev-edit-author"
              value={editForm.author}
              onChange={(event) =>
                setEditForm((prev) => ({ ...prev, author: event.target.value }))
              }
            />
          </Field>
          <Field label="版本" htmlFor="dev-edit-version">
            <TextInput
              id="dev-edit-version"
              value={editForm.version}
              onChange={(event) =>
                setEditForm((prev) => ({ ...prev, version: event.target.value }))
              }
            />
          </Field>
          <Field label="类型">
            <SegmentedTabs
              ariaLabel="类型"
              items={[
                { value: 'all_clients', label: '所有客户端必需' },
                { value: 'server_only', label: '仅服务端' },
              ]}
              value={editForm.type}
              onChange={(next) =>
                setEditForm((prev) => ({ ...prev, type: next as DevProjectType }))
              }
            />
          </Field>
          <Field label="folder" readonly htmlFor="dev-edit-folder">
            <TextInput
              id="dev-edit-folder"
              value={editing?.folder ?? ''}
              readOnly
              className="font-mono"
            />
          </Field>
        </div>
      </Dialog>
    </div>
  )
}

function ProjectGitDialog({
  project,
  onClose,
  onSaved,
}: {
  project: DevProject
  onClose: () => void
  onSaved: () => Promise<void>
}) {
  const [config, setConfig] = useState<DevProjectGitConfigResponse | null>(null)
  const [loadError, setLoadError] = useState<string | null>(null)
  const [reload, setReload] = useState(0)
  const [mode, setMode] = useState<'global' | 'custom'>('global')
  const [name, setName] = useState('')
  const [email, setEmail] = useState('')
  const [errors, setErrors] = useState<{ name?: string; email?: string }>({})
  const save = useMutation({
    mutationFn: (body: DevProjectGitConfigRequest) =>
      api.putDevProjectGitConfig(project.folder, body),
    onSuccess: () => {
      toast.success('Git 设置已保存')
      void onSaved()
      onClose()
    },
    onError: (error) => toast.error(describeError(error)),
  })

  useEffect(() => {
    let cancelled = false
    const controller = new AbortController()
    api
      .devProjectGitConfig(project.folder, controller.signal)
      .then((data) => {
        if (cancelled) return
        setConfig(data)
        setMode(!data.local.name && !data.local.email ? 'global' : 'custom')
        setName(data.local.name)
        setEmail(data.local.email)
        setErrors({})
      })
      .catch((error) => {
        if (cancelled) return
        if (error instanceof DOMException && error.name === 'AbortError') return
        setLoadError(describeError(error))
      })
    return () => {
      cancelled = true
      controller.abort()
    }
  }, [project.folder, reload])

  const loading = config === null && loadError === null

  function handleClose() {
    if (!save.isPending) onClose()
  }

  function submit() {
    if (!config) return
    if (mode === 'global') {
      setErrors({})
      save.mutate({ useGlobal: true })
      return
    }
    const nameError = validateGitName(name, false)
    const emailError = validateGitEmail(email, false)
    setErrors({
      name: nameError ?? undefined,
      email: emailError ?? undefined,
    })
    if (nameError || emailError) return
    const trimmedName = name.trim()
    const trimmedEmail = email.trim()
    save.mutate({
      name: trimmedName === '' ? null : trimmedName,
      email: trimmedEmail === '' ? null : trimmedEmail,
    })
  }

  return (
    <Dialog
      open
      onClose={handleClose}
      title="Git 设置"
      footer={
        <>
          <Button variant="ghost" onClick={handleClose} disabled={save.isPending}>
            取消
          </Button>
          <Button
            variant="primary"
            loading={save.isPending}
            disabled={loading || !config || save.isPending}
            onClick={submit}
            data-testid="dev-git-save"
          >
            保存
          </Button>
        </>
      }
    >
      <div
        data-testid="dev-git-dialog"
        className="grid w-full min-w-[min(28rem,calc(100vw-4rem))] max-w-full gap-3"
      >
        {loading ? (
          <LoadingBlock label="读取 Git 配置…" />
        ) : loadError ? (
          <ErrorState
            message={loadError}
            onRetry={() => {
              setLoadError(null)
              setReload((count) => count + 1)
            }}
          />
        ) : config ? (
          <>
            <div className="grid gap-2 rounded-lg border border-line p-3 text-sm sm:grid-cols-2">
              <div className="grid gap-1" data-testid="dev-git-global">
                <span className="text-xs text-faint">全局</span>
                <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-2 gap-y-0.5">
                  <dt className="text-faint">name</dt>
                  <dd className="truncate font-mono text-ink" title={config.global.name}>
                    {config.global.name || '—'}
                  </dd>
                  <dt className="text-faint">email</dt>
                  <dd className="truncate font-mono text-muted" title={config.global.email}>
                    {config.global.email || '—'}
                  </dd>
                </dl>
              </div>
              <div className="grid gap-1" data-testid="dev-git-effective">
                <span className="text-xs text-faint">生效</span>
                <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-2 gap-y-0.5">
                  <dt className="text-faint">name</dt>
                  <dd className="truncate font-mono text-ink" title={config.effective.name}>
                    {config.effective.name || '—'}
                  </dd>
                  <dt className="text-faint">email</dt>
                  <dd className="truncate font-mono text-muted" title={config.effective.email}>
                    {config.effective.email || '—'}
                  </dd>
                </dl>
              </div>
            </div>
            <Field label="模式">
              <SegmentedTabs
                ariaLabel="Git 配置模式"
                items={[
                  { value: 'global', label: '使用全局配置' },
                  { value: 'custom', label: '自定义' },
                ]}
                value={mode}
                onChange={(next) => {
                  setMode(next as 'global' | 'custom')
                  setErrors({})
                }}
                disabled={save.isPending}
              />
            </Field>
            {mode === 'custom' ? (
              <div className="grid gap-3">
                <Field label="user.name" htmlFor="dev-project-git-name" error={errors.name}>
                  <TextInput
                    id="dev-project-git-name"
                    value={name}
                    onChange={(event) => {
                      setName(event.target.value)
                      if (errors.name) setErrors((prev) => ({ ...prev, name: undefined }))
                    }}
                    disabled={save.isPending}
                  />
                </Field>
                <Field label="user.email" htmlFor="dev-project-git-email" error={errors.email}>
                  <TextInput
                    id="dev-project-git-email"
                    value={email}
                    onChange={(event) => {
                      setEmail(event.target.value)
                      if (errors.email) setErrors((prev) => ({ ...prev, email: undefined }))
                    }}
                    disabled={save.isPending}
                  />
                </Field>
              </div>
            ) : null}
          </>
        ) : null}
      </div>
    </Dialog>
  )
}

function TemplateCard({
  template,
  selected,
  onSelect,
}: {
  template: DevTemplate
  selected: boolean
  onSelect: () => void
}) {
  return (
    <button
      type="button"
      role="radio"
      aria-checked={selected}
      data-testid="dev-template-card"
      data-template-id={template.id}
      data-selected={selected ? 'true' : 'false'}
      onClick={onSelect}
      className={
        'flex min-h-[92px] w-full flex-col gap-2 rounded-lg border p-3 text-left transition-colors ' +
        (selected
          ? 'border-accent bg-hover/45'
          : 'border-line bg-transparent hover:border-line-strong hover:bg-hover/25')
      }
    >
      <span className="text-sm font-semibold text-ink">{template.title}</span>
      <span className="flex flex-col gap-0.5 font-mono text-xs text-faint">
        {template.files.map((file) => (
          <span key={file} className="truncate">
            {file}
          </span>
        ))}
      </span>
    </button>
  )
}

function ProjectCard({
  project,
  index,
  onEdit,
  onGit,
}: {
  project: DevProject
  index: number
  onEdit: (project: DevProject) => void
  onGit: (project: DevProject) => void
}) {
  const typeLabel = project.all_clients_require_mod ? '所有客户端必需' : '仅服务端'
  const errors = project.errors.join('；')
  const href = `#/dev/project/${encodeURIComponent(project.folder)}`
  const gitUrl = new URL(
    '/git/' + encodeURIComponent(project.folder),
    window.location.origin,
  ).toString()

  async function copyGitUrl() {
    try {
      await writeClipboard(gitUrl)
      toast.success('已复制 Git 地址')
    } catch {
      toast.error('复制失败')
    }
  }

  return (
    <Card enterIndex={index} className="h-full overflow-hidden">
      <a
        href={href}
        target="_blank"
        rel="opener"
        aria-label={`打开 ${project.name || project.folder}`}
        className="flex h-full min-w-0 flex-col"
      >
        <CardHeader
          title={
            <span className="flex min-w-0 items-center gap-2">
              <FolderIcon size={15} className="shrink-0 text-faint" />
              <span className="min-w-0 truncate">{project.name || project.folder}</span>
            </span>
          }
          subtitle={<span className="font-mono">{project.folder}</span>}
          aside={
            <div className="flex items-center gap-1.5">
              {project.valid ? null : <Badge tone="danger">无效</Badge>}
              <Badge tone={project.all_clients_require_mod ? 'info' : 'neutral'}>
                {typeLabel}
              </Badge>
            </div>
          }
        />
        <div className="grid min-w-0 flex-1 grid-cols-1 gap-2 p-3.5 pb-12 text-sm">
          <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-xs text-faint">
            <span className="inline-flex items-center gap-1">
              版本
              <span className="font-mono text-ink">{project.version || '—'}</span>
            </span>
            <span className="inline-flex max-w-full min-w-0 items-center gap-1">
              作者
              <span className="truncate text-ink">{project.author || '—'}</span>
            </span>
          </div>
          <p className="break-words whitespace-pre-wrap text-sm text-muted">
            {project.description || '—'}
          </p>
          <div className="flex min-w-0 items-center gap-1.5 text-xs">
            <span className="shrink-0 text-faint">Git</span>
            <span className="min-w-0 flex-1 truncate font-mono text-muted" title={gitUrl}>
              {gitUrl}
            </span>
            <button
              type="button"
              aria-label="复制 Git 地址"
              title="复制 Git 地址"
              data-testid="dev-project-copy-git"
              className="inline-flex size-6 shrink-0 items-center justify-center rounded-md text-muted hover:bg-[var(--action-control-hover)] hover:text-ink"
              onClick={(event) => {
                event.preventDefault()
                event.stopPropagation()
                void copyGitUrl()
              }}
            >
              <CopyIcon size={13} />
            </button>
          </div>
          {project.valid ? null : (
            <p
              className="flex items-start gap-1.5 text-sm text-danger-text"
              title={errors}
              role="alert"
            >
              <AlertIcon size={13} className="mt-0.5 shrink-0" />
              <span className="break-words">{errors || 'modinfo 无效'}</span>
            </p>
          )}
        </div>
      </a>
      <div className="absolute right-3 bottom-2.5 z-[2] flex items-center gap-1">
        <Button
          variant="ghost"
          size="sm"
          icon={<SettingsIcon size={13} />}
          aria-label="Git 设置"
          title="Git 设置"
          onClick={(event) => {
            event.preventDefault()
            event.stopPropagation()
            onGit(project)
          }}
          data-testid="dev-project-git"
        >
          Git 设置
        </Button>
        <Button
          variant="ghost"
          size="sm"
          icon={<EditIcon size={13} />}
          onClick={(event) => {
            event.preventDefault()
            event.stopPropagation()
            onEdit(project)
          }}
          data-testid="dev-project-edit"
        >
          编辑
        </Button>
      </div>
    </Card>
  )
}
