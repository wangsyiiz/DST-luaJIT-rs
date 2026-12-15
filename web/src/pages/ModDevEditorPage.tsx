import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Link, useParams } from 'react-router-dom'
import { basicSetup } from 'codemirror'
import { EditorView } from '@codemirror/view'
import { HighlightStyle, syntaxHighlighting } from '@codemirror/language'
import { tags } from '@lezer/highlight'
import { lua } from '@codincod/codemirror-lang-lua'
import { useIsDark } from '../app/useIsDark'
import { ArrowLeftIcon, FolderIcon, SearchIcon, XIcon } from '../components/icons'
import { Topbar } from '../components/Topbar'
import { Button } from '../components/ui/Button'
import { TextInput } from '../components/ui/Field'
import { EmptyState, ErrorState, LoadingBlock, SkeletonRows } from '../components/ui/State'
import { toast } from '../components/ui/toast'
import { describeError } from '../lib/api/client'
import { api } from '../lib/api/endpoints'
import type { DevFileEntry, DevFileResponse } from '../lib/api/types'
import { cn } from '../lib/format'

const luaHighlightStyle = HighlightStyle.define([
  { tag: tags.comment, color: 'var(--text-faint)', fontStyle: 'italic' },
  { tag: tags.keyword, color: 'var(--info-text)' },
  { tag: [tags.bool, tags.null, tags.atom], color: 'var(--warn-text)' },
  { tag: [tags.number, tags.integer, tags.float], color: 'var(--success-text)' },
  { tag: [tags.string, tags.character], color: 'var(--success-text)' },
  { tag: [tags.escape, tags.regexp], color: 'var(--warn-text)' },
  { tag: tags.operator, color: 'var(--text-muted)' },
  { tag: [tags.variableName, tags.propertyName], color: 'var(--text)' },
  { tag: tags.definition(tags.variableName), color: 'var(--accent)' },
  { tag: tags.function(tags.variableName), color: 'var(--accent)' },
  { tag: tags.invalid, color: 'var(--danger-text)' },
])

function editorTheme(dark: boolean) {
  return EditorView.theme(
    {
      '&': {
        height: '100%',
        color: 'var(--text)',
        backgroundColor: 'var(--surface)',
      },
      '.cm-scroller': {
        fontFamily: 'var(--font-mono)',
        fontSize: '12px',
        lineHeight: '1.55',
        color: 'var(--text)',
        backgroundColor: 'var(--surface)',
      },
      '.cm-content': {
        caretColor: 'var(--text)',
        padding: '8px 0',
      },
      '.cm-gutters': {
        backgroundColor: 'var(--surface)',
        color: 'var(--text-faint)',
        borderRight: '1px solid var(--border)',
      },
      '.cm-lineNumbers .cm-gutterElement': {
        padding: '0 8px 0 12px',
      },
      '.cm-activeLine': {
        backgroundColor: 'color-mix(in srgb, var(--hover) 45%, transparent)',
      },
      '.cm-activeLineGutter': {
        backgroundColor: 'color-mix(in srgb, var(--hover) 55%, transparent)',
        color: 'var(--text-muted)',
      },
      '&.cm-focused': {
        outline: 'none',
      },
      '&.cm-focused .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection': {
        backgroundColor: 'color-mix(in srgb, var(--accent) 28%, transparent)',
      },
      '.cm-cursor, .cm-dropCursor': {
        borderLeftColor: 'var(--text)',
      },
      '.cm-panels': {
        backgroundColor: 'var(--surface)',
        color: 'var(--text)',
        borderColor: 'var(--border)',
      },
      '.cm-tooltip': {
        backgroundColor: 'var(--surface)',
        color: 'var(--text)',
        border: '1px solid var(--border)',
      },
      '.cm-foldPlaceholder': {
        backgroundColor: 'var(--hover)',
        border: '1px solid var(--border)',
        color: 'var(--text-muted)',
      },
    },
    { dark },
  )
}

function baseName(path: string): string {
  const index = path.lastIndexOf('/')
  return index >= 0 ? path.slice(index + 1) : path
}

export function ModDevEditorPage() {
  const { folder: rawFolder = '' } = useParams()
  return <ModDevEditor key={rawFolder} folder={rawFolder} />
}

function ModDevEditor({ folder }: { folder: string }) {
  const dark = useIsDark()
  const queryClient = useQueryClient()
  const filesQuery = useQuery({
    queryKey: ['dev-files', folder],
    queryFn: ({ signal }) => api.devFiles(folder, signal),
  })
  const files = useMemo(() => filesQuery.data?.files ?? [], [filesQuery.data])
  const defaultPath = useMemo(() => {
    const first =
      files.find((entry) => entry.type === 'file' && entry.path === 'modinfo.lua') ??
      files.find((entry) => entry.type === 'file' && entry.path === 'modmain.lua') ??
      files.find((entry) => entry.type === 'file')
    return first?.path ?? null
  }, [files])
  const [pickedPath, setPickedPath] = useState<string | null>(null)
  const selectedPath = pickedPath ?? defaultPath
  const [search, setSearch] = useState('')
  const normalizedSearch = search.trim().toLowerCase()
  const filteredFiles = useMemo(() => {
    if (!normalizedSearch) return files
    return files.filter((entry) => entry.path.toLowerCase().includes(normalizedSearch))
  }, [files, normalizedSearch])
  const firstMatchingFile = useMemo(
    () => filteredFiles.find((entry) => entry.type === 'file') ?? null,
    [filteredFiles],
  )
  const [drafts, setDrafts] = useState<Record<string, string>>({})
  const [saving, setSaving] = useState(false)

  const fileQuery = useQuery({
    queryKey: ['dev-file', folder, selectedPath],
    queryFn: ({ signal }) => api.devFile(folder, selectedPath ?? '', signal),
    enabled: selectedPath !== null,
    retry: false,
    staleTime: Infinity,
    gcTime: Infinity,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  })

  const loaded = Boolean(
    selectedPath && fileQuery.data && fileQuery.data.path === selectedPath,
  )
  const savedContent = loaded ? fileQuery.data?.content : undefined
  const draftContent = selectedPath ? drafts[selectedPath] : undefined
  const currentContent = draftContent ?? savedContent
  const hasDoc = currentContent !== undefined

  function isDirty(path: string): boolean {
    const draft = drafts[path]
    if (draft === undefined) return false
    const saved = queryClient.getQueryData<DevFileResponse>(['dev-file', folder, path])
    return saved === undefined || draft !== saved.content
  }

  const dirty = selectedPath ? isDirty(selectedPath) : false

  const editorHostRef = useRef<HTMLDivElement | null>(null)
  const docContentRef = useRef('')
  useEffect(() => {
    docContentRef.current = currentContent ?? ''
  }, [currentContent])

  useEffect(() => {
    if (!selectedPath || !hasDoc || !editorHostRef.current) return undefined
    const view = new EditorView({
      doc: docContentRef.current,
      parent: editorHostRef.current,
      extensions: [
        basicSetup,
        lua(),
        editorTheme(dark),
        syntaxHighlighting(luaHighlightStyle),
        EditorView.updateListener.of((update) => {
          if (update.docChanged) {
            const text = update.state.doc.toString()
            setDrafts((prev) => ({ ...prev, [selectedPath]: text }))
          }
        }),
      ],
    })
    return () => view.destroy()
  }, [selectedPath, hasDoc, dark])

  const saveCurrent = useCallback(async () => {
    if (!selectedPath || saving) return
    const path = selectedPath
    const content = drafts[path]
    if (content === undefined) return
    const saved = queryClient.getQueryData<DevFileResponse>(['dev-file', folder, path])
    if (saved && saved.content === content) return
    setSaving(true)
    try {
      const result = await api.writeDevFile(folder, { path, content })
      queryClient.setQueryData<DevFileResponse>(['dev-file', folder, path], {
        path: result.path,
        content,
        size: result.size,
      })
      setDrafts((prev) => {
        if (!(path in prev)) return prev
        const next = { ...prev }
        delete next[path]
        return next
      })
      toast.success(`已保存 ${path}`)
    } catch (error) {
      toast.error(describeError(error))
    } finally {
      setSaving(false)
    }
  }, [drafts, folder, queryClient, saving, selectedPath])

  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      if ((event.ctrlKey || event.metaKey) && !event.altKey && event.key.toLowerCase() === 's') {
        event.preventDefault()
        void saveCurrent()
      }
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [saveCurrent])

  return (
    <div className="flex h-screen flex-col gap-2 bg-canvas p-2">
      <Topbar
        brandTo="/dev"
        brandLabel="返回模组开发"
        testId="dev-editor-topbar"
        middle={
          <div className="relative w-full max-w-[420px]">
            <SearchIcon
              size={14}
              className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-faint"
            />
            <TextInput
              type="text"
              value={search}
              placeholder="搜索文件…"
              aria-label="搜索文件"
              className="pr-8 pl-8"
              onChange={(event) => setSearch(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === 'Enter') {
                  event.preventDefault()
                  if (firstMatchingFile) setPickedPath(firstMatchingFile.path)
                } else if (event.key === 'Escape') {
                  setSearch('')
                }
              }}
              data-testid="dev-file-search"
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
        }
      />

      <div className="relative z-10 flex min-h-0 min-w-0 flex-1 overflow-hidden rounded-xl border border-line bg-transparent">
        <div className="flex min-h-0 min-w-0 flex-1 flex-col">
          <header className="flex min-h-11 shrink-0 items-center gap-2.5 border-b border-line px-3 py-2">
            <Link
              to="/dev"
              aria-label="返回模组开发"
              title="返回模组开发"
              className="inline-flex size-7 shrink-0 items-center justify-center rounded-lg text-muted transition-colors hover:bg-hover/40 hover:text-ink"
            >
              <ArrowLeftIcon size={15} />
            </Link>
            <div className="flex min-w-0 items-center gap-1.5">
              <FolderIcon size={14} className="shrink-0 text-faint" />
              <span
                className="truncate font-mono text-md font-semibold text-ink"
                data-testid="dev-editor-folder"
              >
                {folder}
              </span>
            </div>
            <div className="flex min-w-0 items-center gap-1.5 text-sm text-muted">
              {selectedPath ? (
                <span className="truncate font-mono" data-testid="dev-editor-path">
                  {selectedPath}
                </span>
              ) : null}
              {dirty ? (
                <span
                  data-testid="dev-dirty-indicator"
                  title="有未保存修改"
                  aria-label="有未保存修改"
                  className="size-1.5 shrink-0 rounded-full bg-warn"
                />
              ) : null}
            </div>
            <Button
              variant="primary"
              size="sm"
              className="ml-auto"
              loading={saving}
              disabled={!hasDoc || !dirty || saving}
              onClick={() => void saveCurrent()}
              data-testid="dev-save-button"
            >
              保存
            </Button>
          </header>

          <div className="flex min-h-0 flex-1">
            <aside className="scroll-slim w-56 shrink-0 overflow-y-auto border-r border-line p-2">
              {filesQuery.isLoading ? (
                <SkeletonRows rows={5} />
              ) : filesQuery.error ? (
                <EmptyState title="无法读取文件列表" />
              ) : files.length === 0 ? (
                <EmptyState title="工程为空" />
              ) : filteredFiles.length === 0 ? (
                <div
                  className="px-2 py-4 text-center text-sm text-faint"
                  data-testid="dev-file-tree-empty"
                >
                  无匹配文件
                </div>
              ) : (
                <div className="flex flex-col gap-0.5" data-testid="dev-file-tree">
                  {filteredFiles.map((entry) => (
                    <FileTreeRow
                      key={entry.path}
                      entry={entry}
                      selected={entry.path === selectedPath}
                      dirty={isDirty(entry.path)}
                      onSelect={setPickedPath}
                    />
                  ))}
                </div>
              )}
            </aside>

            <section className="flex min-h-0 min-w-0 flex-1 flex-col">
              {filesQuery.isLoading ? (
                <LoadingBlock />
              ) : filesQuery.error ? (
                <ErrorState
                  message={describeError(filesQuery.error)}
                  onRetry={() => void filesQuery.refetch()}
                />
              ) : files.length === 0 ? (
                <EmptyState title="工程为空" />
              ) : !selectedPath ? (
                <EmptyState title="未选择文件" />
              ) : fileQuery.error && !hasDoc ? (
                <ErrorState
                  message={describeError(fileQuery.error)}
                  onRetry={() => void fileQuery.refetch()}
                />
              ) : !hasDoc ? (
                <LoadingBlock />
              ) : (
                <div
                  ref={editorHostRef}
                  className="min-h-0 flex-1 overflow-hidden"
                  data-testid="dev-editor"
                />
              )}
            </section>
          </div>
        </div>
      </div>
    </div>
  )
}

function FileTreeRow({
  entry,
  selected,
  dirty,
  onSelect,
}: {
  entry: DevFileEntry
  selected: boolean
  dirty: boolean
  onSelect: (path: string) => void
}) {
  const depth = entry.path.split('/').length - 1
  const paddingLeft = 8 + depth * 12

  if (entry.type === 'dir') {
    return (
      <div
        data-testid="dev-file-tree-row"
        className="flex h-7 items-center gap-1.5 rounded-md text-sm text-muted"
        style={{ paddingLeft }}
      >
        <FolderIcon size={13} className="shrink-0 text-faint" />
        <span className="truncate font-mono">{baseName(entry.path)}</span>
      </div>
    )
  }

  return (
    <button
      type="button"
      onClick={() => onSelect(entry.path)}
      aria-current={selected ? 'true' : undefined}
      data-file-path={entry.path}
      data-testid="dev-file-tree-row"
      className={cn(
        'flex h-7 w-full items-center gap-1.5 rounded-md text-left font-mono text-sm transition-colors',
        selected
          ? 'bg-hover/70 font-semibold text-ink'
          : 'text-muted hover:bg-hover/25 hover:text-ink',
      )}
      style={{ paddingLeft, paddingRight: 8 }}
    >
      <span className="truncate">{baseName(entry.path)}</span>
      {dirty ? (
        <span
          title="有未保存修改"
          aria-label="有未保存修改"
          className="ml-auto size-1.5 shrink-0 rounded-full bg-warn"
        />
      ) : null}
    </button>
  )
}
