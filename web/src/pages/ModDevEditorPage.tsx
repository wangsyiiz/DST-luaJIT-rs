import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent as ReactMouseEvent,
} from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useNavigate, useParams } from 'react-router-dom'
import { basicSetup } from 'codemirror'
import { EditorView } from '@codemirror/view'
import { HighlightStyle, syntaxHighlighting } from '@codemirror/language'
import { tags } from '@lezer/highlight'
import { lua } from '@codincod/codemirror-lang-lua'
import { LSPClient, languageServerExtensions } from '@codemirror/lsp-client'
import { showMinimap } from '@replit/codemirror-minimap'
import { useIsDark } from '../app/useIsDark'
import {
  ArrowLeftIcon,
  ChevronRightIcon,
  ExternalIcon,
  FolderIcon,
  SearchIcon,
  XIcon,
} from '../components/icons'
import { Topbar } from '../components/Topbar'
import { Button } from '../components/ui/Button'
import { Dialog } from '../components/ui/Dialog'
import { Field, TextInput } from '../components/ui/Field'
import { EmptyState, ErrorState, LoadingBlock, SkeletonRows } from '../components/ui/State'
import { toast } from '../components/ui/toast'
import { describeError } from '../lib/api/client'
import { api } from '../lib/api/endpoints'
import type { DevFileEntry, DevFileResponse, DevTemplate } from '../lib/api/types'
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
        fontFamily: 'var(--font-mono)',
        fontSize: '12px',
        lineHeight: '1.55',
      },
      '&.cm-editor .cm-tooltip.cm-tooltip-autocomplete, &.cm-editor .cm-tooltip.cm-tooltip-autocomplete > ul': {
        fontFamily: 'var(--font-mono)',
        fontSize: '12px',
        lineHeight: '1.55',
      },
      '&.cm-editor .cm-tooltip.cm-tooltip-autocomplete > ul > li, &.cm-editor .cm-tooltip.cm-tooltip-autocomplete > ul > completion-section': {
        fontFamily: 'var(--font-mono)',
        fontSize: '12px',
        lineHeight: '1.55',
      },
      '&.cm-editor .cm-tooltip.cm-tooltip-autocomplete .cm-completionLabel, &.cm-editor .cm-tooltip.cm-tooltip-autocomplete .cm-completionDetail, &.cm-editor .cm-tooltip.cm-tooltip-autocomplete .cm-completionMatchedText': {
        fontFamily: 'var(--font-mono)',
        fontSize: '12px',
        lineHeight: '1.55',
      },
      '.cm-gutters.cm-minimap-gutter': {
        backgroundColor: 'var(--surface)',
        borderRight: 'none',
        borderLeft: '1px solid var(--border)',
      },
      '&.cm-editor .cm-minimap-overlay-container .cm-minimap-overlay': {
        backgroundColor: 'color-mix(in srgb, var(--accent) 28%, transparent)',
        border: '1px solid color-mix(in srgb, var(--accent) 50%, transparent)',
        opacity: '1',
        borderRadius: '2px',
        boxSizing: 'border-box',
      },
      '&.cm-editor .cm-minimap-overlay-container .cm-minimap-overlay:hover': {
        backgroundColor: 'color-mix(in srgb, var(--accent) 36%, transparent)',
        opacity: '1',
      },
      '&.cm-editor .cm-minimap-overlay-container.cm-minimap-overlay-active .cm-minimap-overlay': {
        backgroundColor: 'color-mix(in srgb, var(--accent) 42%, transparent)',
        opacity: '1',
      },
      '.cm-minimap-inner canvas.cm-minimap-box-shadow': {
        boxShadow: 'none',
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

const ADD_ORDER = [
  'prefab',
  'component',
  'widget',
  'character',
  'worldgen',
  'recipe',
  'hook',
  'server',
] as const

const ADD_LABELS: Record<string, string> = {
  prefab: 'Prefab',
  component: 'Component',
  widget: 'Widget',
  character: '角色',
  worldgen: '世界生成',
  recipe: '配方',
  hook: 'Hook',
  server: '服务端 RPC',
}

const NAME_REQUIRED_TEMPLATES = new Set(['prefab', 'component', 'widget', 'character'])

function defaultTemplateName(templateId: string, folder: string): string {
  return templateId === 'widget' ? `${folder}_widget` : folder
}

function validFolderName(value: string): boolean {
  return /^[A-Za-z0-9_.-]{1,64}$/.test(value) && value !== '.' && value !== '..'
}

function toFileUri(root: string, relPath: string): string {
  const base = root.replace(/\/+$/, '')
  return `file://${encodeURI(`${base}/${relPath}`)}`
}

function lspSocketUrl(folder: string): string | null {
  try {
    const url = new URL('/api/dev/lsp', window.location.href)
    url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:'
    url.searchParams.set('folder', folder)
    return url.toString()
  } catch {
    return null
  }
}

export function ModDevEditorPage() {
  const { folder: rawFolder = '' } = useParams()
  return <ModDevEditor key={rawFolder} folder={rawFolder} />
}

function ModDevEditor({ folder }: { folder: string }) {
  const dark = useIsDark()
  const queryClient = useQueryClient()
  const navigate = useNavigate()
  const filesQuery = useQuery({
    queryKey: ['dev-files', folder],
    queryFn: ({ signal }) => api.devFiles(folder, signal),
  })
  const projectsQuery = useQuery({
    queryKey: ['dev-projects'],
    queryFn: ({ signal }) => api.devProjects(signal),
  })
  const templatesQuery = useQuery({
    queryKey: ['dev-templates'],
    queryFn: ({ signal }) => api.devTemplates(signal),
  })
  const files = useMemo(() => filesQuery.data?.files ?? [], [filesQuery.data])
  const defaultPath = useMemo(() => {
    const first =
      files.find((entry) => entry.type === 'file' && entry.path === 'modinfo.lua') ??
      files.find((entry) => entry.type === 'file' && entry.path === 'modmain.lua') ??
      files.find((entry) => entry.type === 'file')
    return first?.path ?? null
  }, [files])
  const [tabsState, setTabsState] = useState<{
    initialized: boolean
    tabs: string[]
    active: string | null
  }>({ initialized: false, tabs: [], active: null })
  const openTabs = tabsState.initialized
    ? tabsState.tabs
    : defaultPath
      ? [defaultPath]
      : []
  const selectedPath = tabsState.initialized ? tabsState.active : defaultPath
  const [search, setSearch] = useState('')
  const [searchOpen, setSearchOpen] = useState(false)
  const [searchIndex, setSearchIndex] = useState(0)
  const searchBoxRef = useRef<HTMLDivElement | null>(null)
  const normalizedSearch = search.trim().toLowerCase()
  const searchResults = useMemo(() => {
    if (!normalizedSearch) return []
    return files.filter(
      (entry) =>
        entry.type === 'file' && entry.path.toLowerCase().includes(normalizedSearch),
    )
  }, [files, normalizedSearch])
  const [drafts, setDrafts] = useState<Record<string, string>>({})
  const [saving, setSaving] = useState(false)
  const [closeConfirm, setCloseConfirm] = useState<string | null>(null)
  const [cursor, setCursor] = useState<{
    path: string | null
    line: number
    column: number
  }>({ path: null, line: 1, column: 1 })

  const rootPath = useMemo(() => {
    if (projectsQuery.data) {
      const listed = projectsQuery.data.projects.find((item) => item.folder === folder)
      return listed?.path ?? `/dev_mods/${folder}`
    }
    if (projectsQuery.isError) return `/dev_mods/${folder}`
    return null
  }, [folder, projectsQuery.data, projectsQuery.isError])

  const lspRef = useRef<{ client: LSPClient; root: string } | null>(null)
  const [lspReady, setLspReady] = useState(false)

  useEffect(() => {
    if (!rootPath) return undefined
    let disposed = false
    const client = new LSPClient({
      rootUri: `file://${encodeURI(rootPath)}`,
      extensions: languageServerExtensions(),
      notificationHandlers: {
        'window/logMessage': () => true,
        'window/showMessage': () => true,
      },
    })
    lspRef.current = { client, root: rootPath }

    const url = lspSocketUrl(folder)
    let socket: WebSocket | null = null
    if (url) {
      try {
        socket = new WebSocket(url)
      } catch {
        socket = null
      }
    }

    const handleDown = () => {
      if (disposed) return
      setLspReady(false)
      try {
        client.disconnect()
      } catch {
        // 连接已不可用时忽略，编辑器继续以本地模式工作。
      }
    }

    if (socket) {
      socket.onopen = () => {
        if (disposed || !socket) return
        const activeSocket = socket
        const handlers = new Set<(value: string) => void>()
        const transport = {
          send(message: string) {
            if (activeSocket.readyState !== WebSocket.OPEN) {
              throw new Error('LSP socket closed')
            }
            activeSocket.send(message)
          },
          subscribe(handler: (value: string) => void) {
            handlers.add(handler)
          },
          unsubscribe(handler: (value: string) => void) {
            handlers.delete(handler)
          },
        }
        activeSocket.onmessage = (event) => {
          if (typeof event.data !== 'string') return
          for (const handler of [...handlers]) {
            try {
              handler(event.data)
            } catch {
              // 无法解析的消息直接忽略，避免影响编辑器。
            }
          }
        }
        try {
          client.connect(transport)
        } catch {
          return
        }
        client.initializing
          .then(
            () => {
              if (!disposed) setLspReady(true)
            },
            () => {
              handleDown()
            },
          )
          .catch(() => {})
      }
      socket.onerror = handleDown
      socket.onclose = handleDown
    }

    return () => {
      disposed = true
      setLspReady(false)
      lspRef.current = null
      if (socket) {
        socket.onopen = null
        socket.onmessage = null
        socket.onerror = null
        socket.onclose = null
        try {
          socket.close()
        } catch {
          // ignore
        }
      }
      try {
        client.disconnect()
      } catch {
        // ignore
      }
    }
  }, [folder, rootPath])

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
  const activeCursor =
    cursor.path === selectedPath ? cursor : { path: selectedPath, line: 1, column: 1 }

  function clearSearch() {
    setSearch('')
    setSearchOpen(false)
    setSearchIndex(0)
  }

  function openFile(path: string) {
    setTabsState((prev) => {
      const currentTabs = prev.initialized
        ? prev.tabs
        : defaultPath
          ? [defaultPath]
          : []
      const nextTabs = currentTabs.includes(path) ? currentTabs : [...currentTabs, path]
      return { initialized: true, tabs: nextTabs, active: path }
    })
    clearSearch()
  }

  function removeTab(path: string) {
    setTabsState((prev) => {
      const currentTabs = prev.initialized
        ? prev.tabs
        : defaultPath
          ? [defaultPath]
          : []
      const index = currentTabs.indexOf(path)
      if (index < 0) {
        return { initialized: true, tabs: currentTabs, active: prev.active }
      }
      const nextTabs = currentTabs.filter((item) => item !== path)
      const currentActive = prev.initialized ? prev.active : defaultPath
      return {
        initialized: true,
        tabs: nextTabs,
        active:
          currentActive === path
            ? (nextTabs[Math.min(index, nextTabs.length - 1)] ?? null)
            : currentActive,
      }
    })
    setDrafts((prev) => {
      if (!(path in prev)) return prev
      const next = { ...prev }
      delete next[path]
      return next
    })
    setCloseConfirm(null)
  }

  function closeTab(path: string) {
    if (isDirty(path)) {
      setCloseConfirm(path)
      return
    }
    removeTab(path)
  }

  const fileUri = selectedPath
    ? toFileUri(rootPath ?? `/dev_mods/${folder}`, selectedPath)
    : null

  const editorHostRef = useRef<HTMLDivElement | null>(null)
  const docContentRef = useRef('')
  useEffect(() => {
    docContentRef.current = currentContent ?? ''
  }, [currentContent])

  useEffect(() => {
    if (!selectedPath || !hasDoc || !editorHostRef.current) return undefined
    const lsp = lspRef.current
    const view = new EditorView({
      doc: docContentRef.current,
      parent: editorHostRef.current,
      extensions: [
        basicSetup,
        lua(),
        editorTheme(dark),
        syntaxHighlighting(luaHighlightStyle),
        lspReady && lsp && fileUri ? lsp.client.plugin(fileUri, 'lua') : [],
        showMinimap.compute(['doc'], () => ({
          create: () => {
            const dom = document.createElement('div')
            return { dom }
          },
          displayText: 'characters',
          showOverlay: 'always',
        })),
        EditorView.updateListener.of((update) => {
          if (update.docChanged) {
            const text = update.state.doc.toString()
            setDrafts((prev) => ({ ...prev, [selectedPath]: text }))
          }
          if (update.docChanged || update.selectionSet) {
            const head = update.state.selection.main.head
            const line = update.state.doc.lineAt(head)
            setCursor({
              path: selectedPath,
              line: line.number,
              column: head - line.from + 1,
            })
          }
        }),
      ],
    })
    return () => view.destroy()
  }, [selectedPath, hasDoc, dark, lspReady, fileUri])

  useEffect(() => {
    if (!searchOpen) return undefined
    function onPointerDown(event: PointerEvent) {
      const target = event.target as Node | null
      if (target && searchBoxRef.current?.contains(target)) return
      setSearchOpen(false)
    }
    document.addEventListener('pointerdown', onPointerDown, true)
    return () => document.removeEventListener('pointerdown', onPointerDown, true)
  }, [searchOpen])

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

  const addableTemplates = useMemo(() => {
    const known = templatesQuery.data?.templates
    const addable = new Map(
      (known ?? []).filter((template) => template.addable).map((template) => [template.id, template]),
    )
    return ADD_ORDER.flatMap((id) => {
      const label = ADD_LABELS[id] ?? id
      if (known) {
        const template = addable.get(id)
        return template ? [{ template, label }] : []
      }
      return [
        {
          template: { id, title: label, files: [], addable: true, fields: [] } as DevTemplate,
          label,
        },
      ]
    })
  }, [templatesQuery.data])

  const [treeMenu, setTreeMenu] = useState<{ x: number; y: number } | null>(null)
  const [menuIndex, setMenuIndex] = useState(0)
  const [submenuOpen, setSubmenuOpen] = useState(false)
  const [submenuIndex, setSubmenuIndex] = useState(0)
  const submenuByHoverRef = useRef(false)
  const menuRef = useRef<HTMLDivElement | null>(null)
  const [nameDialog, setNameDialog] = useState<{
    template: DevTemplate
    label: string
    name: string
    error: string | null
  } | null>(null)
  const [folderDialog, setFolderDialog] = useState<{
    name: string
    error: string | null
  } | null>(null)

  function closeMenu() {
    setTreeMenu(null)
    setSubmenuOpen(false)
    setMenuIndex(0)
    setSubmenuIndex(0)
    submenuByHoverRef.current = false
  }

  const addTemplate = useMutation({
    mutationFn: (input: { template: string; name?: string }) =>
      api.addDevTemplate(
        folder,
        input.name
          ? { template: input.template, name: input.name }
          : { template: input.template },
      ),
    onSuccess: async (result) => {
      setNameDialog(null)
      closeMenu()
      await queryClient.invalidateQueries({ queryKey: ['dev-files', folder] })
      if (result.open) openFile(result.open)
      toast.success(
        result.name ? `已添加 ${result.template} ${result.name}` : `已添加 ${result.template}`,
      )
    },
    onError: (error) => toast.error(describeError(error)),
  })

  const mkdir = useMutation({
    mutationFn: (path: string) => api.mkdirDevDir(folder, { path }),
    onSuccess: async (result) => {
      setFolderDialog(null)
      await queryClient.invalidateQueries({ queryKey: ['dev-files', folder] })
      toast.success(`已创建文件夹 ${result.path}`)
    },
    onError: (error) => {
      const message = describeError(error)
      toast.error(message)
      setFolderDialog((prev) => (prev ? { ...prev, error: message } : prev))
    },
  })

  function chooseTemplate(template: DevTemplate) {
    closeMenu()
    if (NAME_REQUIRED_TEMPLATES.has(template.id)) {
      setNameDialog({
        template,
        label: templateNameLabel(template.id),
        name: defaultTemplateName(template.id, folder),
        error: null,
      })
      return
    }
    addTemplate.mutate({ template: template.id })
  }

  function openFolderDialog() {
    closeMenu()
    setFolderDialog({ name: '', error: null })
  }

  const chooseTemplateRef = useRef(chooseTemplate)
  const openFolderDialogRef = useRef(openFolderDialog)
  useEffect(() => {
    chooseTemplateRef.current = chooseTemplate
    openFolderDialogRef.current = openFolderDialog
  })

  function openTreeMenu(event: ReactMouseEvent) {
    event.preventDefault()
    event.stopPropagation()
    const menuWidth = 160
    const submenuWidth = 190
    const submenuHeight = addableTemplates.length * 34 + 20
    const x = Math.max(
      8,
      Math.min(event.clientX, Math.max(8, window.innerWidth - menuWidth - submenuWidth - 12)),
    )
    const y = Math.max(
      8,
      Math.min(event.clientY, Math.max(8, window.innerHeight - submenuHeight - 8)),
    )
    setMenuIndex(0)
    setSubmenuOpen(false)
    setSubmenuIndex(0)
    submenuByHoverRef.current = false
    setTreeMenu({ x, y })
  }

  useEffect(() => {
    if (!treeMenu) return undefined
    menuRef.current?.focus()
    function onPointerDown(event: PointerEvent) {
      const target = event.target as Node | null
      if (target && menuRef.current?.contains(target)) return
      setTreeMenu(null)
      setSubmenuOpen(false)
    }
    function onKeyDown(event: KeyboardEvent) {
      if (event.key === 'Escape') {
        event.preventDefault()
        setTreeMenu(null)
        setSubmenuOpen(false)
        return
      }
      if (submenuOpen) {
        if (event.key === 'ArrowDown') {
          event.preventDefault()
          setSubmenuIndex((prev) => (prev + 1) % Math.max(1, addableTemplates.length))
        } else if (event.key === 'ArrowUp') {
          event.preventDefault()
          setSubmenuIndex(
            (prev) =>
              (prev - 1 + Math.max(1, addableTemplates.length)) %
              Math.max(1, addableTemplates.length),
          )
        } else if (event.key === 'ArrowLeft') {
          event.preventDefault()
          setSubmenuOpen(false)
          setMenuIndex(0)
        } else if (event.key === 'Enter') {
          const entry = addableTemplates[submenuIndex]
          if (entry) {
            event.preventDefault()
            chooseTemplateRef.current(entry.template)
          }
        }
        return
      }
      if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
        event.preventDefault()
        setMenuIndex((prev) => (prev + 1) % 2)
      } else if (event.key === 'ArrowRight') {
        event.preventDefault()
        if (menuIndex === 0) {
          setSubmenuOpen(true)
          setSubmenuIndex(0)
        }
      } else if (event.key === 'Enter') {
        event.preventDefault()
        if (menuIndex === 0) {
          setSubmenuOpen(true)
          setSubmenuIndex(0)
        } else {
          openFolderDialogRef.current()
        }
      }
    }
    document.addEventListener('pointerdown', onPointerDown, true)
    document.addEventListener('keydown', onKeyDown)
    return () => {
      document.removeEventListener('pointerdown', onPointerDown, true)
      document.removeEventListener('keydown', onKeyDown)
    }
  }, [treeMenu, submenuOpen, addableTemplates, submenuIndex, menuIndex])

  function submitTemplateName() {
    if (!nameDialog || addTemplate.isPending) return
    if (!/^[A-Za-z0-9_-]{1,64}$/.test(nameDialog.name)) {
      setNameDialog({ ...nameDialog, error: '必须匹配 [A-Za-z0-9_-]{1,64}' })
      return
    }
    addTemplate.mutate({ template: nameDialog.template.id, name: nameDialog.name })
  }

  function submitFolderDialog() {
    if (!folderDialog || mkdir.isPending) return
    if (!validFolderName(folderDialog.name)) {
      const message = '文件夹名必须匹配 [A-Za-z0-9_.-]{1,64}，且不能是 . 或 ..'
      setFolderDialog({ ...folderDialog, error: message })
      toast.error(message)
      return
    }
    mkdir.mutate(folderDialog.name)
  }

  function goBack() {
    const opener = window.opener as Window | null
    if (opener && !opener.closed) {
      try {
        opener.focus()
      } catch {
        // ignore
      }
      try {
        window.close()
      } catch {
        // ignore
      }
      window.setTimeout(() => {
        if (!window.closed) navigate('/dev')
      }, 80)
      return
    }
    navigate('/dev')
  }

  return (
    <div className="flex h-screen flex-col gap-2 bg-canvas p-2">
      <Topbar
        brandTo="/dev"
        brandLabel="返回模组开发"
        testId="dev-editor-topbar"
        className="!z-30"
        middle={
          <div ref={searchBoxRef} className="relative w-full max-w-[420px]">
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
              onChange={(event) => {
                const value = event.target.value
                setSearch(value)
                setSearchIndex(0)
                setSearchOpen(value.trim() !== '')
              }}
              onFocus={() => {
                if (search.trim() !== '') setSearchOpen(true)
              }}
              onKeyDown={(event) => {
                if (event.key === 'Enter') {
                  event.preventDefault()
                  const picked = searchResults[searchIndex] ?? searchResults[0]
                  if (picked) openFile(picked.path)
                } else if (event.key === 'ArrowDown') {
                  event.preventDefault()
                  if (search.trim() !== '') {
                    setSearchOpen(true)
                    if (searchResults.length > 0) {
                      setSearchIndex((prev) => (prev + 1) % searchResults.length)
                    }
                  }
                } else if (event.key === 'ArrowUp') {
                  event.preventDefault()
                  if (search.trim() !== '') {
                    setSearchOpen(true)
                    if (searchResults.length > 0) {
                      setSearchIndex(
                        (prev) => (prev - 1 + searchResults.length) % searchResults.length,
                      )
                    }
                  }
                } else if (event.key === 'Escape') {
                  event.preventDefault()
                  clearSearch()
                }
              }}
              data-testid="dev-file-search"
            />
            {search ? (
              <button
                type="button"
                aria-label="清空搜索"
                title="清空搜索"
                onClick={clearSearch}
                className="absolute top-1/2 right-1.5 inline-flex size-6 -translate-y-1/2 items-center justify-center rounded-md text-faint hover:bg-hover/30 hover:text-ink"
              >
                <XIcon size={13} />
              </button>
            ) : null}
            {searchOpen && search.trim() !== '' ? (
              <div
                data-testid="dev-search-dropdown"
                className="overlay-glass scroll-slim absolute top-full right-0 left-0 z-40 mt-1 max-h-[240px] min-w-full overflow-y-auto rounded-lg p-1"
              >
                {searchResults.length === 0 ? (
                  <div
                    data-testid="dev-search-empty"
                    className="px-2.5 py-2 text-sm text-faint"
                  >
                    无匹配文件
                  </div>
                ) : (
                  searchResults.map((entry, index) => (
                    <button
                      key={entry.path}
                      type="button"
                      role="option"
                      aria-selected={index === searchIndex}
                      data-testid="dev-search-result"
                      data-file-path={entry.path}
                      onMouseEnter={() => setSearchIndex(index)}
                      onClick={() => openFile(entry.path)}
                      className={cn(
                        'block w-full rounded-md px-2.5 py-1.5 text-left font-mono text-xs text-ink transition-colors',
                        index === searchIndex ? 'bg-hover' : 'hover:bg-hover',
                      )}
                    >
                      {entry.path}
                    </button>
                  ))
                )}
              </div>
            ) : null}
          </div>
        }
      />

      <div className="relative z-10 flex min-h-0 min-w-0 flex-1 overflow-hidden rounded-xl border border-line bg-transparent">
        <div className="flex min-h-0 min-w-0 flex-1 flex-col">
          <header className="flex min-h-11 shrink-0 items-center gap-2.5 border-b border-line px-3 py-2">
            <button
              type="button"
              aria-label="返回模组开发"
              title="返回模组开发"
              onClick={goBack}
              data-testid="dev-editor-back"
              className="inline-flex size-7 shrink-0 items-center justify-center rounded-lg text-muted transition-colors hover:bg-hover/40 hover:text-ink"
            >
              <ArrowLeftIcon size={15} />
            </button>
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
            <a
              href="steam://openurl/https://store.steampowered.com/app/245850/"
              data-testid="dev-official-tools-link"
              className="ml-auto inline-flex h-7 shrink-0 items-center gap-1.5 rounded-lg border border-[color:var(--action-control-border)] bg-[var(--action-control-bg)] px-2.5 text-sm font-medium whitespace-nowrap text-ink transition-colors hover:bg-[var(--action-control-hover)]"
            >
              <ExternalIcon size={13} />
              官方模组工具
            </a>
            <Button
              variant="primary"
              size="sm"
              loading={saving}
              disabled={!hasDoc || !dirty || saving}
              onClick={() => void saveCurrent()}
              data-testid="dev-save-button"
            >
              保存
            </Button>
          </header>

          <div className="flex min-h-0 flex-1">
            <aside
              className="scroll-slim w-56 shrink-0 overflow-y-auto border-r border-line p-2"
              data-testid="dev-file-tree-panel"
              onContextMenu={openTreeMenu}
            >
              {filesQuery.isLoading ? (
                <SkeletonRows rows={5} />
              ) : filesQuery.error ? (
                <EmptyState title="无法读取文件列表" />
              ) : files.length === 0 ? (
                <EmptyState title="工程为空" />
              ) : (
                <div className="flex flex-col gap-0.5" data-testid="dev-file-tree">
                  {files.map((entry) => (
                    <FileTreeRow
                      key={entry.path}
                      entry={entry}
                      selected={entry.path === selectedPath}
                      dirty={isDirty(entry.path)}
                      onSelect={openFile}
                    />
                  ))}
                </div>
              )}
            </aside>

            <section className="flex min-h-0 min-w-0 flex-1 flex-col">
              {openTabs.length > 0 ? (
                <div
                  role="tablist"
                  data-testid="dev-tab-bar"
                  className="scroll-slim flex h-9 shrink-0 items-center gap-1 overflow-x-auto border-b border-line px-2"
                >
                  {openTabs.map((path) => {
                    const active = path === selectedPath
                    return (
                      <div
                        key={path}
                        data-testid="dev-tab"
                        data-tab-path={path}
                        data-active={active ? 'true' : 'false'}
                        title={path}
                        className={cn(
                          'flex h-7 shrink-0 items-center rounded-md border transition-colors',
                          active
                            ? 'border-accent bg-hover/60 text-ink'
                            : 'border-transparent text-muted hover:bg-hover/30 hover:text-ink',
                        )}
                      >
                        <button
                          type="button"
                          role="tab"
                          aria-selected={active}
                          onClick={() => openFile(path)}
                          className="flex h-full max-w-[200px] items-center gap-1.5 pl-2 font-mono text-xs"
                        >
                          <span className="truncate">{baseName(path)}</span>
                          {isDirty(path) ? (
                            <span
                              title="有未保存修改"
                              aria-label="有未保存修改"
                              data-testid="dev-tab-dirty"
                              className="size-1.5 shrink-0 rounded-full bg-warn"
                            />
                          ) : null}
                        </button>
                        <button
                          type="button"
                          aria-label={`关闭 ${path}`}
                          title="关闭"
                          data-testid="dev-tab-close"
                          data-tab-path={path}
                          onClick={() => closeTab(path)}
                          className="flex h-full w-6 items-center justify-center text-muted hover:text-ink"
                        >
                          <XIcon size={12} />
                        </button>
                      </div>
                    )
                  })}
                </div>
              ) : null}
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

          <footer
            data-testid="dev-status-bar"
            className="flex h-6 shrink-0 items-center gap-3 overflow-hidden border-t border-line bg-surface px-2 text-xs whitespace-nowrap"
          >
            <span
              data-testid="dev-status-path"
              title={selectedPath ?? undefined}
              className="min-w-0 truncate font-mono text-[11px] text-faint"
            >
              {selectedPath ?? '—'}
            </span>
            {dirty ? (
              <span
                data-testid="dev-status-dirty"
                title="有未保存修改"
                aria-label="有未保存修改"
                className="shrink-0 text-warn-text"
              >
                ●
              </span>
            ) : null}
            <span className="ml-auto flex shrink-0 items-center gap-3 text-faint">
              <span data-testid="dev-status-cursor" className="tnum font-mono">
                行 {activeCursor.line}，列 {activeCursor.column}
              </span>
              <span className="tnum">空格: 2</span>
              <span>UTF-8</span>
              <span>LF</span>
              <span data-testid="dev-status-language">Lua</span>
              <span
                data-testid="dev-status-lsp"
                className={lspReady ? 'text-ink' : 'text-faint'}
              >
                {lspReady ? 'LSP 已连接' : 'LSP 未连接'}
              </span>
            </span>
          </footer>
        </div>
      </div>

      {treeMenu ? (
        <div
          ref={menuRef}
          tabIndex={-1}
          data-testid="dev-file-tree-menu-root"
          style={{ left: treeMenu.x, top: treeMenu.y, outline: '0px none transparent' }}
          className="fixed z-50 flex items-start outline-none"
        >
          <div
            role="menu"
            data-testid="dev-file-tree-menu"
            className="overlay-glass min-w-[160px] overflow-hidden rounded-lg p-1"
          >
            <button
              type="button"
              role="menuitem"
              data-testid="dev-tree-main-item"
              data-menu-action="new"
              aria-haspopup="menu"
              aria-expanded={submenuOpen}
              onMouseEnter={() => {
                setMenuIndex(0)
                setSubmenuOpen(true)
                setSubmenuIndex(0)
                submenuByHoverRef.current = true
              }}
              onClick={() => {
                setMenuIndex(0)
                if (submenuByHoverRef.current) {
                  submenuByHoverRef.current = false
                  setSubmenuOpen(true)
                } else {
                  setSubmenuOpen((prev) => !prev)
                }
                setSubmenuIndex(0)
              }}
              className={cn(
                'flex w-full items-center justify-between gap-2 rounded-md px-3 py-1.5 text-left text-sm text-ink transition-colors',
                menuIndex === 0 ? 'bg-hover' : 'hover:bg-hover',
              )}
            >
              <span>新建...</span>
              <ChevronRightIcon size={12} className="text-faint" />
            </button>
            <button
              type="button"
              role="menuitem"
              data-testid="dev-tree-main-item"
              data-menu-action="mkdir"
              onMouseEnter={() => {
                setMenuIndex(1)
                setSubmenuOpen(false)
              }}
              onClick={openFolderDialog}
              className={cn(
                'block w-full rounded-md px-3 py-1.5 text-left text-sm text-ink transition-colors',
                menuIndex === 1 ? 'bg-hover' : 'hover:bg-hover',
              )}
            >
              新建文件夹
            </button>
          </div>
          {submenuOpen ? (
            <div
              role="menu"
              data-testid="dev-file-tree-submenu"
              className="overlay-glass ml-1 min-w-[180px] overflow-hidden rounded-lg p-1"
            >
              {addableTemplates.map((entry, index) => (
                <button
                  key={entry.template.id}
                  type="button"
                  role="menuitem"
                  data-testid="dev-tree-menu-item"
                  data-template-id={entry.template.id}
                  onMouseEnter={() => setSubmenuIndex(index)}
                  onClick={() => chooseTemplate(entry.template)}
                  className={cn(
                    'block w-full rounded-md px-3 py-1.5 text-left text-sm text-ink transition-colors',
                    index === submenuIndex ? 'bg-hover' : 'hover:bg-hover',
                  )}
                >
                  {entry.label}
                </button>
              ))}
            </div>
          ) : null}
        </div>
      ) : null}

      <Dialog
        open={nameDialog !== null}
        onClose={() => {
          if (!addTemplate.isPending) setNameDialog(null)
        }}
        title="添加模板"
        footer={
          <>
            <Button
              variant="ghost"
              onClick={() => setNameDialog(null)}
              disabled={addTemplate.isPending}
            >
              取消
            </Button>
            <Button
              variant="primary"
              loading={addTemplate.isPending}
              onClick={submitTemplateName}
              data-testid="dev-add-template-confirm"
            >
              确认
            </Button>
          </>
        }
      >
        {nameDialog ? (
          <Field label={nameDialog.label} htmlFor="dev-add-template-name" error={nameDialog.error}>
            <TextInput
              id="dev-add-template-name"
              value={nameDialog.name}
              autoFocus
              onChange={(event) =>
                setNameDialog({ ...nameDialog, name: event.target.value, error: null })
              }
            />
          </Field>
        ) : null}
      </Dialog>

      <Dialog
        open={folderDialog !== null}
        onClose={() => {
          if (!mkdir.isPending) setFolderDialog(null)
        }}
        title="新建文件夹"
        footer={
          <>
            <Button
              variant="ghost"
              onClick={() => setFolderDialog(null)}
              disabled={mkdir.isPending}
            >
              取消
            </Button>
            <Button
              variant="primary"
              loading={mkdir.isPending}
              onClick={submitFolderDialog}
              data-testid="dev-new-folder-confirm"
            >
              确认
            </Button>
          </>
        }
      >
        {folderDialog ? (
          <Field label="文件夹名称" htmlFor="dev-new-folder-name" error={folderDialog.error}>
            <TextInput
              id="dev-new-folder-name"
              value={folderDialog.name}
              autoFocus
              onChange={(event) =>
                setFolderDialog({ ...folderDialog, name: event.target.value, error: null })
              }
              onKeyDown={(event) => {
                if (event.key === 'Enter') {
                  event.preventDefault()
                  submitFolderDialog()
                }
              }}
            />
          </Field>
        ) : null}
      </Dialog>

      <Dialog
        open={closeConfirm !== null}
        onClose={() => setCloseConfirm(null)}
        title="未保存修改"
        footer={
          <>
            <Button
              variant="ghost"
              onClick={() => setCloseConfirm(null)}
              data-testid="dev-cancel-close-dirty"
            >
              取消
            </Button>
            <Button
              variant="danger"
              onClick={() => {
                if (closeConfirm) removeTab(closeConfirm)
              }}
              data-testid="dev-discard-dirty"
            >
              放弃
            </Button>
          </>
        }
      >
        <p className="font-mono text-sm break-all text-muted">{closeConfirm}</p>
      </Dialog>
    </div>
  )
}

function templateNameLabel(templateId: string): string {
  switch (templateId) {
    case 'prefab':
      return 'Prefab 名称'
    case 'component':
      return 'Component 名称'
    case 'widget':
      return 'Widget 名称'
    case 'character':
      return '角色名'
    default:
      return '名称'
  }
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
        data-file-path={entry.path}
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
