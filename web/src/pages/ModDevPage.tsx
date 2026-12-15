import { useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { AlertIcon, DevIcon, EditIcon, FolderIcon, PlusIcon } from '../components/icons'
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
import type {
  DevProject,
  DevProjectCreateRequest,
  DevProjectType,
  DevProjectUpdateRequest,
} from '../lib/api/types'

function emptyForm() {
  return {
    name: '',
    description: '',
    author: '',
    version: '0.1.0',
    type: 'all_clients' as DevProjectType,
  }
}

function editFormFrom(project: DevProject) {
  return {
    name: project.name,
    description: project.description,
    author: project.author,
    version: project.version,
    type: (project.all_clients_require_mod ? 'all_clients' : 'server_only') as DevProjectType,
  }
}

export function ModDevPage() {
  const queryClient = useQueryClient()
  const projectsQuery = useQuery({
    queryKey: ['dev-projects'],
    queryFn: ({ signal }) => api.devProjects(signal),
  })
  const projects = projectsQuery.data?.projects ?? []
  const [open, setOpen] = useState(false)
  const [form, setForm] = useState(emptyForm)
  const [nameError, setNameError] = useState<string | null>(null)
  const [editing, setEditing] = useState<DevProject | null>(null)
  const [editForm, setEditForm] = useState(emptyForm)
  const [editNameError, setEditNameError] = useState<string | null>(null)

  const create = useMutation({
    mutationFn: (body: DevProjectCreateRequest) => api.createDevProject(body),
    onSuccess: async (result) => {
      setOpen(false)
      setForm(emptyForm())
      setNameError(null)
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
    setForm(emptyForm())
    setNameError(null)
    setOpen(true)
  }

  function closeCreate() {
    if (!create.isPending) setOpen(false)
  }

  function submitCreate() {
    if (!/^[A-Za-z0-9_-]{1,64}$/.test(form.name)) {
      setNameError('名称必须匹配 [A-Za-z0-9_-]{1,64}')
      return
    }
    if (form.name.startsWith('workshop-')) {
      setNameError('名称不能以 workshop- 开头')
      return
    }
    setNameError(null)
    const body: DevProjectCreateRequest = {
      folder: form.name,
      name: form.name,
      description: form.description,
      author: form.author,
      version: form.version,
      type: form.type,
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
          <Button
            variant="primary"
            icon={<PlusIcon size={14} />}
            onClick={openCreate}
          >
            创建模组
          </Button>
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
          <>
            <Button variant="ghost" onClick={closeCreate} disabled={create.isPending}>
              取消
            </Button>
            <Button variant="primary" loading={create.isPending} onClick={submitCreate}>
              创建
            </Button>
          </>
        }
      >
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
              onChange={(event) => {
                setForm((prev) => ({ ...prev, name: event.target.value }))
                if (nameError) setNameError(null)
              }}
            />
          </Field>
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
              onChange={(event) => setForm((prev) => ({ ...prev, author: event.target.value }))}
            />
          </Field>
          <Field label="版本" htmlFor="dev-version">
            <TextInput
              id="dev-version"
              value={form.version}
              onChange={(event) => setForm((prev) => ({ ...prev, version: event.target.value }))}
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
      </Dialog>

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

function ProjectCard({
  project,
  index,
  onEdit,
}: {
  project: DevProject
  index: number
  onEdit: (project: DevProject) => void
}) {
  const typeLabel = project.all_clients_require_mod ? '所有客户端必需' : '仅服务端'
  const errors = project.errors.join('；')
  const href = `#/dev/project/${encodeURIComponent(project.folder)}`

  return (
    <Card enterIndex={index} className="h-full overflow-hidden">
      <a
        href={href}
        target="_blank"
        rel="noopener noreferrer"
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
      <div className="absolute right-3 bottom-2.5 z-[2]">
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
