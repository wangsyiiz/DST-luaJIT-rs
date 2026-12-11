import { UsersIcon } from '../../components/icons'
import { Card, CardHeader } from '../../components/ui/Card'

/** 17g 只留位置；真实玩家/物品交互按 17h 契约后续接入。 */
export function RoleConsole() {
  return (
    <Card className="flex h-full min-h-[160px] flex-col overflow-hidden">
      <CardHeader
        title={
          <span className="inline-flex items-center gap-2">
            <UsersIcon size={15} className="text-faint" />
            角色控制台
          </span>
        }
        subtitle="正在接入"
      />
      <div className="grid min-h-0 flex-1 place-items-center px-4 py-6 text-center">
        <p className="text-sm text-faint">角色控制台 · 正在接入</p>
      </div>
    </Card>
  )
}
