import { MOCK_ENABLED, isMockFailEnabled } from '../../mocks/control'
import { mockRequest } from '../../mocks/handler'

/** 后端返回 `{error}`；传输层失败用 status=0。 */
export class ApiError extends Error {
  readonly status: number
  readonly detail: string | null

  constructor(status: number, message: string, detail: string | null = null) {
    super(message)
    this.name = 'ApiError'
    this.status = status
    this.detail = detail
  }
}

export type QueryValue = string | number | boolean | null | undefined
export type Query = Record<string, QueryValue>

export function buildPath(path: string, query?: Query): string {
  if (!query) return path
  const params = new URLSearchParams()
  for (const [key, value] of Object.entries(query)) {
    if (value === undefined || value === null || value === '') continue
    params.set(key, String(value))
  }
  const text = params.toString()
  return text ? `${path}?${text}` : path
}

export async function request<T>(
  method: 'GET' | 'POST' | 'PUT' | 'DELETE',
  path: string,
  options: { body?: unknown; query?: Query; signal?: AbortSignal } = {},
): Promise<T> {
  const target = buildPath(path, options.query)

  if (MOCK_ENABLED) {
    if (isMockFailEnabled()) {
      throw new ApiError(500, 'mock: 模拟后端 500（点击右上角 MOCK 徽标可关闭）')
    }
    const result = await mockRequest(method, target, options.body, options.signal)
    if (result.status >= 400) {
      throw new ApiError(result.status, extractError(result.body), extractDetail(result.body))
    }
    return result.body as T
  }

  let response: Response
  try {
    response = await fetch(target, {
      method,
      headers: options.body === undefined ? undefined : { 'content-type': 'application/json' },
      body: options.body === undefined ? undefined : JSON.stringify(options.body),
      signal: options.signal,
    })
  } catch (error) {
    if (error instanceof DOMException && error.name === 'AbortError') throw error
    throw new ApiError(0, '无法连接 dstjit serve：请确认后端已启动、端口与代理一致')
  }

  const text = await response.text()
  let parsed: unknown = null
  if (text) {
    try {
      parsed = JSON.parse(text)
    } catch {
      parsed = text
    }
  }

  if (!response.ok) {
    throw new ApiError(response.status, extractError(parsed), extractDetail(parsed))
  }
  return parsed as T
}

function extractError(body: unknown): string {
  if (typeof body === 'string' && body.trim()) return body
  if (body && typeof body === 'object') {
    const record = body as Record<string, unknown>
    const value = record.error ?? record.message ?? record.msg
    if (typeof value === 'string' && value.trim()) return value
  }
  return '请求失败（后端没有给出错误说明）'
}

function extractDetail(body: unknown): string | null {
  if (body && typeof body === 'object') {
    const value = (body as Record<string, unknown>).detail
    if (typeof value === 'string' && value.trim()) return value
  }
  return null
}

/** 把未知异常变成可展示的一行文字。 */
export function describeError(error: unknown): string {
  if (error instanceof ApiError) {
    if (error.detail) return `${error.message}：${error.detail}`
    return error.message
  }
  if (error instanceof Error) return error.message
  return '发生未知错误'
}
