export type ParsedLogLine = {
  timestamp: string | null
  level: string | null
  source: string | null
  message: string
  raw: string
  parsed: boolean
}

const TIMESTAMP =
  /^(?:\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:[.,]\d+)?|\d{10}(?:\.\d+)?|\d{2}:\d{2}:\d{2}(?:\.\d+)?)\b\s*/
const LEVEL = /^\[?(TRACE|DEBUG|INFO|WARN|WARNING|ERROR|FATAL|CRITICAL)\]?\s+/i
const SCOPE = /^\[([^\]]+)\]\s+/
const SOURCE = /^([A-Za-z0-9_.\-/]+):\s+/

/**
 * 把一行日志拆成 时间戳 / 级别 / 来源 / 消息体。
 * 解析不出来的行保持原文（parsed=false），渲染时不丢行、不抛错。
 */
export function formatLogLine(raw: string): ParsedLogLine {
  let rest = raw.trimStart()
  let timestamp: string | null = null
  let level: string | null = null
  let source: string | null = null

  const stamp = rest.match(TIMESTAMP)
  if (stamp) {
    timestamp = stamp[0].trim()
    rest = rest.slice(stamp[0].length)
  }

  const levelMatch = rest.match(LEVEL)
  if (levelMatch) {
    const value = levelMatch[1].toUpperCase()
    level = value === 'WARNING' ? 'WARN' : value
    rest = rest.slice(levelMatch[0].length)
  }

  let scope: string | null = null
  const scopeMatch = rest.match(SCOPE)
  if (scopeMatch) {
    scope = scopeMatch[1]
    rest = rest.slice(scopeMatch[0].length)
  }

  const sourceMatch = rest.match(SOURCE)
  if (sourceMatch) {
    source = sourceMatch[1]
    rest = rest.slice(sourceMatch[0].length)
  }

  if (scope && source) source = `${scope} · ${source}`
  else if (scope) source = scope

  const parsed = Boolean(timestamp || level || source)
  return {
    timestamp,
    level,
    source,
    message: parsed ? rest || raw : raw,
    raw,
    parsed,
  }
}
