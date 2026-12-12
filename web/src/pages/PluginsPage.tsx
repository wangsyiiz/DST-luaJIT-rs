import { useQuery } from '@tanstack/react-query'
import { PlugIcon } from '../components/icons'
import { Badge } from '../components/ui/Badge'
import { Card, CardHeader } from '../components/ui/Card'
import { PageHeader } from '../components/ui/PageHeader'
import { EmptyState, ErrorBanner } from '../components/ui/State'
import { api } from '../lib/api/endpoints'
import { describeError } from '../lib/api/client'

export function PluginsPage() {
  const plugins = useQuery({
    queryKey: ['plugins'],
    queryFn: ({ signal }) => api.plugins(signal),
  })
  const names = plugins.data?.plugins ?? []

  return (
    <div className="flex h-full flex-col">
      <PageHeader
        eyebrow="Plugins"
        title="插件"
        description="控制台插件入口；v1 只有占位，不做功能。"
        actions={<Badge tone="warn">正在施工</Badge>}
      />
      <div className="scroll-slim min-h-0 flex-1 overflow-y-auto p-4">
        <div className="mx-auto flex max-w-3xl flex-col gap-3">
          {plugins.error ? (
            <ErrorBanner
              message={describeError(plugins.error)}
              onRetry={() => void plugins.refetch()}
            />
          ) : null}
          <Card enterIndex={0} className="overflow-hidden">
            <CardHeader
              title={
                <span className="inline-flex items-center gap-2">
                  <PlugIcon size={15} className="text-faint" />
                  插件
                </span>
              }
              subtitle="GET /api/plugins → {plugins:[]}"
              aside={<Badge tone="neutral">{names.length} 个已注册</Badge>}
            />
            {names.length > 0 ? (
              <ul className="divide-y divide-line">
                {names.map((name) => (
                  <li key={name} className="px-3.5 py-2 font-mono text-sm text-ink">
                    {name}
                  </li>
                ))}
              </ul>
            ) : (
              <EmptyState
                icon={<PlugIcon size={40} />}
                title="插件页正在施工"
                description="将来插件从这里挂载。当前后端 v1 返回空的 plugins 列表；路由约定是 /api/plugins/<name>/...。"
              />
            )}
          </Card>
        </div>
      </div>
    </div>
  )
}
