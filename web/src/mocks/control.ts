/** Mock 模式开关与「后端 500」故障注入开关（只在 VITE_MOCK=1 时生效）。 */

export const MOCK_ENABLED = import.meta.env.VITE_MOCK === '1'

const FAIL_KEY = 'dstjit.mock.backend500'
export const MOCK_CHANGED_EVENT = 'dstjit:mock-changed'

export function isMockFailEnabled(): boolean {
  if (!MOCK_ENABLED) return false
  try {
    return localStorage.getItem(FAIL_KEY) === '1'
  } catch {
    return false
  }
}

export function setMockFailEnabled(enabled: boolean): void {
  try {
    if (enabled) localStorage.setItem(FAIL_KEY, '1')
    else localStorage.removeItem(FAIL_KEY)
  } catch {
    // localStorage 不可用时只影响开发便利性，不影响页面。
  }
  window.dispatchEvent(new CustomEvent(MOCK_CHANGED_EVENT, { detail: enabled }))
}
