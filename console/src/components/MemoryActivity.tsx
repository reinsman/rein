import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { ChevronRight } from 'lucide-react'
import type { Agent, AppData } from '../types'
import { localService, terminalRun, toUpdate, type RunUpdate } from '../services/localService'
import { sseHub } from '../services/sseHub'
import { taskMessagePreview } from '../services/workflow'
import { formatChatTime } from './chatTime'

type TimelineFilter = 'all' | 'handoff' | 'error'
type TimelineKind = 'dispatch' | 'reply' | 'agent_update' | 'subsession' | 'error'
type StatusTone = 'teal' | 'green' | 'amber' | 'red' | 'muted'

interface TimelineEntry {
  id: string
  parentId?: string
  kind: TimelineKind
  lane: number
  createdAt: number
  title: string
  taskId?: string
  taskTitle?: string
  subLabel?: string
  body?: string
  statusText?: string
  statusTone: StatusTone
  durationLabel?: string
  iconHref?: string
  initial: string
  subBadge?: string
  subItems?: string[]
  isWaiting?: boolean
}

interface RowMetric {
  id: string
  y: number
  height: number
}

const LANE_X = [20, 54, 82] as const
const SVG_WIDTH = 96
const TRUNK_COLOR = '#E08B67'
const PEER_COLOR = '#14B8A6'
const SUB_COLOR = '#64748B'
const ERROR_COLOR = '#EF4444'
const ACTIVE_COLOR = '#22C55E'

const taskActivities = new Map([
  ['started', { label: '开始执行', tone: 'teal' as StatusTone }],
  ['waiting', { label: '等待处理', tone: 'amber' as StatusTone }],
  ['completed', { label: '执行结果', tone: 'teal' as StatusTone }],
  ['stopped', { label: '执行停止', tone: 'muted' as StatusTone }],
  ['dispatch_failed', { label: '启动失败', tone: 'red' as StatusTone }],
])

const activityLimit = 50

function formatDurationShort(ms: number): string {
  const sec = Math.max(0, Math.round(ms / 1000))
  if (sec < 60) return `${sec} 秒`
  const min = Math.floor(sec / 60)
  const rem = sec % 60
  if (min < 60) return rem > 0 ? `${min}分${rem}秒` : `${min} 分钟`
  const hr = Math.floor(min / 60)
  return `${hr} 小时`
}

function mergeRunRecord(existing: RunUpdate | undefined, incoming: RunUpdate): RunUpdate {
  if (!existing) return incoming
  const newer = BigInt(incoming.version) >= BigInt(existing.version)
  const sameAttempt = existing.run.attemptId === incoming.run.attemptId
  if (!sameAttempt && !newer) return existing
  const events = new Map(
    (sameAttempt ? existing.events : []).map((event) => [event.sequence, event]),
  )
  for (const event of incoming.events) events.set(event.sequence, event)
  return {
    ...(newer ? incoming : existing),
    events: [...events.values()].sort((a, b) =>
      BigInt(a.sequence) < BigInt(b.sequence) ? -1 : 1,
    ),
  }
}

function summarizeRun(record: RunUpdate) {
  let answer = ''
  let error = ''
  const toolMap = new Map<string, { name: string; isError: boolean }>()
  for (const event of record.events) {
    if (event.text && !event.text.reasoning && event.text.text) {
      answer = event.text.complete ? event.text.text : answer + event.text.text
    }
    if (event.tool) {
      const prev = toolMap.get(event.tool.callId)
      toolMap.set(event.tool.callId, {
        name: event.tool.name || prev?.name || '命令',
        isError: event.tool.isError || Boolean(prev?.isError),
      })
    }
    if (event.error?.message && !error) {
      error = event.error.message
    }
  }
  const tools = [...toolMap.values()].map((t) => (t.isError ? `${t.name}（失败）` : t.name))
  const cleanAnswer = answer.replace(/\s+/g, ' ').trim()
  const cleanError = error.replace(/^error:/i, '').trim()
  return { answer: cleanAnswer, error: cleanError, tools }
}

function agentIcon(agent?: Agent) {
  return agent ? `/providers/${agent.provider}.svg` : undefined
}

export function MemoryActivity({
  agentId,
  data,
  onTask,
}: {
  agentId: string
  data: AppData
  onTask: (id: string) => void
}) {
  const [filter, setFilter] = useState<TimelineFilter>('all')
  const [expandedSubs, setExpandedSubs] = useState<Record<string, boolean>>({})
  const [highlightedId, setHighlightedId] = useState<string | null>(null)
  const [metrics, setMetrics] = useState<RowMetric[]>([])
  const [totalHeight, setTotalHeight] = useState(240)
  const [runsState, setRunsState] = useState<{ agentId: string; runs: RunUpdate[] }>({
    agentId: '',
    runs: [],
  })

  const containerRef = useRef<HTMLDivElement | null>(null)
  const rowRefs = useRef<Record<string, HTMLLIElement | null>>({})

  useEffect(() => {
    let disposed = false
    let activeController: AbortController | undefined
    let hasLoaded = false
    const byId = new Map<string, RunUpdate>()

    function publish() {
      if (!disposed) {
        setRunsState({ agentId, runs: Array.from(byId.values()) })
      }
    }

    async function load() {
      activeController?.abort()
      const controller = new AbortController()
      activeController = controller
      try {
        const first = await localService.history(agentId, '', '', controller.signal)
        if (controller.signal.aborted || disposed) return
        const extraSessions = first.sessions
          .filter((session) => session.id && session.id !== first.session_id)
          .slice(0, 12)
        const extraPages = await Promise.all(
          extraSessions.map((session) =>
            localService
              .history(agentId, session.id, '', controller.signal)
              .catch(() => null),
          ),
        )
        if (controller.signal.aborted || disposed) return
        for (const run of first.runs) {
          byId.set(run.run.id, mergeRunRecord(byId.get(run.run.id), run))
        }
        for (const page of extraPages) {
          if (!page) continue
          for (const run of page.runs) {
            byId.set(run.run.id, mergeRunRecord(byId.get(run.run.id), run))
          }
        }
        hasLoaded = true
        publish()
      } catch {
        if (!controller.signal.aborted && !disposed && !hasLoaded) {
          setRunsState({ agentId, runs: [] })
        }
      }
    }

    void load()
    const unsubscribe = sseHub.subscribeAgent(agentId, {
      onOpen: () => {
        if (hasLoaded && !disposed) void load()
      },
      onUpdate: (rawRecord) => {
        if (disposed) return
        try {
          const record = toUpdate(rawRecord as Parameters<typeof toUpdate>[0])
          byId.set(record.run.id, mergeRunRecord(byId.get(record.run.id), record))
          publish()
        } catch {
          // ignore malformed SSE frame
        }
      },
      onSessionsDeleted: (ids) => {
        if (disposed || ids.length === 0) return
        const deleted = new Set(ids)
        let changed = false
        for (const [runId, record] of byId) {
          if (deleted.has(record.run.sessionId)) {
            byId.delete(runId)
            changed = true
          }
        }
        if (changed) publish()
      },
    })

    return () => {
      disposed = true
      activeController?.abort()
      unsubscribe()
    }
  }, [agentId])

  const loadingRuns = runsState.agentId !== agentId
  const runs = useMemo(
    () => (runsState.agentId === agentId ? runsState.runs : []),
    [agentId, runsState],
  )

  const entries = useMemo<TimelineEntry[]>(() => {
    const agent = data.agents.find((item) => item.id === agentId)
    const iconHref = agentIcon(agent)
    const initial = agent?.name?.[0] ?? agentId[0] ?? 'A'
    const tasks = new Map(data.tasks.map((task) => [task.id, task]))
    const requirements = new Map(data.requirements.map((req) => [req.id, req]))
    const projects = new Map(data.projects.map((project) => [project.id, project]))
    const specs = new Map(data.workflow?.specs.map((spec) => [spec.id, spec]))

    const workflowMessages = (data.workflow?.messages ?? [])
      .filter((message) => message.agent_id === agentId && taskActivities.has(message.kind))
      .slice()
      .sort((a, b) => a.created_at - b.created_at)

    // Pair started -> completed/stopped/dispatch_failed by run_id or task_id
    const startedByRun = new Map<string, (typeof workflowMessages)[number]>()
    const startedByTask = new Map<string, (typeof workflowMessages)[number]>()
    const pairedDuration = new Map<string, string>()
    const parentForMessage = new Map<string, string>()

    for (const message of workflowMessages) {
      if (message.kind === 'started') {
        if (message.run_id) startedByRun.set(message.run_id, message)
        startedByTask.set(message.task_id, message)
      } else if (
        message.kind === 'completed' ||
        message.kind === 'stopped' ||
        message.kind === 'dispatch_failed'
      ) {
        const start =
          (message.run_id ? startedByRun.get(message.run_id) : undefined) ??
          startedByTask.get(message.task_id)
        if (start) {
          parentForMessage.set(message.id, start.id)
          const elapsed = message.created_at - start.created_at
          if (elapsed >= 0) {
            pairedDuration.set(start.id, formatDurationShort(elapsed))
            pairedDuration.set(message.id, formatDurationShort(elapsed))
          }
        }
      }
    }

    const workflowRunIds = new Set(
      workflowMessages.map((message) => message.run_id).filter(Boolean) as string[],
    )
    const resultEntries: TimelineEntry[] = []

    for (const message of workflowMessages) {
      const task = tasks.get(message.task_id)
      const result =
        message.kind === 'completed' &&
        message.run_id &&
        message.run_id === task?.queue?.last_run_id
          ? task.queue.result
          : undefined
      const requirement = requirements.get(message.requirement_id)
      const project = requirement && projects.get(requirement.projectId)
      const spec = message.spec_id && specs.get(message.spec_id)
      const scope = [project?.name, requirement?.title, spec ? spec.title : undefined]
        .filter(Boolean)
        .join(' / ')
      const body =
        task && message.kind === 'started'
          ? ''
          : (result?.summary ?? taskMessagePreview(message, data.workflow).content)
      const duration = pairedDuration.get(message.id)

      let kind: TimelineKind = 'agent_update'
      let lane = 0
      let statusText = taskActivities.get(message.kind)!.label
      let statusTone = taskActivities.get(message.kind)!.tone
      let isWaiting = false

      if (message.kind === 'started') {
        kind = 'dispatch'
        lane = 1
        isWaiting = !pairedDuration.has(message.id)
        statusText = isWaiting ? '开始执行 · 进行中' : '开始执行'
      } else if (message.kind === 'waiting') {
        kind = 'dispatch'
        lane = 1
        isWaiting = true
        statusText = '等待处理'
        statusTone = 'amber'
      } else if (message.kind === 'completed') {
        if (result && result.outcome !== 'passed') {
          kind = 'error'
          lane = 0
          statusText = duration ? `结果未通过 · 用时 ${duration}` : '结果未通过'
          statusTone = 'red'
        } else {
          kind = 'reply'
          lane = 1
          statusText = result
            ? duration
              ? `已完成 · 用时 ${duration}`
              : '已完成'
            : duration
              ? `执行结果 · 用时 ${duration}`
              : '执行结果'
          statusTone = result ? 'green' : 'teal'
        }
      } else if (message.kind === 'dispatch_failed') {
        kind = 'error'
        lane = 0
        statusText = '启动失败'
        statusTone = 'red'
      } else if (message.kind === 'stopped') {
        kind = 'agent_update'
        lane = 0
        statusText = '执行停止'
        statusTone = 'muted'
      }

      resultEntries.push({
        id: message.id,
        parentId: parentForMessage.get(message.id),
        kind,
        lane,
        createdAt: message.created_at,
        title: task ? task.title : '任务记录',
        taskId: task?.id,
        taskTitle: task?.title,
        subLabel: scope || undefined,
        body: body || undefined,
        statusText,
        statusTone,
        durationLabel: kind === 'dispatch' ? duration : undefined,
        iconHref,
        initial,
        isWaiting,
      })
    }

    // Add the agent's private chat runs (excluding runs already covered by workflow task messages)
    for (const record of runs) {
      if (workflowRunIds.has(record.run.id)) continue
      if (record.prompt.startsWith('REIN SPEC TASK UPDATE\n')) continue
      const createdAt = Date.parse(record.created_at)
      if (!Number.isFinite(createdAt)) continue
      const done = terminalRun(record.run)
      const failed = record.run.state === 'RUN_STATE_FAILED'
      const waiting = ['RUN_STATE_WAITING_APPROVAL', 'RUN_STATE_WAITING_INPUT'].includes(
        record.run.state,
      )
      const elapsedMs =
        record.run.finishedAt && record.run.finishedAt >= createdAt
          ? record.run.finishedAt - createdAt
          : undefined
      const duration = elapsedMs !== undefined ? formatDurationShort(elapsedMs) : undefined
      const { answer, error, tools } = summarizeRun(record)

      const kind: TimelineKind = failed
        ? 'error'
        : tools.length > 0
          ? 'subsession'
          : 'agent_update'
      const statusTone: StatusTone = failed
        ? 'red'
        : waiting
          ? 'amber'
          : !done
            ? 'green'
            : 'teal'
      const statusText = failed
        ? duration
          ? `执行失败 · 用时 ${duration}`
          : '执行失败'
        : waiting
          ? '等待确认'
          : !done
            ? '执行中'
            : duration
              ? `已完成 · 用时 ${duration}`
              : '已完成'

      resultEntries.push({
        id: `run:${record.run.id}`,
        kind,
        lane: kind === 'subsession' ? 2 : 0,
        createdAt: record.run.finishedAt ?? createdAt,
        title: record.prompt.trim().slice(0, 60) || '私聊对话',
        subLabel: agent ? `${agent.name} · 私聊` : '私聊',
        body: (failed ? error || answer : answer) || undefined,
        statusText,
        statusTone,
        durationLabel: duration,
        iconHref,
        initial,
        subBadge: tools.length > 0 ? `+${tools.length}` : undefined,
        subItems: tools.length > 0 ? tools : undefined,
      })
    }

    return resultEntries
      .sort((a, b) => b.createdAt - a.createdAt)
      .slice(0, activityLimit)
  }, [agentId, data, runs])

  const counts = useMemo(() => {
    const handoff = entries.filter((e) => e.kind === 'dispatch' || e.kind === 'reply').length
    const error = entries.filter((e) => e.kind === 'error').length
    return { all: entries.length, handoff, error }
  }, [entries])

  const filtered = useMemo(() => {
    if (filter === 'handoff') {
      return entries.filter((e) => e.kind === 'dispatch' || e.kind === 'reply')
    }
    if (filter === 'error') {
      return entries.filter((e) => e.kind === 'error')
    }
    return entries
  }, [entries, filter])

  useLayoutEffect(() => {
    const measure = () => {
      const container = containerRef.current
      if (!container) return
      const cRect = container.getBoundingClientRect()
      const next: RowMetric[] = []
      for (const evt of filtered) {
        const el = rowRefs.current[evt.id]
        if (!el) continue
        const r = el.getBoundingClientRect()
        next.push({
          id: evt.id,
          y: r.top - cRect.top + 22,
          height: r.height,
        })
      }
      setMetrics(next)
      setTotalHeight(Math.max(180, container.scrollHeight))
    }
    measure()
    const container = containerRef.current
    if (!container) return
    const ro = new ResizeObserver(() => measure())
    ro.observe(container)
    return () => ro.disconnect()
  }, [filtered, expandedSubs])

  const metricById = useMemo(() => {
    const map = new Map<string, RowMetric>()
    for (const m of metrics) map.set(m.id, m)
    return map
  }, [metrics])

  const replyByParentId = useMemo(() => {
    const map = new Map<string, TimelineEntry>()
    for (const evt of filtered) {
      if (evt.kind === 'reply' && evt.parentId) {
        map.set(evt.parentId, evt)
      }
    }
    return map
  }, [filtered])

  const jumpToParent = (parentId?: string) => {
    if (!parentId) return
    setFilter('all')
    setHighlightedId(parentId)
    window.setTimeout(() => {
      rowRefs.current[parentId]?.scrollIntoView({ behavior: 'smooth', block: 'center' })
    }, 40)
    window.setTimeout(() => setHighlightedId(null), 1800)
  }

  const lastMetricY = metrics.length > 0 ? metrics[metrics.length - 1].y : totalHeight - 20

  return (
    <div className="branch-timeline">
      {data.workflowError && (
        <p className="memory-status" role="status">
          无法更新任务活动，请刷新重试。
        </p>
      )}
      {entries.length > 0 && (
        <div className="branch-timeline-filters" role="group" aria-label="筛选时间线事件">
          {(
            [
              ['all', '全部', counts.all],
              ['handoff', '互发', counts.handoff],
              ['error', '出错', counts.error],
            ] as [TimelineFilter, string, number][]
          ).map(([key, label, count]) => (
            <button
              key={key}
              type="button"
              aria-pressed={filter === key}
              className={`branch-filter-btn${filter === key ? ' is-active' : ''}`}
              onClick={() => setFilter(key)}
            >
              <span>{label}</span>
              <span className={`branch-filter-count${key === 'error' && count > 0 ? ' is-error' : ''}`}>
                {count}
              </span>
            </button>
          ))}
        </div>
      )}

      {filtered.length > 0 ? (
        <div ref={containerRef} className="branch-timeline-canvas">
          <svg
            width={SVG_WIDTH}
            height={totalHeight}
            viewBox={`0 0 ${SVG_WIDTH} ${totalHeight}`}
            className="branch-timeline-svg"
            aria-hidden="true"
          >
            {/* Main coral trunk line: solid to last node, dashed tail below */}
            <line
              x1={LANE_X[0]}
              y1={0}
              x2={LANE_X[0]}
              y2={lastMetricY}
              stroke={TRUNK_COLOR}
              strokeWidth="2"
            />
            <line
              x1={LANE_X[0]}
              y1={lastMetricY}
              x2={LANE_X[0]}
              y2={totalHeight}
              stroke={TRUNK_COLOR}
              strokeWidth="2"
              strokeDasharray="3 4"
            />

            {filtered.map((evt, idx) => {
              const m = metricById.get(evt.id)
              if (!m) return null
              const targetX = LANE_X[Math.min(2, Math.max(1, evt.lane))]

              if (evt.kind === 'dispatch') {
                const replyEvt = replyByParentId.get(evt.id)
                const replyMetric = replyEvt ? metricById.get(replyEvt.id) : undefined
                // Newest-first: reply sits ABOVE dispatch (replyMetric.y < m.y)
                const goesUp = replyMetric ? replyMetric.y < m.y : true
                const forkY = goesUp
                  ? replyMetric
                    ? Math.max(m.y - 28, replyMetric.y + 18)
                    : Math.max(12, m.y - 28)
                  : Math.min(totalHeight - 12, m.y + 28)
                const branchEndY = replyMetric
                  ? goesUp
                    ? replyMetric.y + 16
                    : replyMetric.y - 16
                  : evt.isWaiting
                    ? 8
                    : Math.max(8, forkY - 18)
                const railTop = Math.min(forkY, branchEndY)
                const railBottom = Math.max(forkY, branchEndY)
                const midY = (railTop + railBottom) / 2

                return (
                  <g key={`svg-${evt.id}`}>
                    <path
                      d={`M ${LANE_X[0]} ${m.y} C ${LANE_X[0]} ${goesUp ? m.y - 16 : m.y + 16}, ${targetX} ${goesUp ? m.y - 6 : m.y + 6}, ${targetX} ${forkY}`}
                      fill="none"
                      stroke={PEER_COLOR}
                      strokeWidth="1.8"
                    />
                    <line
                      x1={targetX}
                      y1={forkY}
                      x2={targetX}
                      y2={branchEndY}
                      stroke={PEER_COLOR}
                      strokeWidth="1.7"
                      strokeDasharray={evt.isWaiting ? '4 4' : undefined}
                      strokeOpacity={evt.isWaiting ? 0.75 : 1}
                    />
                    {railBottom - railTop > 22 && (
                      <path
                        d={
                          goesUp
                            ? `M ${targetX - 3.5} ${midY + 2} L ${targetX} ${midY - 2.5} L ${targetX + 3.5} ${midY + 2}`
                            : `M ${targetX - 3.5} ${midY - 2} L ${targetX} ${midY + 2.5} L ${targetX + 3.5} ${midY - 2}`
                        }
                        fill="none"
                        stroke={PEER_COLOR}
                        strokeWidth="1.5"
                        strokeLinecap="round"
                      />
                    )}
                    <circle
                      cx={LANE_X[0]}
                      cy={m.y}
                      r="4.2"
                      fill="#ffffff"
                      stroke={PEER_COLOR}
                      strokeWidth="1.8"
                    />
                    {evt.durationLabel && (
                      <g transform={`translate(${(LANE_X[0] + targetX) / 2 - 20}, ${m.y - 26})`}>
                        <rect
                          width="42"
                          height="16"
                          rx="8"
                          fill="#ffffff"
                          stroke={PEER_COLOR}
                          strokeWidth="1.2"
                        />
                        <text
                          x="21"
                          y="11"
                          textAnchor="middle"
                          fill="#0f766e"
                          fontSize="9.5"
                          fontWeight="500"
                        >
                          {evt.durationLabel}
                        </text>
                      </g>
                    )}
                    <g transform={`translate(${targetX - 10}, ${forkY - 10})`}>
                      <circle
                        cx="10"
                        cy="10"
                        r="10"
                        fill="#ffffff"
                        stroke="rgba(20,184,166,0.6)"
                        strokeWidth="1.5"
                      />
                      {evt.iconHref ? (
                        <image href={evt.iconHref} x="3.5" y="3.5" width="13" height="13" />
                      ) : (
                        <text
                          x="10"
                          y="13.5"
                          textAnchor="middle"
                          fill="#0f766e"
                          fontSize="9.5"
                          fontWeight="600"
                        >
                          {evt.initial}
                        </text>
                      )}
                    </g>
                  </g>
                )
              }

              if (evt.kind === 'reply') {
                const fromX = LANE_X[1]
                return (
                  <g key={`svg-${evt.id}`}>
                    <path
                      d={`M ${fromX} ${m.y + 18} C ${fromX} ${m.y}, ${LANE_X[0]} ${m.y + 10}, ${LANE_X[0]} ${m.y}`}
                      fill="none"
                      stroke={PEER_COLOR}
                      strokeWidth="1.8"
                    />
                    <circle cx={LANE_X[0]} cy={m.y} r="3.8" fill={PEER_COLOR} />
                    <g transform={`translate(${fromX - 10}, ${m.y + 8})`}>
                      <circle
                        cx="10"
                        cy="10"
                        r="10"
                        fill="#ffffff"
                        stroke="rgba(20,184,166,0.6)"
                        strokeWidth="1.5"
                      />
                      {evt.iconHref ? (
                        <image href={evt.iconHref} x="3.5" y="3.5" width="13" height="13" />
                      ) : (
                        <text
                          x="10"
                          y="13.5"
                          textAnchor="middle"
                          fill="#0f766e"
                          fontSize="9.5"
                          fontWeight="600"
                        >
                          {evt.initial}
                        </text>
                      )}
                    </g>
                  </g>
                )
              }

              if (evt.kind === 'subsession') {
                const sx = LANE_X[2]
                return (
                  <g key={`svg-${evt.id}`}>
                    <path
                      d={`M ${LANE_X[0]} ${m.y} C ${LANE_X[0]} ${m.y + 14}, ${sx} ${m.y + 2}, ${sx} ${m.y + 18}`}
                      fill="none"
                      stroke={SUB_COLOR}
                      strokeWidth="1.5"
                      strokeDasharray="3 3"
                    />
                    <line
                      x1={sx}
                      y1={m.y + 18}
                      x2={sx}
                      y2={Math.min(totalHeight - 10, m.y + m.height - 6)}
                      stroke={SUB_COLOR}
                      strokeWidth="1.5"
                      strokeDasharray="3 3"
                    />
                    <circle
                      cx={LANE_X[0]}
                      cy={m.y}
                      r="11"
                      fill="#ffffff"
                      stroke="#cbd5e1"
                      strokeWidth="1.5"
                    />
                    {evt.iconHref ? (
                      <image href={evt.iconHref} x={LANE_X[0] - 6.5} y={m.y - 6.5} width="13" height="13" />
                    ) : (
                      <text
                        x={LANE_X[0]}
                        y={m.y + 3.5}
                        textAnchor="middle"
                        fill="#334155"
                        fontSize="9.5"
                        fontWeight="600"
                      >
                        {evt.initial}
                      </text>
                    )}
                    <circle
                      cx={sx}
                      cy={m.y + 16}
                      r="3.4"
                      fill="#ffffff"
                      stroke={SUB_COLOR}
                      strokeWidth="1.5"
                    />
                  </g>
                )
              }

              if (evt.kind === 'error') {
                return (
                  <g key={`svg-${evt.id}`}>
                    <circle
                      cx={LANE_X[0]}
                      cy={m.y}
                      r="11.5"
                      fill="#ffffff"
                      stroke={ERROR_COLOR}
                      strokeWidth="2.2"
                    />
                    {evt.iconHref ? (
                      <image href={evt.iconHref} x={LANE_X[0] - 6.5} y={m.y - 6.5} width="13" height="13" />
                    ) : (
                      <text
                        x={LANE_X[0]}
                        y={m.y + 3.5}
                        textAnchor="middle"
                        fill={ERROR_COLOR}
                        fontSize="9.5"
                        fontWeight="600"
                      >
                        {evt.initial}
                      </text>
                    )}
                  </g>
                )
              }

              const isLatestRunning = idx === 0 && evt.statusTone === 'green'
              return (
                <g key={`svg-${evt.id}`}>
                  <circle
                    cx={LANE_X[0]}
                    cy={m.y}
                    r="11"
                    fill="#ffffff"
                    stroke={isLatestRunning ? ACTIVE_COLOR : '#cbd5e1'}
                    strokeWidth={isLatestRunning ? '2.4' : '1.5'}
                  />
                  {evt.iconHref ? (
                    <image href={evt.iconHref} x={LANE_X[0] - 6.5} y={m.y - 6.5} width="13" height="13" />
                  ) : (
                    <text
                      x={LANE_X[0]}
                      y={m.y + 3.5}
                      textAnchor="middle"
                      fill="#334155"
                      fontSize="9.5"
                      fontWeight="600"
                    >
                      {evt.initial}
                    </text>
                  )}
                </g>
              )
            })}
          </svg>

          <ol className="branch-timeline-list" role="list" aria-label="任务活动时间线">
            {filtered.map((evt) => {
              const isSubExpanded = !!expandedSubs[evt.id]
              const isHighlighted = highlightedId === evt.id
              const time = new Date(evt.createdAt)
              return (
                <li
                  key={evt.id}
                  ref={(el) => {
                    rowRefs.current[evt.id] = el
                  }}
                  className={`branch-timeline-row${isHighlighted ? ' is-highlighted' : ''}`}
                  data-tone={evt.statusTone}
                >
                  {evt.kind === 'subsession' && evt.subBadge && (
                    <button
                      type="button"
                      className="branch-sub-pill"
                      style={{ left: `${LANE_X[2] - 13}px`, top: '34px' }}
                      title="点击展开/收起工具调用详情"
                      aria-expanded={isSubExpanded}
                      onClick={() =>
                        setExpandedSubs((prev) => ({ ...prev, [evt.id]: !prev[evt.id] }))
                      }
                    >
                      {isSubExpanded ? '−' : evt.subBadge}
                    </button>
                  )}

                  <article className="branch-timeline-card">
                    <div className="branch-timeline-head">
                      <h3>
                        {evt.taskId && evt.taskTitle ? (
                          <button
                            className="memory-activity-task"
                            type="button"
                            aria-label={`查看任务 ${evt.taskTitle}`}
                            onClick={() => onTask(evt.taskId!)}
                          >
                            <span>{evt.taskTitle}</span>
                            <ChevronRight size={14} aria-hidden="true" />
                          </button>
                        ) : (
                          <span className="branch-timeline-title">{evt.title}</span>
                        )}
                      </h3>
                      <time dateTime={time.toISOString()}>{formatChatTime(time)}</time>
                    </div>

                    {evt.subLabel && <p className="branch-timeline-scope">{evt.subLabel}</p>}
                    {evt.body && <p className="branch-timeline-body">{evt.body}</p>}

                    <div className="branch-timeline-foot">
                      {evt.statusText && (
                        <span className={`branch-timeline-status tone-${evt.statusTone}`}>
                          {evt.statusText}
                        </span>
                      )}
                      {evt.parentId && (
                        <button
                          type="button"
                          className="branch-jump-btn"
                          onClick={() => jumpToParent(evt.parentId)}
                        >
                          ↳ 查看原消息
                        </button>
                      )}
                    </div>

                    {isSubExpanded && evt.subItems && evt.subItems.length > 0 && (
                      <ul className="branch-sub-items">
                        {evt.subItems.map((item, index) => (
                          <li key={index}>{item}</li>
                        ))}
                      </ul>
                    )}
                  </article>
                </li>
              )
            })}
          </ol>
        </div>
      ) : (
        !data.workflowError && (
          <p className="memory-status" role="status">
            {entries.length > 0
              ? '当前筛选下暂无时间线记录。'
              : loadingRuns || !data.workflow
                ? '正在加载任务活动…'
                : '暂无任务活动。'}
          </p>
        )
      )}
    </div>
  )
}
