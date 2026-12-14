import { useMemo, useRef, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useStateQuery } from '../../app/queries'
import { useEffects } from '../../app/effects'
import { AlertIcon, PlayIcon, RefreshIcon, StopIcon, UsersIcon } from '../../components/icons'
import { useTheme } from '../../app/theme-context'
import { useMediaQuery } from '../../lib/useMediaQuery'
import { Badge } from '../../components/ui/Badge'
import { Button, IconButton } from '../../components/ui/Button'
import { Card } from '../../components/ui/Card'
import { Dialog } from '../../components/ui/Dialog'
import { TextInput, Toggle } from '../../components/ui/Field'
import { EmptyState, LoadingBlock, SkeletonRows } from '../../components/ui/State'
import { Spinner } from '../../components/ui/Spinner'
import { ToastOnChange } from '../../components/ui/ToastOnChange'
import { toast } from '../../components/ui/toast'
import { ApiError, describeError } from '../../lib/api/client'
import { api } from '../../lib/api/endpoints'
import type { GiveResponse, Item, Player } from '../../lib/api/types'
import { cn } from '../../lib/format'
import { iconUrl, itemInitial } from './itemIcon'
import SwipeRow from '../../components/rb/SwipeRow/SwipeRow'

/** 发物品的单一入口；以后命令模板变化只改这里。 */
async function giveItem(userid: string, shard: string, prefab: string, count = 1) {
  return api.giveItem({ userid, shard, prefab, count })
}

function statusMessage(error: unknown): string {
  const message = describeError(error)
  return error instanceof ApiError ? `${error.status} · ${message}` : message
}

export function RoleConsole({
  enterIndex = 0,
  className,
}: {
  enterIndex?: number
  className?: string
}) {
  const queryClient = useQueryClient()
  const theme = useTheme()
  const effects = useEffects()
  const desktop = useMediaQuery('(min-width: 901px)')
  const state = useStateQuery()
  const running = state.data?.running ?? false
  const [autoRefresh, setAutoRefresh] = useState(true)
  const [itemPlayer, setItemPlayer] = useState<Player | null>(null)
  const [kickTarget, setKickTarget] = useState<Player | null>(null)
  const [itemSearch, setItemSearch] = useState('')
  const [giveError, setGiveError] = useState<string | null>(null)
  const [kickError, setKickError] = useState<string | null>(null)
  const playersRefreshRef = useRef(false)
  const [playersRefreshing, setPlayersRefreshing] = useState(false)

  const playersQuery = useQuery({
    queryKey: ['players'],
    queryFn: ({ signal }) => api.players(signal),
    enabled: running,
    retry: false,
    refetchInterval: autoRefresh && running ? 15000 : false,
  })
  const itemsQuery = useQuery({
    queryKey: ['items'],
    queryFn: ({ signal }) => api.items(signal),
    enabled: itemPlayer !== null,
    staleTime: Infinity,
    gcTime: Infinity,
    retry: false,
  })

  async function requestPlayersRefresh() {
    if (!running || playersRefreshRef.current) return
    playersRefreshRef.current = true
    setPlayersRefreshing(true)
    try {
      await playersQuery.refetch()
    } catch {
      // 查询错误由玩家列表的空态展示。
    } finally {
      playersRefreshRef.current = false
      setPlayersRefreshing(false)
    }
  }

  const give = useMutation({
    mutationFn: (input: { player: Player; prefab: string }) =>
      giveItem(input.player.userid, input.player.shard, input.prefab, 1),
    onSuccess: (result) => {
      setGiveError(null)
      toast.success(giveText(result, itemPlayer?.name ?? result.userid))
    },
    onError: (error) => {
      const message = statusMessage(error)
      setGiveError(message)
      toast.error(message)
    },
  })

  const kick = useMutation({
    mutationFn: (player: Player) =>
      api.kickPlayer({ userid: player.userid, shard: player.shard }),
    onSuccess: async (result) => {
      const name = kickTarget?.name ?? result.userid
      setKickTarget(null)
      setKickError(null)
      toast.success(
        result.result === 'OK'
          ? `已踢出 ${name}（${result.shard}）`
          : `玩家不在世界（${result.shard}）`,
      )
      await queryClient.invalidateQueries({ queryKey: ['players'] })
    },
    onError: (error) => {
      const message = statusMessage(error)
      setKickError(message)
      toast.error(message)
    },
  })

  const covered = playersQuery.data?.shards ?? []
  const players = playersQuery.data?.players ?? []
  const errors = playersQuery.data?.errors ?? []
  const filteredItems = useMemo(() => {
    const query = itemSearch.trim().toLowerCase()
    return (itemsQuery.data?.items ?? []).filter(
      (item) =>
        !query ||
        item.name_zh.toLowerCase().includes(query) ||
        item.name_en.toLowerCase().includes(query) ||
        item.prefab.toLowerCase().includes(query),
    )
  }, [itemsQuery.data, itemSearch])

  const playerError =
    playersQuery.error === null || playersQuery.error === undefined
      ? null
      : playersQuery.error instanceof ApiError && playersQuery.error.status === 409
        ? 'console 通道未就绪'
        : playersQuery.error instanceof ApiError && playersQuery.error.status === 504
          ? '专服未在 3 秒内回执'
          : '玩家列表读取失败'
  const accent = theme.mode === 'dark' ? '#dedede' : '#171717'
  const danger = '#c0242c'

  return (
    <Card
      enterIndex={enterIndex}
      className={cn('flex h-full min-h-0 min-w-0 flex-col overflow-hidden', className)}
    >
      <div className="border-b border-line px-2.5 py-2">
        <div className="flex items-center gap-1.5">
          <UsersIcon size={14} className="shrink-0 text-faint" />
          <h2 className="truncate text-sm font-semibold text-ink">角色控制台</h2>
          <label className="ml-auto flex items-center gap-1 text-[10px] text-faint">
            <Toggle
              checked={autoRefresh}
              onChange={setAutoRefresh}
              label="自动刷新玩家列表"
            />
            自动
          </label>
          <IconButton
            label="刷新玩家列表"
            className="size-7"
            onClick={() => void requestPlayersRefresh()}
            disabled={!running || playersRefreshing}
          >
            {playersRefreshing ? <Spinner size={12} /> : <RefreshIcon size={12} />}
          </IconButton>
        </div>
        <p className="mt-1 truncate text-[10px] text-faint" title={covered.join(', ')}>
          覆盖：{covered.length > 0 ? covered.join(', ') : '—'}
        </p>
      </div>

      {errors.length > 0 ? (
        <div className="border-b border-warn/30 px-2.5 py-1.5 text-[10px] leading-[1.5] text-warn-text">
          部分 shard 未就绪：{errors.map((item) => `${item.shard}（${item.error}）`).join('；')}
        </div>
      ) : null}

      <div className="scroll-slim min-h-0 flex-1 overflow-y-auto">
        <div aria-live="polite" aria-busy={playersRefreshing}>
        {!running ? (
          <EmptyState
            icon={<UsersIcon size={30} />}
            title="服务未运行"
            description="启动实例后每 5s 自动刷新玩家列表。"
          />
        ) : playersRefreshing ? (
          <div
            key="players-refresh-loading"
            data-players-refresh-loading="1"
            className={cn(effects.motionEnabled && 'animate-fade-in')}
          >
            <SkeletonRows rows={5} animated={effects.motionEnabled} />
          </div>
        ) : playersQuery.isPending ? (
          <LoadingBlock label="读取玩家…" />
        ) : playerError ? (
          <EmptyState
            icon={<AlertIcon size={30} />}
            title={playerError}
            description={describeError(playersQuery.error)}
          />
        ) : players.length === 0 ? (
          <EmptyState
            icon={<UsersIcon size={30} />}
            title={covered.length === 0 ? '没有在跑的 shard' : '当前没有在线玩家'}
            description={
              covered.length === 0
                ? '启动至少一个 shard 后，玩家会出现在这里。'
                : '专服有玩家进入后会自动出现。'
            }
          />
        ) : (
          <div>
            {players.map((player) => (
              <div
                key={`${player.shard}:${player.userid}`}
                className={cn(
                  'border-b border-line px-2.5 py-2 last:border-b-0',
                  !player.onworld && 'opacity-55',
                )}
              >
                {desktop ? (
                  <div className="flex min-w-0 items-center gap-2">
                    <PlayerBody player={player} />
                    <div className="flex shrink-0 gap-1.5">
                      <Button
                        size="sm"
                        variant="secondary"
                        onClick={() => {
                          setItemPlayer(player)
                          setItemSearch('')
                          setGiveError(null)
                        }}
                      >
                        操作
                      </Button>
                      <Button
                        size="sm"
                        variant="danger"
                        onClick={() => {
                          setKickTarget(player)
                          setKickError(null)
                        }}
                      >
                        踢出
                      </Button>
                    </div>
                  </div>
                ) : (
                  <SwipeRow
                    className="rb-swipe-row"
                    actions={[
                      {
                        id: 'operate',
                        label: '操作',
                        icon: <PlayIcon size={16} />,
                        color: accent,
                      },
                      {
                        id: 'kick',
                        label: '踢出',
                        icon: <StopIcon size={16} />,
                        color: danger,
                      },
                    ]}
                    actionColor={accent}
                    rowColor="transparent"
                    drawerColor="var(--surface)"
                    textColor="var(--text)"
                    height={86}
                    radius={10}
                    fullSwipe={false}
                    onAction={(action) => {
                      if (action.id === 'operate') {
                        setItemPlayer(player)
                        setItemSearch('')
                        setGiveError(null)
                      } else {
                        setKickTarget(player)
                        setKickError(null)
                      }
                    }}
                  >
                    <PlayerBody player={player} />
                  </SwipeRow>
                )}
              </div>
            ))}
          </div>
        )}
        </div>
      </div>

      <Dialog
        open={itemPlayer !== null}
        onClose={() => setItemPlayer(null)}
        title={
          itemPlayer
            ? `${itemPlayer.name || itemPlayer.userid} · ${itemPlayer.userid} · ${itemPlayer.shard}`
            : '发物品'
        }
        description="点物品名即发给该玩家；不会直接发送裸 c_give。"
        footer={
          <Button variant="ghost" onClick={() => setItemPlayer(null)}>
            关闭
          </Button>
        }
      >
        <div className="flex flex-col gap-2">
          <ToastOnChange message={giveError} />
          <TextInput
            value={itemSearch}
            placeholder="搜索物品（中文 / English / prefab）"
            onChange={(event) => setItemSearch(event.target.value)}
          />
          {itemsQuery.isPending ? (
            <LoadingBlock label="读取物品目录…" />
          ) : itemsQuery.error ? (
            <ToastOnChange message={describeError(itemsQuery.error)} />
          ) : filteredItems.length === 0 ? (
            <EmptyState
              icon={<AlertIcon size={30} />}
              title="没有匹配的物品"
              description="换个中文名、英文名或 prefab 试试。"
            />
          ) : (
            <div className="scroll-slim grid max-h-[52vh] grid-cols-[repeat(auto-fill,minmax(64px,1fr))] gap-1.5 overflow-y-auto p-0.5">
              {filteredItems.map((item) => (
                <ItemTile
                  key={item.prefab}
                  item={item}
                  disabled={give.isPending}
                  onClick={() => itemPlayer && give.mutate({ player: itemPlayer, prefab: item.prefab })}
                />
              ))}
            </div>
          )}
        </div>
      </Dialog>

      <Dialog
        open={kickTarget !== null}
        onClose={() => {
          if (!kick.isPending) setKickTarget(null)
        }}
        title={`踢出 ${kickTarget?.name || kickTarget?.userid || ''}`}
        description="确认后立即向该玩家所在 shard 发送踢人命令。"
        footer={
          <>
            <Button variant="ghost" onClick={() => setKickTarget(null)} disabled={kick.isPending}>
              取消
            </Button>
            <Button
              variant="danger"
              loading={kick.isPending}
              onClick={() => kickTarget && kick.mutate(kickTarget)}
            >
              确认踢出
            </Button>
          </>
        }
      >
        <div className="flex flex-col gap-2">
          <ToastOnChange message={kickError} />
          <p className="text-sm text-muted">
            玩家：<span className="text-ink">{kickTarget?.name || '—'}</span>
          </p>
          <p className="font-mono text-sm text-ink">{kickTarget?.userid}</p>
          <p className="text-sm text-faint">
            shard：<span className="font-mono">{kickTarget?.shard}</span>
          </p>
        </div>
      </Dialog>
    </Card>
  )
}

function PlayerBody({ player }: { player: Player }) {
  return (
    <div className="flex min-w-0 flex-1 items-center justify-between gap-1.5">
      <span
        className="min-w-0 flex-1 truncate text-sm font-semibold text-ink"
        title={player.name || player.userid}
      >
        {player.name || player.userid}
      </span>
      <span
        className="min-w-0 max-w-[45%] truncate font-mono text-[10px] text-faint"
        title={player.userid}
      >
        {player.userid}
      </span>
      <span className="shrink-0 rounded border border-line px-1 text-[10px] whitespace-nowrap text-muted">
        {player.prefab}
      </span>
      <span
        className={cn(
          'shrink-0 text-[10px] whitespace-nowrap',
          player.onworld ? 'text-success-text' : 'text-faint',
        )}
      >
        {player.onworld ? 'onworld' : 'offworld'}
      </span>
      {player.admin ? (
        <Badge tone="warn" className="shrink-0">
          ADMIN
        </Badge>
      ) : null}
      <Badge tone="info" className="shrink-0">
        {player.shard}
      </Badge>
    </div>
  )
}

function ItemTile({
  item,
  disabled,
  onClick,
}: {
  item: Item
  disabled: boolean
  onClick: () => void
}) {
  const [broken, setBroken] = useState(false)
  const url = iconUrl(item)
  return (
    <button
      type="button"
      disabled={disabled}
      onClick={onClick}
      title={`${item.name_en} / ${item.prefab}`}
      className="rb-item-tile group flex min-w-0 flex-col items-center gap-1 rounded-lg border border-line p-1.5 text-center transition-colors hover:bg-hover/25 disabled:cursor-not-allowed disabled:opacity-50"
    >
      {url && !broken ? (
        <img
          src={url}
          alt=""
          className="size-10 rounded border border-line object-cover"
          onError={() => setBroken(true)}
        />
      ) : (
        <span className="grid size-10 place-items-center rounded border border-line text-xs font-semibold text-muted">
          {itemInitial(item)}
        </span>
      )}
      <span className="w-full truncate text-[10px] text-muted group-hover:text-ink">
        {item.name_zh || item.name_en || item.prefab}
      </span>
    </button>
  )
}

function giveText(result: GiveResponse, name: string): string {
  if (result.result === 'OK') return `已发给 ${name}（${result.shard}）`
  if (result.result.startsWith('PARTIAL ')) {
    return `部分成功 ${result.result.slice('PARTIAL '.length)}（${result.shard}）`
  }
  switch (result.result) {
    case 'ERR_PLAYER':
      return `玩家不在世界（${result.shard}）`
    case 'ERR_PREFAB':
      return `物品不存在（${result.shard}）`
    case 'ERR_NOT_ITEM':
      return `不是可拾取物品（${result.shard}）`
    case 'ERR_FULL':
      return `背包满了，物品没给进去（${result.shard}）`
    default:
      return `${result.result}（${result.shard}）`
  }
}
