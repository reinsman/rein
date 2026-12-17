import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from 'react'
import { Tooltip } from '@mui/material'
import {
  AtSign,
  CircleAlert,
  CircleArrowRight,
  CircleCheck,
  CirclePause,
  Clock3,
  LoaderCircle,
  MessageCircleQuestion,
} from 'lucide-react'
import { preferencesService } from '../services/preferences'
import { taskExecution } from '../services/workflow'
import type { AppData } from '../types'
import { ChatMentionContext, mentionsUser, runMentionKey, useMentionReads } from './chatMentions'

const priority = [
  'waiting',
  'running',
  'failed',
  'ready',
  'completed',
  'paused',
  'pending',
] as const
type Status = (typeof priority)[number]
type Scope = `${'task' | 'spec' | 'requirement'}:${string}`
type Notice = { key: string; origin: Scope; status: Status; detail?: string | null }

const statusDisplay = {
  waiting: { label: '需要你回复', icon: MessageCircleQuestion },
  running: { label: '运行中', icon: LoaderCircle },
  failed: { label: '执行异常', icon: CircleAlert },
  paused: { label: '已停止或暂停', icon: CirclePause },
  pending: { label: '待开始', icon: Clock3 },
  completed: { label: 'Spec 已完成', icon: CircleCheck },
  ready: { label: '可进入下一阶段', icon: CircleArrowRight },
}

function requiresDismissal(status: Status) {
  return status === 'waiting' || status === 'paused' || status === 'failed'
}

function collectNotices({ workflow }: AppData) {
  const byScope = new Map<Scope, Notice[]>()
  const keys = new Set<string>()
  function add(
    origin: Scope,
    status: Status,
    stamp: unknown,
    scopes: Scope[] = [],
    detail?: string | null,
  ) {
    const key = JSON.stringify([origin, status, stamp])
    if (keys.has(key)) return
    keys.add(key)
    const notice = { key, origin, status, detail }
    for (const scope of [origin, ...scopes]) {
      const group = byScope.get(scope)
      if (group) group.push(notice)
      else byScope.set(scope, [notice])
    }
  }

  const specs = new Map(workflow?.spec_index?.map((spec) => [spec.id, spec]))
  for (const queue of workflow?.task_index ?? []) {
    const spec = queue.spec_id ? specs.get(queue.spec_id) : undefined
    const execution = taskExecution(queue)
    const failure =
      queue.error ||
      (queue.result?.outcome === 'failed' && (!queue.spec_id || spec?.round === queue.round)
        ? queue.result.summary || '验收未通过'
        : null)
    const status =
      execution === 'waiting'
        ? 'waiting'
        : execution === 'executing'
          ? 'running'
          : failure
            ? 'failed'
            : queue.paused && !spec?.paused
              ? 'paused'
              : queue.spec_id && queue.status === 'todo' && !queue.paused
                ? 'pending'
                : null
    if (!status) continue
    const scopes: Scope[] = []
    if (queue.spec_id) scopes.push(`spec:${queue.spec_id}`)
    if (status === 'running' || status === 'waiting' || status === 'failed')
      scopes.push(`requirement:${queue.requirement_id}`)
    const interaction = queue.run_id && workflow?.waiting_messages?.[queue.run_id]
    add(
      `task:${queue.id}`,
      status,
      status === 'waiting' ? [queue.attempt, queue.execution_state, interaction] : queue.attempt,
      scopes,
      status === 'failed' ? failure : undefined,
    )
  }

  for (const spec of specs.values()) {
    const scope: Scope = `spec:${spec.id}`
    const runs = workflow?.execution_runs?.[spec.id] ?? []
    const revision = [spec.phase, spec.round, spec.document_run_id]
    for (const run of runs) {
      if (run.state === 'waiting_input' || run.state === 'waiting_approval')
        add(scope, 'waiting', [run.id, run.state, run.interaction_id])
      else if (run.state === 'queued' || run.state === 'dispatched' || run.state === 'running')
        add(scope, 'running', run.id)
      else if (run.state === 'failed') add(scope, 'failed', run.id, [], spec.error)
      else if (run.state === 'cancelled' && !spec.error && !spec.paused)
        add(scope, 'paused', run.id)
    }
    const failed = runs.some((run) => run.state === 'failed')
    if (spec.error && !failed) add(scope, 'failed', [revision, spec.error], [], spec.error)
    if (spec.paused && !spec.error && !failed) add(scope, 'paused', null)
    if (spec.ready_for_next_phase) add(scope, 'ready', revision)
    if (spec.phase === 'complete') add(scope, 'completed', spec.round)
  }
  for (const group of byScope.values())
    group.sort((a, b) => priority.indexOf(a.status) - priority.indexOf(b.status))
  return { byScope, keys }
}

const NoticeContext = createContext<{
  notices: ReturnType<typeof collectNotices>['byScope']
  seen: ReadonlySet<string>
  dismiss: (key: string) => void
} | null>(null)

function playNotificationSound() {
  try {
    const AudioContextClass =
      window.AudioContext ||
      (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext
    if (!AudioContextClass) return
    const ctx = new AudioContextClass()
    const osc = ctx.createOscillator()
    const gain = ctx.createGain()
    osc.type = 'sine'
    osc.frequency.value = 660
    gain.gain.value = 0.06
    osc.connect(gain)
    gain.connect(ctx.destination)
    osc.start()
    osc.stop(ctx.currentTime + 0.14)
    osc.onended = () => void ctx.close()
  } catch {
    // Ignore audio context autoplay restrictions.
  }
}

export function NodeStatusProvider({
  data,
  userName,
  viewedTaskId,
  viewedSpecId,
  notifications,
  children,
}: {
  data: AppData
  userName: string
  viewedTaskId?: string | null
  viewedSpecId?: string
  notifications?: {
    replyNotification: boolean
    doneNotification: boolean
    errorNotification: boolean
    sound: boolean
  }
  children: ReactNode
}) {
  const { byScope, keys } = useMemo(() => collectNotices(data), [data])
  const notifiedKeys = useRef<Set<string> | null>(null)
  useEffect(() => {
    if (!data.workflow?.spec_index || !data.workflow.task_index) return
    if (notifiedKeys.current === null) {
      notifiedKeys.current = new Set(keys)
      return
    }
    if (!notifications) return
    const fresh: Notice[] = []
    for (const list of byScope.values()) {
      for (const notice of list) {
        if (notifiedKeys.current.has(notice.key)) continue
        notifiedKeys.current.add(notice.key)
        const enabled =
          (notice.status === 'waiting' && notifications.replyNotification) ||
          (notice.status === 'failed' && notifications.errorNotification) ||
          (notice.status === 'completed' && notifications.doneNotification)
        if (enabled) fresh.push(notice)
      }
    }
    if (!fresh.length) return
    if (notifications.sound) playNotificationSound()
    if (typeof Notification !== 'undefined' && Notification.permission === 'granted') {
      const first = fresh[0]
      const title = `Rein · ${statusDisplay[first.status].label}`
      const body = first.detail || `有 ${fresh.length} 条新的任务或 Spec 状态更新。`
      try {
        new Notification(title, { body })
      } catch {
        // Ignore browser notification errors in restricted contexts.
      }
    }
  }, [byScope, data.workflow, keys, notifications])
  const [seen, setSeen] = useState(
    () =>
      new Set(
        [...preferencesService.readNodeNotices()].filter((key) => !key.startsWith('mention:')),
      ),
  )
  const dismiss = useCallback((key: string) => {
    setSeen((previous) => (previous.has(key) ? previous : new Set(previous).add(key)))
  }, [])
  const {
    seen: readMentions,
    observed,
    markRead,
  } = useMentionReads(data.workflow?.read_chat_mentions, data.workflow?.mention_requirements)
  const agents = useMemo(() => new Set(data.agents.map((agent) => agent.name)), [data.agents])
  const unreadScopes = useMemo(() => {
    const unread = new Set<string>()
    for (const message of data.workflow?.task_mentions ?? []) {
      if (
        !readMentions.has(message.key) &&
        message.names.some((name) => mentionsUser(name, userName))
      ) {
        unread.add(message.requirement_id)
        if (message.spec_id) unread.add(message.spec_id)
      }
    }
    for (const [scope, mentions] of Object.entries(data.workflow?.chat_mentions ?? {})) {
      if (
        mentions.some(
          (mention) =>
            !readMentions.has(runMentionKey(mention.run_id, mention.item_id)) &&
            mention.names.some((name) => mentionsUser(name, userName)),
        )
      )
        unread.add(scope)
    }
    return unread
  }, [data.workflow, readMentions, userName])
  useEffect(() => {
    // Both status indexes must arrive before pruning persisted dismissals.
    if (!data.workflow?.spec_index || !data.workflow.task_index) return
    function syncSeen() {
      const viewed: Scope[] = []
      if (!document.hidden) {
        if (viewedTaskId) viewed.push(`task:${viewedTaskId}`)
        if (viewedSpecId) viewed.push(`spec:${viewedSpecId}`)
      }
      setSeen((previous) => {
        const next = new Set([...previous].filter((key) => keys.has(key)))
        for (const scope of viewed) {
          for (const notice of byScope.get(scope) ?? []) {
            if (notice.origin === scope && !requiresDismissal(notice.status)) next.add(notice.key)
          }
        }
        return previous.size === next.size && [...next].every((key) => previous.has(key))
          ? previous
          : next
      })
    }
    syncSeen()
    document.addEventListener('visibilitychange', syncSeen)
    return () => document.removeEventListener('visibilitychange', syncSeen)
  }, [byScope, data.workflow, keys, viewedSpecId, viewedTaskId])
  useEffect(() => preferencesService.saveNodeNotices(seen), [seen])

  return (
    <NoticeContext
      value={{
        notices: byScope,
        seen,
        dismiss,
      }}
    >
      <ChatMentionContext value={{ userName, agents, unreadScopes, seen: observed, markRead }}>
        {children}
      </ChatMentionContext>
    </NoticeContext>
  )
}

export function NodeMention({ id }: { id: string }) {
  if (!useContext(ChatMentionContext)?.unreadScopes.has(id)) return null
  return (
    <Tooltip title="有未读消息提到你">
      <span className="node-mention icon" role="img" aria-label="有未读消息提到你">
        <AtSign size={14} strokeWidth={1.75} aria-hidden="true" />
      </span>
    </Tooltip>
  )
}

export function NodeStatus({
  requirementId,
  specId,
  taskId,
  source = false,
}: {
  requirementId?: string
  specId?: string
  taskId?: string
  source?: boolean
}) {
  const context = useContext(NoticeContext)
  if (!context) return null
  const scope: Scope = taskId
    ? `task:${taskId}`
    : specId
      ? `spec:${specId}`
      : `requirement:${requirementId}`
  const items = context.notices.get(scope)
  const available = (notice: Notice) => !context.seen.has(notice.key)
  const own = source && items?.find((notice) => notice.origin === scope && available(notice))
  const notice = own || items?.find(available)
  if (!notice) return null

  const { key, status, detail } = notice
  const { label, icon: StatusIcon } = statusDisplay[status]
  const icon = (
    <StatusIcon
      size={14}
      strokeWidth={1.75}
      className={status === 'running' ? 'spin' : undefined}
      aria-hidden="true"
    />
  )
  const className = `node-status node-status-${status}`
  return own && requiresDismissal(status) ? (
    <Tooltip
      title={detail ? `${label}：${detail} · 点击消除提示` : `${label} · 点击消除提示`}
      describeChild
    >
      <button
        type="button"
        className={`${className} node-status-dismiss`}
        aria-label={`消除${label}提示`}
        data-state={status}
        onClick={() => context.dismiss(key)}
      >
        {icon}
      </button>
    </Tooltip>
  ) : (
    <Tooltip title={detail || label}>
      <span className={className} role="img" aria-label={label} data-state={status}>
        {icon}
      </span>
    </Tooltip>
  )
}
