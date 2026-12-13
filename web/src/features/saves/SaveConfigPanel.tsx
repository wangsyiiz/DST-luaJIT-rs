import { useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { api } from '../../lib/api/endpoints'
import type { WriteResponse } from '../../lib/api/types'
import { describeError } from '../../lib/api/client'
import {
  DangerConfirmDialog,
  SchemaForm,
  WriteResultPanel,
} from '../../components/schema/SchemaForm'
import { useSchemaDraft } from '../../lib/useSchemaDraft'
import { Badge } from '../../components/ui/Badge'
import { Button } from '../../components/ui/Button'
import { CardHeader } from '../../components/ui/Card'
import { EmptyState, ErrorState, LoadingBlock } from '../../components/ui/State'
import { ToastOnChange } from '../../components/ui/ToastOnChange'
import { toast } from '../../components/ui/toast'
import { ArchiveIcon } from '../../components/icons'

export function SaveConfigPanel({
  cluster,
  shard,
}: {
  cluster: string
  shard: string | null
}) {
  const queryClient = useQueryClient()
  const schema = useQuery({
    queryKey: ['save-schema', cluster, shard],
    queryFn: ({ signal }) => api.saveSchema(cluster, shard, signal),
  })
  const values = useQuery({
    queryKey: ['save-values', cluster, shard],
    queryFn: ({ signal }) => api.saveValues(cluster, shard, signal),
  })

  const fields = schema.data?.fields ?? []
  const draft = useSchemaDraft(fields, values.data?.values ?? {})
  const [result, setResult] = useState<WriteResponse | null>(null)
  const [saveError, setSaveError] = useState<string | null>(null)
  const [confirmOpen, setConfirmOpen] = useState(false)

  const save = useMutation({
    mutationFn: (input: { confirm: boolean }) =>
      api.putSaveValues(cluster, shard, draft.valuesForSubmit, input.confirm),
  })

  async function submit(confirm: boolean) {
    if (Object.keys(draft.errors).length > 0 || draft.changes.length === 0) return
    setSaveError(null)
    try {
      const response = await save.mutateAsync({ confirm })
      setResult(response)
      setConfirmOpen(false)
      draft.reset()
      toast.success(
        `已写入 ${(response.written ?? []).length} 项${response.restart_required ? '，需要重启' : ''}`,
      )
      await queryClient.invalidateQueries({ queryKey: ['save-values', cluster, shard] })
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
    void submit(false)
  }

  const file = schema.data?.file ?? (shard === null ? 'cluster.ini' : 'server.ini')

  return (
    <div className="flex min-h-0 flex-col">
      <CardHeader
        title={
          <span className="inline-flex items-center gap-2">
            <ArchiveIcon size={14} className="text-faint" />
            {shard === null ? '集群配置 · cluster.ini' : `${shard} · server.ini`}
          </span>
        }
        subtitle={
          schema.data?.path ? (
            <span className="font-mono text-xs">{schema.data.path}</span>
          ) : (
            file
          )
        }
        aside={
          <>
            {draft.changes.length > 0 ? (
              <Badge tone="warn">{draft.changes.length} 项待保存</Badge>
            ) : (
              <Badge tone="neutral">无改动</Badge>
            )}
            <Button
              size="sm"
              variant="primary"
              loading={save.isPending}
              disabled={draft.changes.length === 0 || Object.keys(draft.errors).length > 0}
              onClick={requestSave}
            >
              保存
            </Button>
          </>
        }
      />

      <div className="scroll-slim min-h-0 flex-1 overflow-y-auto p-3.5">
        {schema.error ? (
          <ErrorState
            message={describeError(schema.error)}
            onRetry={() => void schema.refetch()}
          />
        ) : values.error ? (
          <ErrorState
            message={describeError(values.error)}
            onRetry={() => void values.refetch()}
          />
        ) : schema.isPending || values.isPending ? (
          <LoadingBlock label="读取 schema 与当前值…" />
        ) : fields.length === 0 ? (
          <EmptyState
            icon={<ArchiveIcon size={36} />}
            title="没有可编辑字段"
            description="后端返回的 schema.fields 为空。"
          />
        ) : (
          <div className="flex flex-col gap-3">
            <ToastOnChange message={saveError} />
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
                只提交改动过的键；保存后需重启生效；readonly 不会进入请求，danger 字段需要二次确认。
              </p>
              <Button
                variant="primary"
                loading={save.isPending}
                disabled={draft.changes.length === 0 || Object.keys(draft.errors).length > 0}
                onClick={requestSave}
              >
                保存 {draft.changes.length > 0 ? `(${draft.changes.length})` : ''}
              </Button>
            </div>
          </div>
        )}
      </div>

      <DangerConfirmDialog
        open={confirmOpen}
        fields={draft.dangerFields}
        current={draft.current}
        valuesForSubmit={draft.valuesForSubmit}
        pending={save.isPending}
        onClose={() => setConfirmOpen(false)}
        onConfirm={() => void submit(true)}
      />
    </div>
  )
}
