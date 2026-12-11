import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react'
import { useMutation } from '@tanstack/react-query'
import { ApiError, describeError } from '../../lib/api/client'
import type { ConsoleCmdSent, ConsoleShard } from '../../lib/api/types'
import { api } from '../../lib/api/endpoints'
import { BoltIcon, PlusIcon, SendIcon, TrashIcon } from '../../components/icons'
import { Badge } from '../../components/ui/Badge'
import { Button, IconButton } from '../../components/ui/Button'
import { toast } from '../../components/ui/toast'
import { cn } from '../../lib/format'

const QUICK_KEY = 'dstjit.quickcmds'
const SESSION_KEY = 'dstjit.sentcmds'

const COMMON_COMMANDS = [
  'c_save()',
  'c_shutdown()',
  'c_reset()',
  'c_listallplayers()',
  'c_announce("...")',
  'c_give("...")',
  'c_spawn("...")',
  'c_rollback()',
  'c_regenerateworld()',
  'c_restart()',
]

function readQuickCommands(): string[] {
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(QUICK_KEY) ?? '[]')
    if (!Array.isArray(parsed)) return []
    return parsed.filter((item): item is string => typeof item === 'string' && item.trim() !== '')
  } catch {
    return []
  }
}

function writeQuickCommands(items: string[]) {
  try {
    localStorage.setItem(QUICK_KEY, JSON.stringify(items))
  } catch {
    // localStorage 不可用时只影响持久化，不影响本次会话。
  }
}

function readSessionCommands(): string[] {
  try {
    const parsed: unknown = JSON.parse(sessionStorage.getItem(SESSION_KEY) ?? '[]')
    if (!Array.isArray(parsed)) return []
    return parsed.filter((item): item is string => typeof item === 'string' && item.trim() !== '')
  } catch {
    return []
  }
}

function writeSessionCommands(items: string[]) {
  try {
    sessionStorage.setItem(SESSION_KEY, JSON.stringify(items))
  } catch {
    // ignore
  }
}

export function CommandBar({ shard, shards }: { shard: string | null; shards: ConsoleShard[] }) {
  const [commandShard, setCommandShard] = useState<string | null>(shard)
  const [quick, setQuick] = useState<string[]>(readQuickCommands)
  const [text, setText] = useState('')
  const [sessionCommands, setSessionCommands] = useState<string[]>(readSessionCommands)
  const [quickOpen, setQuickOpen] = useState(false)
  const [suggestOpen, setSuggestOpen] = useState(false)
  const [highlight, setHighlight] = useState(0)
  const [error, setError] = useState<string | null>(null)
  const [output, setOutput] = useState<string[]>([])
  const [sent, setSent] = useState<ConsoleCmdSent[]>([])
  const rootRef = useRef<HTMLDivElement | null>(null)
  const inputRef = useRef<HTMLInputElement | null>(null)

  const suggestions = useMemo(() => {
    const all = [...new Set([...quick, ...sessionCommands, ...COMMON_COMMANDS])]
    const query = text.trim().toLowerCase()
    const filtered = query
      ? all.filter((item) => item.toLowerCase().includes(query) && item.trim() !== text.trim())
      : all
    return filtered.slice(0, 8)
  }, [quick, sessionCommands, text])

  useEffect(() => {
    function onPointerDown(event: PointerEvent) {
      if (!rootRef.current?.contains(event.target as Node)) {
        setQuickOpen(false)
        setSuggestOpen(false)
      }
    }
    document.addEventListener('pointerdown', onPointerDown)
    return () => document.removeEventListener('pointerdown', onPointerDown)
  }, [])

  const send = useMutation({
    mutationFn: (command: string) => api.consoleCmd({ text: command, shard: commandShard ?? '' }),
    onSuccess: (response, command) => {
      setError(response.error)
      setSent(response.sent)
      setOutput(response.sent.flatMap((item) => item.lines).slice(-100))
      setSessionCommands((prev) => {
        const next = [...new Set([command, ...prev])].slice(0, 30)
        writeSessionCommands(next)
        return next
      })
      setText('')
      setSuggestOpen(false)
      if (response.error === null && response.sent.some((item) => item.ok)) {
        toast.success(`命令已发送到 ${response.sent.map((item) => item.shard).join(', ')}`)
      }
    },
    onError: (cause) => {
      const message = describeError(cause)
      setError(cause instanceof ApiError ? `${cause.status} · ${message}` : message)
    },
  })

  function addQuickCommand() {
    const command = text.trim()
    if (!command || quick.includes(command)) return
    const next = [...quick, command]
    setQuick(next)
    writeQuickCommands(next)
    setQuickOpen(false)
    toast.success('已加入快捷命令')
  }

  function removeQuickCommand(command: string) {
    const next = quick.filter((item) => item !== command)
    setQuick(next)
    writeQuickCommands(next)
  }

  function choose(command: string) {
    setText(command)
    setSuggestOpen(false)
    setHighlight(0)
    inputRef.current?.focus()
  }

  function submit() {
    const command = text.trim()
    if (!commandShard) {
      setError('当前没有可用的 shard')
      return
    }
    setError(null)
    setSent([])
    setOutput([])
    send.mutate(command)
  }

  function onKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (event.key === 'ArrowDown') {
      event.preventDefault()
      setSuggestOpen(true)
      setHighlight((value) => Math.min(value + 1, Math.max(suggestions.length - 1, 0)))
      return
    }
    if (event.key === 'ArrowUp') {
      event.preventDefault()
      setSuggestOpen(true)
      setHighlight((value) => Math.max(value - 1, 0))
      return
    }
    if (event.key === 'Escape') {
      setSuggestOpen(false)
      return
    }
    if (event.key === 'Tab' && suggestOpen && suggestions[highlight]) {
      event.preventDefault()
      choose(suggestions[highlight])
      return
    }
    if (event.key === 'Enter') {
      if (
        text.trim() !== '' &&
        suggestOpen &&
        suggestions[highlight] &&
        suggestions[highlight] !== text.trim()
      ) {
        event.preventDefault()
        choose(suggestions[highlight])
        return
      }
      event.preventDefault()
      submit()
    }
  }

  const quickDuplicate = text.trim() !== '' && quick.includes(text.trim())

  return (
    <div ref={rootRef} className="border-t border-line">
      {error ? (
        <div
          role="alert"
          className="border-b border-danger/30 bg-danger/10 px-3 py-1.5 font-mono text-xs break-words text-danger-text select-text"
        >
          {error}
        </div>
      ) : null}
      {output.length > 0 ? (
        <div className="scroll-slim max-h-28 overflow-y-auto border-b border-line bg-transparent px-3 py-2 font-mono text-xs leading-[1.7]">
          {sent.map((item) => (
            <div key={item.shard} className="mb-1 flex items-center gap-2 last:mb-0">
              <Badge tone={item.ok ? 'success' : 'danger'}>{item.shard}</Badge>
              <span className="text-faint">{item.ok ? 'ok' : 'failed'}</span>
            </div>
          ))}
          {output.map((line, index) => (
            <div key={`${index}-${line.slice(0, 20)}`} className="whitespace-pre-wrap text-muted">
              {line}
            </div>
          ))}
        </div>
      ) : null}

      <div className="flex items-center gap-1.5 px-2 py-1">
        <div className="relative flex items-center gap-1">
          <Button
            variant="ghost"
            size="sm"
            icon={<BoltIcon size={13} />}
            title={`快捷命令（${quick.length} 条）`}
            aria-label={`快捷命令（${quick.length} 条）`}
            aria-expanded={quickOpen}
            onClick={() => {
              setQuickOpen((value) => !value)
              setSuggestOpen(false)
            }}
            className={cn('border-transparent bg-transparent px-2 hover:bg-hover', quickOpen && 'bg-hover text-ink')}
          >
            <span className="tnum text-xs">{quick.length}</span>
          </Button>
          {quickOpen ? (
            <div className="absolute bottom-full left-0 z-30 mb-1 w-80 max-w-[calc(100vw-2rem)] overflow-hidden rounded-lg border border-line bg-surface shadow-xl">
              <div className="flex items-center justify-between border-b border-line px-3 py-1.5">
                <span className="text-xs font-medium text-ink">快捷命令</span>
                <span className="text-xs text-faint">点击填入输入框</span>
              </div>
              <div className="scroll-slim max-h-56 overflow-y-auto p-1">
                {quick.length === 0 ? (
                  <p className="px-2 py-3 text-sm text-faint">
                    还没有快捷命令；在输入框输入命令后点右侧 + 添加。
                  </p>
                ) : (
                  quick.map((command) => (
                    <div key={command} className="flex items-center gap-1">
                      <button
                        type="button"
                        className="min-w-0 flex-1 truncate rounded px-2 py-1.5 text-left font-mono text-xs text-ink hover:bg-hover"
                        title={command}
                        onClick={() => {
                          choose(command)
                          setQuickOpen(false)
                        }}
                      >
                        {command}
                      </button>
                      <IconButton
                        label={`删除快捷命令 ${command}`}
                        className="size-6"
                        onClick={() => removeQuickCommand(command)}
                      >
                        <TrashIcon size={11} />
                      </IconButton>
                    </div>
                  ))
                )}
              </div>
            </div>
          ) : null}
        </div>
        <label className="ml-auto flex items-center gap-1.5 text-xs text-faint">
          shard
          <select
            value={commandShard ?? ''}
            aria-label="命令发送 shard"
            disabled={shards.length === 0}
            onChange={(event) => setCommandShard(event.target.value || null)}
            className="h-6 rounded-md border border-line bg-transparent px-1.5 font-mono text-xs text-ink hover:border-line-strong focus:border-accent focus:outline-none disabled:cursor-not-allowed disabled:opacity-55"
          >
            {shards.length === 0 ? <option value="">无可用 shard</option> : null}
            {shards.map((item) => (
              <option key={item.name} value={item.name}>
                {item.name}
                {item.is_master ? ' (master)' : ''}
              </option>
            ))}
          </select>
        </label>
      </div>

      <div className="flex items-center gap-1.5 border-t border-line p-2">
        <div className="relative min-w-0 flex-1">
          <input
            ref={inputRef}
            value={text}
            aria-label="管理员命令"
            autoComplete="off"
            spellCheck={false}
            placeholder={commandShard ? '输入 DST 控制台命令…' : '先选择一个可用的 shard'}
            disabled={!commandShard}
            onChange={(event) => {
              setText(event.target.value)
              setSuggestOpen(true)
              setHighlight(0)
            }}
            onFocus={() => setSuggestOpen(true)}
            onKeyDown={onKeyDown}
            className="h-8 w-full rounded-lg border border-line-strong bg-transparent px-2.5 font-mono text-sm text-ink transition-colors placeholder:text-faint hover:border-line-strong focus:border-accent focus:outline-none disabled:cursor-not-allowed disabled:opacity-55"
          />
          {suggestOpen && commandShard && suggestions.length > 0 ? (
            <div className="absolute bottom-full left-0 z-30 mb-1 w-full overflow-hidden rounded-lg border border-line bg-surface shadow-xl">
              <div className="border-b border-line px-2.5 py-1 text-xs text-faint">
                快捷命令 / 本次会话 / 常见命令
              </div>
              <div className="scroll-slim max-h-48 overflow-y-auto p-1">
                {suggestions.map((command, index) => (
                  <button
                    key={command}
                    type="button"
                    className={cn(
                      'block w-full truncate rounded px-2 py-1.5 text-left font-mono text-xs',
                      index === highlight ? 'bg-accent text-on-accent' : 'text-ink hover:bg-hover',
                    )}
                    onMouseEnter={() => setHighlight(index)}
                    onClick={() => choose(command)}
                  >
                    {command}
                  </button>
                ))}
              </div>
            </div>
          ) : null}
        </div>
        <IconButton
          label={quickDuplicate ? '已在快捷命令中' : '添加快捷命令'}
          disabled={!text.trim() || quickDuplicate || !commandShard}
          onClick={addQuickCommand}
        >
          <PlusIcon size={14} />
        </IconButton>
        <Button
          variant="primary"
          size="sm"
          icon={<SendIcon size={14} />}
          aria-label="发送命令"
          title="发送命令（Enter）"
          loading={send.isPending}
          disabled={!commandShard || !text.trim()}
          onClick={submit}
          className="px-2.5"
        />
      </div>
    </div>
  )
}
