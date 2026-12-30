import { useEffect, useRef, useState } from 'react'
import { Button, Menu, MenuItem, Paper, Tooltip } from '@mui/material'
import { ChevronDown, ChevronRight, PanelLeftClose, Play, RotateCcw, Search, Square, X } from 'lucide-react'
import type { AppData, ChatScope, Task, TaskStatus } from '../types'
import { reinService, taskHasActiveAgent, tasksInScope } from '../services/reinService'
import { Action, AgentAvatar, Icon, StatusDot } from './shared'
import { statusLabels } from '../constants'
import { TaskDependencies } from './TaskDependencies'
import { blockedReason, taskProgress } from '../services/sdd'
import { TaskTypeBadge } from './TaskTypeBadge'
import { HandoffLinks } from './HandoffLinks'
import { NodeStatus } from './NodeStatus'
import { workflowService } from '../services/workflow'
import { formatFullDateTime, taskTimeInfo } from '../utils/taskTime'

interface Props {
  data: AppData
  scope: ChatScope
  selectedId: string | null
  onTask: (id: string) => void
  onCreate: (status: TaskStatus) => void
  notify: (message: string) => void
  onSpec: (id: string) => void
  onSettings: () => void
}

const COLLAPSED_STORAGE_KEY = 'rein.todo.collapsedGroups.v1'

const emptyStatusRecord = <T,>(value: T): Record<TaskStatus, T> => ({
  todo: value,
  running: value,
  done: value,
})

function loadCollapsedGroups(): Record<TaskStatus, boolean> {
  try {
    const raw = window.localStorage.getItem(COLLAPSED_STORAGE_KEY)
    if (!raw) return emptyStatusRecord(false)
    const parsed = JSON.parse(raw) as Partial<Record<TaskStatus, unknown>>
    const next: Record<TaskStatus, boolean> = {
      todo: Boolean(parsed.todo),
      running: Boolean(parsed.running),
      done: Boolean(parsed.done),
    }
    if (next.todo && next.running && next.done) return emptyStatusRecord(false)
    return next
  } catch {
    return emptyStatusRecord(false)
  }
}

export function TaskPanel({
  data,
  scope,
  selectedId,
  onTask,
  onCreate,
  notify,
  onSpec,
  onSettings,
}: Props) {
  const [draggedId, setDraggedId] = useState<string | null>(null)
  const [dropTarget, setDropTarget] = useState<{ status: TaskStatus; beforeId?: string } | null>(
    null,
  )
  const dragRef = useRef<string | null>(null)
  const droppedRef = useRef(false)
  const boardRef = useRef<HTMLDivElement>(null)
  const searchInputRefs = useRef<Partial<Record<TaskStatus, HTMLInputElement | null>>>({})
  const [filterAnchor, setFilterAnchor] = useState<HTMLElement | null>(null)
  const [filter, setFilter] = useState('all')
  const [taskMenu, setTaskMenu] = useState<{ el: HTMLElement; task: Task } | null>(null)
  const [expandedIds, setExpandedIds] = useState<Record<string, boolean>>({})
  const [collapsedGroups, setCollapsedGroups] =
    useState<Record<TaskStatus, boolean>>(loadCollapsedGroups)
  const [searchOpen, setSearchOpen] = useState<Record<TaskStatus, boolean>>(() =>
    emptyStatusRecord(false),
  )
  const [searchDraft, setSearchDraft] = useState<Record<TaskStatus, string>>(() =>
    emptyStatusRecord(''),
  )
  const [searchQuery, setSearchQuery] = useState<Record<TaskStatus, string>>(() =>
    emptyStatusRecord(''),
  )

  useEffect(() => {
    try {
      window.localStorage.setItem(COLLAPSED_STORAGE_KEY, JSON.stringify(collapsedGroups))
    } catch {
      // Ignore storage errors in restricted contexts.
    }
  }, [collapsedGroups])

  const openGroupCount = (Object.keys(statusLabels) as TaskStatus[]).filter(
    (s) => !collapsedGroups[s],
  ).length

  function toggleGroupCollapse(status: TaskStatus) {
    setCollapsedGroups((prev) => {
      const nextCollapsed = !prev[status]
      if (nextCollapsed) {
        const remainingOpen = (Object.keys(statusLabels) as TaskStatus[]).filter(
          (s) => s !== status && !prev[s],
        ).length
        if (remainingOpen === 0) return prev
      }
      if (nextCollapsed) {
        setSearchOpen((openPrev) => ({ ...openPrev, [status]: false }))
      }
      return { ...prev, [status]: nextCollapsed }
    })
  }

  async function moveTask(id: string, status: TaskStatus, beforeId?: string) {
    try {
      await reinService.moveTask(id, status, beforeId)
    } catch (error) {
      notify(error instanceof Error ? error.message : '任务移动失败')
    }
  }

  function finishDrop() {
    const id = dragRef.current
    if (id && dropTarget) {
      droppedRef.current = true
      window.setTimeout(() => {
        droppedRef.current = false
      }, 0)
      void moveTask(id, dropTarget.status, dropTarget.beforeId)
    }
    dragRef.current = null
    setDraggedId(null)
    setDropTarget(null)
  }

  function toggleExpand(taskId: string) {
    setExpandedIds((prev) => ({ ...prev, [taskId]: !prev[taskId] }))
  }

  function copyTaskId(displayId: string) {
    if (navigator.clipboard?.writeText) {
      void navigator.clipboard.writeText(displayId).then(
        () => notify(`已复制 ${displayId}`),
        () => notify(displayId),
      )
    } else {
      notify(displayId)
    }
  }

  function toggleGroupSearch(status: TaskStatus) {
    setSearchOpen((prev) => {
      const next = !prev[status]
      if (next) {
        window.requestAnimationFrame(() => {
          const input = searchInputRefs.current[status]
          if (input) {
            input.focus()
            input.setSelectionRange(input.value.length, input.value.length)
          }
        })
      }
      return { ...prev, [status]: next }
    })
  }

  function clearGroupSearch(status: TaskStatus) {
    setSearchDraft((prev) => ({ ...prev, [status]: '' }))
    setSearchQuery((prev) => ({ ...prev, [status]: '' }))
    setSearchOpen((prev) => ({ ...prev, [status]: false }))
  }

  const tasks = tasksInScope(data, scope).filter(
    (t) =>
      (!t.queue?.superseded || t.status === 'running') &&
      (filter === 'all' ||
        (filter === 'waiting' ? t.execution === 'waiting' : t.agentId === filter)),
  )

  return (
    <section className="task-panel" aria-label="任务栏">
      <header className="panel-header">
        <Icon name="checklist" size={20} />
        <h2>Todo</h2>
        <span className="spacer" />
        <Action
          label="筛选任务"
          icon="filter"
          className={filter !== 'all' ? 'active-action' : ''}
          onClick={(e) => setFilterAnchor(e.currentTarget)}
        />
        <Action label="任务栏设置" icon="settings" onClick={onSettings} />
      </header>
      <div className="task-board-scroll">
        <div
          className="task-groups"
          ref={boardRef}
          style={
            {
              '--todo-grid-columns': (Object.keys(statusLabels) as TaskStatus[])
                .map((s) => (collapsedGroups[s] ? '38px' : 'minmax(0, 1fr)'))
                .join(' '),
            } as React.CSSProperties
          }
        >
          <TaskDependencies tasks={tasks} boardRef={boardRef} />
          {(Object.keys(statusLabels) as TaskStatus[]).map((status) => {
            const statusTasks = tasks.filter((t) => t.status === status)
            const activeQuery = searchQuery[status].trim().toLowerCase()
            const visibleTasks = activeQuery
              ? statusTasks.filter(
                  (t) =>
                    t.title.toLowerCase().includes(activeQuery) ||
                    (t.displayId ?? t.id).toLowerCase().includes(activeQuery),
                )
              : statusTasks
            const isSearchOpen = searchOpen[status]
            const hasSearchValue = Boolean(searchDraft[status].trim() || searchQuery[status].trim())
            const isEmpty = statusTasks.length === 0
            const isCollapsed = collapsedGroups[status]
            const canCollapse = isCollapsed || openGroupCount > 1
            const hasAlert = statusTasks.some(
              (t) => t.execution === 'waiting' || Boolean(t.queue?.error),
            )
            const countText = activeQuery
              ? `${visibleTasks.length}/${statusTasks.length}`
              : `${statusTasks.length}`

            return (
              <section
                key={status}
                data-collapsed={isCollapsed ? 'true' : 'false'}
                className={`task-group task-group-${status} ${isEmpty ? 'is-empty' : ''} ${isCollapsed ? 'is-collapsed' : ''} ${draggedId && dropTarget?.status === status ? 'drop-active' : ''}`}
                onDragOver={(event) => {
                  if (!dragRef.current) return
                  event.preventDefault()
                  event.dataTransfer.dropEffect = 'move'
                  setDropTarget({ status })
                }}
                onDrop={(event) => {
                  event.preventDefault()
                  finishDrop()
                }}
                aria-label={statusLabels[status]}
              >
                {isCollapsed && (
                  <Tooltip title={`展开${statusLabels[status]}`} placement="right">
                    <button
                      type="button"
                      className="group-collapsed-rail"
                      aria-label={`展开${statusLabels[status]}`}
                      aria-expanded="false"
                      onClick={() => toggleGroupCollapse(status)}
                    >
                      <span className="rail-expand-ico">
                        <ChevronRight size={14} strokeWidth={1.8} />
                      </span>
                      <StatusDot status={status} />
                      <span className="rail-title">{statusLabels[status]}</span>
                      <small className="rail-count">{countText}</small>
                      {hasAlert && <span className="rail-alert-dot" aria-label="有待处理任务" />}
                    </button>
                  </Tooltip>
                )}

                <div
                  className={`group-header ${isSearchOpen || hasSearchValue ? 'is-search-active' : ''}`}
                >
                  <button
                    type="button"
                    className={`group-title-btn ${canCollapse ? 'is-toggleable' : ''}`}
                    disabled={!canCollapse}
                    aria-expanded={!isCollapsed}
                    aria-label={`${isCollapsed ? '展开' : '折叠'}${statusLabels[status]}`}
                    onClick={() => {
                      if (canCollapse) toggleGroupCollapse(status)
                    }}
                  >
                    <StatusDot status={status} />
                    <h3>{statusLabels[status]}</h3>
                    <small>{countText}</small>
                    {canCollapse && (
                      <ChevronDown
                        size={13}
                        strokeWidth={1.8}
                        className={`group-title-chevron ${isCollapsed ? 'is-collapsed' : ''}`}
                      />
                    )}
                  </button>
                  {isEmpty && !isCollapsed && <span className="group-empty-inline">暂无任务</span>}
                  <span className="spacer" />
                  <div className={`group-search-inline ${isSearchOpen ? 'is-open' : ''}`}>
                    <div className="group-search-box">
                      <input
                        ref={(el) => {
                          searchInputRefs.current[status] = el
                        }}
                        type="text"
                        value={searchDraft[status]}
                        aria-label={`搜索${statusLabels[status]}任务名称`}
                        placeholder="搜索任务名…"
                        onChange={(event) => {
                          const value = event.target.value
                          setSearchDraft((prev) => ({ ...prev, [status]: value }))
                        }}
                        onKeyDown={(event) => {
                          if (event.key === 'Enter') {
                            event.preventDefault()
                            setSearchQuery((prev) => ({
                              ...prev,
                              [status]: searchDraft[status].trim(),
                            }))
                          } else if (event.key === 'Escape') {
                            event.preventDefault()
                            clearGroupSearch(status)
                          }
                        }}
                        onBlur={() => {
                          setSearchOpen((prev) => ({ ...prev, [status]: false }))
                        }}
                      />
                      {hasSearchValue && (
                        <button
                          type="button"
                          className="group-search-clear"
                          aria-label={`清除${statusLabels[status]}搜索`}
                          onMouseDown={(event) => event.preventDefault()}
                          onClick={() => clearGroupSearch(status)}
                        >
                          <X size={12} />
                        </button>
                      )}
                    </div>
                  </div>
                  {!isSearchOpen && searchQuery[status] && (
                    <Tooltip title="清除">
                      <button
                        type="button"
                        className="group-search-chip"
                        onMouseDown={(event) => event.preventDefault()}
                        onClick={() => clearGroupSearch(status)}
                      >
                        <span>{searchQuery[status]}</span>
                        <X size={11} />
                      </button>
                    </Tooltip>
                  )}
                  <div className="group-header-actions">
                    <Tooltip
                      title={
                        hasSearchValue
                          ? `搜索：${searchDraft[status] || searchQuery[status]}`
                          : '搜索'
                      }
                    >
                      <button
                        type="button"
                        className={`group-header-icon-btn ${isSearchOpen || hasSearchValue ? 'active-action' : ''}`}
                        aria-label={`搜索${statusLabels[status]}任务`}
                        onMouseDown={(event) => event.preventDefault()}
                        onClick={() => {
                          if (isCollapsed) toggleGroupCollapse(status)
                          toggleGroupSearch(status)
                        }}
                      >
                        <Search size={14} strokeWidth={1.8} />
                      </button>
                    </Tooltip>
                    {canCollapse && !isCollapsed && (
                      <Tooltip title="折叠">
                        <button
                          type="button"
                          className="group-header-icon-btn group-collapse-btn"
                          aria-label={`折叠${statusLabels[status]}`}
                          onClick={() => toggleGroupCollapse(status)}
                        >
                          <PanelLeftClose size={14} strokeWidth={1.7} />
                        </button>
                      </Tooltip>
                    )}
                    <Action
                      label={`在${statusLabels[status]}中新建任务`}
                      icon="plus"
                      onClick={() => onCreate(status)}
                    />
                    <Action
                      label={`${statusLabels[status]}分组说明`}
                      onClick={(e) => setFilterAnchor(e.currentTarget)}
                    />
                  </div>
                </div>
                <div className="group-cards">
                  {visibleTasks.map((task) => {
                    const agent = data.agents.find((a) => a.id === task.agentId)
                    const blocked = blockedReason(task, data.tasks)
                    const displayId = task.displayId ?? task.id
                    const expanded = !!expandedIds[task.id]
                    const roleLabel = task.queue
                      ? task.queue.role === 'coding'
                        ? 'Coding'
                        : 'Review'
                      : (task.type ?? '任务')
                    const specTitle = task.queue?.spec_id
                      ? data.workflow?.specs.find((spec) => spec.id === task.queue?.spec_id)?.title
                      : undefined
                    const timeInfo = taskTimeInfo(task.queue)
                    const activeAgent = taskHasActiveAgent(task)
                    const queueActionLabel = task.queue
                      ? activeAgent
                        ? '停止任务'
                        : task.queue.paused || task.queue.error
                          ? '重试任务'
                          : '开始任务'
                      : ''

                    const runQueueAction = () => {
                      if (!task.queue) return
                      void workflowService
                        .taskAction(task.id, activeAgent ? 'stop' : 'start')
                        .then(() => reinService.refreshWorkflow())
                        .catch((error) => notify(String(error)))
                    }

                    return (
                      <Paper
                        data-task-id={task.id}
                        data-expanded={expanded ? 'true' : 'false'}
                        draggable={!task.queue && !activeAgent}
                        onDragStart={(event) => {
                          if (task.queue || activeAgent) {
                            event.preventDefault()
                            return
                          }
                          dragRef.current = task.id
                          droppedRef.current = false
                          setDraggedId(task.id)
                          event.dataTransfer.setData('text/plain', task.id)
                          event.dataTransfer.effectAllowed = 'move'
                        }}
                        onDragEnd={() => {
                          dragRef.current = null
                          setDraggedId(null)
                          setDropTarget(null)
                        }}
                        onDragOver={(event) => {
                          if (!dragRef.current) return
                          event.preventDefault()
                          event.stopPropagation()
                          const rect = event.currentTarget.getBoundingClientRect()
                          const group = visibleTasks.filter((t) => t.id !== dragRef.current)
                          const index = group.findIndex((t) => t.id === task.id)
                          setDropTarget({
                            status,
                            beforeId:
                              event.clientY < rect.top + rect.height / 2
                                ? task.id
                                : group[index + 1]?.id,
                          })
                        }}
                        onDrop={(event) => {
                          event.preventDefault()
                          event.stopPropagation()
                          finishDrop()
                        }}
                        variant="outlined"
                        className={`task-card ${task.queue?.spec_id ? 'sdd-task-card' : ''} ${task.queue ? `queue-task-card queue-${task.queue.role}` : ''} ${selectedId === task.id ? 'selected' : ''} ${expanded ? 'is-expanded' : ''} ${task.execution === 'waiting' ? 'waiting-task' : ''} ${blocked ? 'is-blocked' : ''} ${draggedId === task.id ? 'is-dragging' : ''} ${draggedId && dropTarget?.beforeId === task.id ? 'drop-before' : ''}`}
                        key={task.id}
                      >
                        <div className="task-card-body">
                          <div className="task-card-row-top">
                            <Tooltip title={displayId}>
                              <button
                                type="button"
                                className={`task-card-type-btn ${task.queue?.role === 'review' ? 'is-review' : ''}`}
                                aria-label={`${roleLabel} ${displayId}`}
                                onClick={(event) => {
                                  event.stopPropagation()
                                  copyTaskId(displayId)
                                }}
                              >
                                {task.queue ? (
                                  <Icon
                                    name={task.queue.role === 'coding' ? 'code' : 'shield'}
                                    size={14}
                                  />
                                ) : (
                                  <TaskTypeBadge type={task.type} />
                                )}
                              </button>
                            </Tooltip>

                            <button
                              type="button"
                              className="task-card-title-btn"
                              aria-label={`打开任务 ${task.title}`}
                              onClick={() => {
                                if (!droppedRef.current) onTask(task.id)
                                droppedRef.current = false
                              }}
                            >
                              <strong className="task-card-title" title={task.title}>
                                {task.title}
                              </strong>
                            </button>

                            <span className="task-card-top-right">
                              <NodeStatus taskId={task.id} source />
                              {task.execution === 'waiting' && (
                                <span className="needs-reply-badge">需你回复</span>
                              )}
                              {blocked && (
                                <Tooltip title={blocked}>
                                  <span className="task-card-blocked-ico" aria-label={blocked}>
                                    <Icon name="lock" size={13} />
                                  </span>
                                </Tooltip>
                              )}
                              <Action
                                label="更多"
                                className="task-card-menu-btn"
                                onClick={(event) => {
                                  event.stopPropagation()
                                  setTaskMenu({ el: event.currentTarget, task })
                                }}
                              />
                            </span>
                          </div>

                          <div
                            className="task-card-row-bottom"
                            onClick={(event) => {
                              if (event.target === event.currentTarget) {
                                toggleExpand(task.id)
                              }
                            }}
                          >
                            <div className="task-card-meta-primary">
                              {agent ? (
                                <AgentAvatar agent={agent} size={16} />
                              ) : (
                                <Icon name="person" size={14} />
                              )}
                              <span className="task-card-agent-name">
                                {agent?.name ?? '未分配'}
                              </span>
                              {timeInfo && (
                                <>
                                  <span className="task-card-sep" aria-hidden="true">
                                    ·
                                  </span>
                                  <Tooltip title={timeInfo.tooltip}>
                                    <span className="task-card-time">{timeInfo.label}</span>
                                  </Tooltip>
                                </>
                              )}
                            </div>

                            <div className="task-card-actions">
                              {task.queue?.spec_id && (
                                <Tooltip title={specTitle || 'SDD'}>
                                  <button
                                    type="button"
                                    className="task-card-icon-btn is-sdd"
                                    aria-label={specTitle || 'SDD'}
                                    onClick={(event) => {
                                      event.stopPropagation()
                                      onSpec(task.queue!.spec_id!)
                                    }}
                                  >
                                    <Icon name="spec" size={13} />
                                  </button>
                                </Tooltip>
                              )}

                              {task.queue && (
                                <HandoffLinks
                                  compact
                                  task={task.queue}
                                  workflow={data.workflow}
                                />
                              )}

                              {task.queue && task.status !== 'done' && !expanded && (
                                <Tooltip title={queueActionLabel}>
                                  <button
                                    type="button"
                                    className="task-card-icon-btn"
                                    aria-label={queueActionLabel}
                                    onClick={(event) => {
                                      event.stopPropagation()
                                      runQueueAction()
                                    }}
                                  >
                                    {activeAgent ? (
                                      <Square size={12} />
                                    ) : task.queue.paused || task.queue.error ? (
                                      <RotateCcw size={12} />
                                    ) : (
                                      <Play size={12} />
                                    )}
                                  </button>
                                </Tooltip>
                              )}

                              <Tooltip title={expanded ? '收起' : '展开'}>
                                <button
                                  type="button"
                                  className={`task-card-icon-btn task-card-expand-btn ${expanded ? 'is-open' : ''}`}
                                  aria-label={expanded ? '收起' : '展开'}
                                  aria-expanded={expanded}
                                  onClick={(event) => {
                                    event.stopPropagation()
                                    toggleExpand(task.id)
                                  }}
                                >
                                  <ChevronDown size={14} strokeWidth={1.8} />
                                </button>
                              </Tooltip>
                            </div>
                          </div>
                        </div>

                        {task.queue?.error && <p className="queue-error">{task.queue.error}</p>}

                        {expanded && (
                          <div className="task-card-drawer">
                            <div className="task-card-drawer-grid">
                              <div className="task-card-drawer-kv">
                                <span className="drawer-label">编号</span>
                                <button
                                  type="button"
                                  className="drawer-value drawer-mono"
                                  onClick={() => copyTaskId(displayId)}
                                >
                                  {displayId}
                                </button>
                              </div>
                              <div className="task-card-drawer-kv">
                                <span className="drawer-label">类型</span>
                                <span className="drawer-value">{roleLabel}</span>
                              </div>
                              <div className="task-card-drawer-kv">
                                <span className="drawer-label">运行时间</span>
                                <span className="drawer-value">
                                  {timeInfo?.durationLabel ||
                                    (task.status === 'todo' ? '未开始' : '暂无记录')}
                                </span>
                              </div>
                              <div className="task-card-drawer-kv">
                                <span className="drawer-label">
                                  {task.queue?.completed_at ? '完成时间' : '开始时间'}
                                </span>
                                <span className="drawer-value">
                                  {task.queue?.completed_at
                                    ? formatFullDateTime(task.queue.completed_at)
                                    : task.queue?.started_at
                                      ? formatFullDateTime(task.queue.started_at)
                                      : '-'}
                                </span>
                              </div>
                              <div className="task-card-drawer-kv">
                                <span className="drawer-label">来源</span>
                                <span className="drawer-value">
                                  {task.queue?.spec_id ? (
                                    <button
                                      type="button"
                                      className="drawer-spec-link"
                                      onClick={() => onSpec(task.queue!.spec_id!)}
                                    >
                                      <Icon name="spec" size={12} />
                                      <span>{specTitle || 'SDD'}</span>
                                    </button>
                                  ) : (
                                    '直接任务'
                                  )}
                                </span>
                              </div>
                              <div className="task-card-drawer-kv">
                                <span className="drawer-label">状态</span>
                                <span className="drawer-value">{blocked || task.statusText}</span>
                              </div>
                            </div>

                            {task.type && (
                              <p className="task-card-progress">
                                {taskProgress(
                                  task,
                                  data.tasks.filter(
                                    (value) => value.requirementId === task.requirementId,
                                  ),
                                )}
                              </p>
                            )}

                            {task.queue && task.status !== 'done' && (
                              <div className="queue-controls">
                                <Button size="small" onClick={runQueueAction}>
                                  {queueActionLabel}
                                </Button>
                              </div>
                            )}
                          </div>
                        )}
                      </Paper>
                    )
                  })}
                  {!isEmpty && visibleTasks.length === 0 && (
                    <p className="group-empty">未找到包含「{searchQuery[status]}」的任务</p>
                  )}
                  {isEmpty && <p className="group-empty group-empty-wide">暂无任务</p>}
                </div>
              </section>
            )
          })}
        </div>
      </div>
      <Menu anchorEl={filterAnchor} open={!!filterAnchor} onClose={() => setFilterAnchor(null)}>
        {[
          { id: 'all', label: '全部任务' },
          { id: 'waiting', label: '等待回复' },
          ...data.agents.map((a) => ({ id: a.id, label: a.name })),
        ].map((item) => (
          <MenuItem
            selected={filter === item.id}
            key={item.id}
            onClick={() => {
              setFilter(item.id)
              setFilterAnchor(null)
            }}
          >
            {item.label}
          </MenuItem>
        ))}
      </Menu>
      <Menu anchorEl={taskMenu?.el} open={!!taskMenu} onClose={() => setTaskMenu(null)}>
        <MenuItem
          disabled={!taskMenu || !!taskMenu.task.queue || taskHasActiveAgent(taskMenu.task)}
          onClick={() => {
            if (taskMenu) {
              const group = tasks.filter((t) => t.status === taskMenu.task.status)
              const index = group.findIndex((t) => t.id === taskMenu.task.id)
              if (index > 0)
                void moveTask(taskMenu.task.id, taskMenu.task.status, group[index - 1].id)
            }
            setTaskMenu(null)
          }}
        >
          上移任务
        </MenuItem>
        <MenuItem
          disabled={!taskMenu || !!taskMenu.task.queue || taskHasActiveAgent(taskMenu.task)}
          onClick={() => {
            if (taskMenu) {
              const group = tasks.filter((t) => t.status === taskMenu.task.status)
              const index = group.findIndex((t) => t.id === taskMenu.task.id)
              if (index < group.length - 1)
                void moveTask(taskMenu.task.id, taskMenu.task.status, group[index + 2]?.id)
            }
            setTaskMenu(null)
          }}
        >
          下移任务
        </MenuItem>
        {(Object.keys(statusLabels) as TaskStatus[]).map((status) => (
          <MenuItem
            key={status}
            disabled={
              !!taskMenu &&
              (taskHasActiveAgent(taskMenu.task) || (!!taskMenu.task.queue && status === 'done'))
            }
            onClick={() => {
              if (taskMenu) void moveTask(taskMenu.task.id, status)
              setTaskMenu(null)
            }}
          >
            移至{statusLabels[status]}
          </MenuItem>
        ))}
        {taskMenu?.task.queue && (
          <MenuItem
            disabled={taskHasActiveAgent(
              tasks.find((task) => task.id === taskMenu.task.id) ?? taskMenu.task,
            )}
            onClick={() => {
              void reinService
                .deleteTask(taskMenu.task.id)
                .then(() => notify('任务已删除，Spec 文档和执行历史已保留。'))
                .catch((error) => notify(error instanceof Error ? error.message : '删除失败'))
              setTaskMenu(null)
            }}
          >
            删除任务
          </MenuItem>
        )}
        <MenuItem
          onClick={() => {
            if (taskMenu) onTask(taskMenu.task.id)
            setTaskMenu(null)
          }}
        >
          查看任务详情
        </MenuItem>
      </Menu>
    </section>
  )
}
