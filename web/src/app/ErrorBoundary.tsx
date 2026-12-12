import { Component, type ErrorInfo, type ReactNode } from 'react'
import { AlertIcon } from '../components/icons'

type State = { error: Error | null }

/** 兜底：渲染期异常不允许白屏，至少给出错误文本与重载入口。 */
export class ErrorBoundary extends Component<{ children: ReactNode }, State> {
  state: State = { error: null }

  static getDerivedStateFromError(error: Error): State {
    return { error }
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error('console render error', error, info.componentStack)
  }

  render() {
    if (this.state.error) {
      return (
        <div className="grid h-screen place-items-center bg-canvas p-6">
          <div className="w-full max-w-lg rounded-xl border border-danger/35 bg-transparent p-5 text-center">
            <AlertIcon size={26} className="mx-auto text-danger-text" />
            <h1 className="mt-2 text-lg font-semibold text-ink">页面渲染失败</h1>
            <p className="mt-1 text-sm break-words text-muted">{this.state.error.message}</p>
            <button
              type="button"
              onClick={() => window.location.reload()}
              className="mt-4 inline-flex h-8 items-center rounded-lg border border-line bg-transparent px-3 text-sm hover:bg-hover/30"
            >
              重新加载
            </button>
          </div>
        </div>
      )
    }
    return this.props.children
  }
}
