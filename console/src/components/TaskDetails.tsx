import { ComposerConfig } from './ComposerConfig'
import type { ConfigOverrides } from '../services/acpConfig'
import { workflowService } from '../services/workflow'
import { lazy, Suspense, useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import {
  Alert,
  Button,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  Drawer,
  MenuItem,
  Select,
  Tab,
  Tabs,
} from '@mui/material'
import type { AppData, Task, TaskStatus } from '../types'
import type { TaskDraft } from '../services/sdd'
import {
  blockedReason,
  completionError,
  predecessors,
  taskDraft,
  taskNumber,
  taskTypeInfo,
} from '../services/sdd'
import { reinService, taskHasActiveAgent } from '../services/reinService'
import { preferencesService } from '../services/preferences'
import { Action, Icon, StatusDot } from './shared'
import { statusLabels } from '../constants'
import { TaskTypeBadge } from './TaskTypeBadge'
import { TaskContent } from './TaskContent'
import { HandoffLinks } from './HandoffLinks'
import { TaskRun } from './TaskRun'
import { NodeStatus } from './NodeStatus'

const TaskChanges = lazy(() => import('./TaskChanges'))

interface Props {
  data: AppData
  task: Task | undefined
  expanded: boolean
  defaultWidth: number
  todoWidth: number
  panelLabel?: string
  chatLabel?: string
  widthRatio: number | null
  onWidthRatioChange: (ratio: number) => void
  availableLeft: number
  onExpand: () => void
  onClose: () => void
  onTask: (id: string) => void
  notify: (message: string) => void
}
export function TaskDetails({
  data,
  task,
  expanded,
  defaultWidth,
  todoWidth,
  panelLabel = 'Todo',
  chatLabel = '群聊',
  widthRatio,
  onWidthRatioChange,
  availableLeft,
  onExpand,
  onClose,
  onTask,
  notify,
}: Props) {
  const [tab, setTab] = useState(() => {
    const saved = task ? preferencesService.taskTab(task.id) : null
    if (saved !== null && (saved < 2 || task?.queue)) return saved
    return task?.queue?.status === 'running' ? 1 : 0
  })
  const taskId = task?.id
  useEffect(() => {
    if (taskId) preferencesService.setTaskTab(taskId, tab)
  }, [taskId, tab])
  const [draft, setDraft] = useState(() => taskDraft(task))
  const [baseline, setBaseline] = useState(() => JSON.stringify(taskDraft(task)))
  const [saving, setSaving] = useState(false)
  const savedPreferredAgent = task?.queue?.preferred_agent ?? ''
  const savedTaskConfig = task?.queue?.config
  const taskConfigScope = `${task?.id ?? ''}:${savedPreferredAgent}:${JSON.stringify(savedTaskConfig ?? {})}`
  const [taskConfigDraft, setTaskConfigDraft] = useState<{
    scope: string
    agent: string
    config: ConfigOverrides
  }>({
    scope: taskConfigScope,
    agent: savedPreferredAgent,
    config: savedTaskConfig ?? {},
  })
  const preferredAgent =
    taskConfigDraft.scope === taskConfigScope ? taskConfigDraft.agent : savedPreferredAgent
  const taskConfig =
    taskConfigDraft.scope === taskConfigScope ? taskConfigDraft.config : (savedTaskConfig ?? {})
  const setPreferredAgent = (value: string) =>
    setTaskConfigDraft({ scope: taskConfigScope, agent: value, config: {} })
  const setTaskConfig = (value: ConfigOverrides) =>
    setTaskConfigDraft({ scope: taskConfigScope, agent: preferredAgent, config: value })

  const [error, setError] = useState('')
  const [discard, setDiscard] = useState(false)
  const dirty = JSON.stringify(draft) !== baseline
  const requestClose = useCallback(() => {
    if (saving) return
    if (dirty) setDiscard(true)
    else onClose()
  }, [saving, dirty, onClose])
  const [viewportWidth, setViewportWidth] = useState(window.innerWidth)
  const [resizing, setResizing] = useState(false)
  const [dockedToSidebar, setDockedToSidebar] = useState(false)
  const [snappedToTodo, setSnappedToTodo] = useState(false)
  const [returning, setReturning] = useState(false)
  const maximumWidth = Math.max(0, viewportWidth - availableLeft)
  const todoSnapWidth = Math.min(todoWidth, maximumWidth)
  const preferredWidth = widthRatio === null ? defaultWidth : widthRatio * viewportWidth
  // Clamp only the rendered size: a smaller window must not overwrite the saved ratio.
  const customWidth = Math.max(Math.min(260, maximumWidth), Math.min(preferredWidth, maximumWidth))
  const normalWidth = snappedToTodo ? todoSnapWidth : dockedToSidebar ? maximumWidth : customWidth
  const minimumWidth = Math.min(360, defaultWidth, normalWidth, maximumWidth)
  const renderedWidth = expanded ? maximumWidth : normalWidth
  const restoringCustom = !expanded && snappedToTodo && returning
  const restoringTodo = expanded || renderedWidth >= maximumWidth - 1
  const coversTodo = renderedWidth >= todoSnapWidth - 1
  const widthActionLabel = restoringCustom
    ? '恢复自定义宽度'
    : restoringTodo
      ? `缩回 ${panelLabel} 栏`
      : coversTodo
        ? `覆盖${chatLabel}栏`
        : `覆盖 ${panelLabel} 栏`
  const previousLayout = useRef({ availableLeft, viewportWidth, maximumWidth, normalWidth })
  const detailRef = useRef<HTMLElement>(null)
  const retractWidth = useCallback(() => {
    setDockedToSidebar(false)
    if (expanded) onExpand()
    if (restoringTodo && !returning && todoSnapWidth < renderedWidth - 1) {
      setSnappedToTodo(true)
      setReturning(true)
    } else {
      setSnappedToTodo(false)
      setReturning(true)
      if (
        !(expanded || snappedToTodo || dockedToSidebar) ||
        Math.abs(customWidth - renderedWidth) < 1
      )
        onClose()
    }
  }, [
    expanded,
    onExpand,
    restoringTodo,
    returning,
    todoSnapWidth,
    renderedWidth,
    snappedToTodo,
    dockedToSidebar,
    customWidth,
    onClose,
  ])
  useLayoutEffect(() => {
    const previous = previousLayout.current
    // Follow a sidebar toggle only when the normal detail edge was already touching it.
    // Responsive viewport constraints alone must not replace the user's preferred width.
    if (previous.availableLeft !== availableLeft && previous.viewportWidth === viewportWidth)
      setDockedToSidebar(Math.abs(previous.normalWidth - previous.maximumWidth) < 1)
    previousLayout.current = { availableLeft, viewportWidth, maximumWidth, normalWidth }
  }, [availableLeft, viewportWidth, maximumWidth, normalWidth])
  useEffect(() => {
    detailRef.current?.focus()
  }, [])
  useEffect(() => {
    const handleResize = () => setViewportWidth(window.innerWidth)
    window.addEventListener('resize', handleResize)
    return () => window.removeEventListener('resize', handleResize)
  }, [])
  useEffect(() => {
    const handleEscape = (event: KeyboardEvent) => {
      if (event.key === 'Escape' && !document.querySelector('[role="dialog"], [role="menu"]'))
        requestClose()
    }
    window.addEventListener('keydown', handleEscape)
    return () => window.removeEventListener('keydown', handleEscape)
  }, [requestClose])
  useEffect(() => {
    if (!task) return
    const outside = (event: Event) => {
      const target = event.target
      if (!(target instanceof Element) || detailRef.current?.contains(target)) return
      if (target.closest('.MuiDialog-root, .MuiPopover-root, .MuiMenu-root, .sidebar-toggle'))
        return
      if (saving || dirty) {
        event.preventDefault()
        event.stopPropagation()
        if (!saving) setDiscard(true)
      } else if (event.type === 'pointerdown') retractWidth()
    }
    document.addEventListener('pointerdown', outside, true)
    document.addEventListener('click', outside, true)
    return () => {
      document.removeEventListener('pointerdown', outside, true)
      document.removeEventListener('click', outside, true)
    }
  }, [task, dirty, saving, retractWidth])
  useEffect(() => {
    if (!dirty) return
    const warn = (event: BeforeUnloadEvent) => {
      event.preventDefault()
      event.returnValue = ''
    }
    window.addEventListener('beforeunload', warn)
    return () => window.removeEventListener('beforeunload', warn)
  }, [dirty])
  if (!task) return null
  const related = data.tasks.filter((value) => value.requirementId === task.requirementId)
  const projectId = data.requirements.find((item) => item.id === task.requirementId)?.projectId
  const project = data.projects.find((item) => item.id === projectId)
  const dependencies = predecessors(task, related)
  const blocked = blockedReason(task, related)
  const completion = completionError({ ...task, ...draft }, related)
  const readOnly = task.status === 'done'
  const eligibleAgents = task.queue?.role === 'coding'
    ? data.workflow?.settings.coding_agents
    : data.workflow?.settings.review_agents
  const assignedAgent = task.queue ? (task.queue.agent_id ?? '') : draft.agent_id
  const info = task.type ? taskTypeInfo[task.type] : undefined
  const canRepair =
    task.type === 'verification' &&
    task.status === 'running' &&
    draft.checks.some((check) => check.status === 'failed')
  async function save(status?: TaskStatus) {
    setSaving(true)
    setError('')
    try {
      const action =
        status === 'done'
          ? task!.type === 'verification'
            ? '确认验收通过'
            : '确认完成任务'
          : status === 'todo' && task!.queue
            ? '停止任务'
            : status === 'running'
              ? readOnly
                ? '重新打开任务'
                : '开始任务'
              : '保存草稿'
      const saved = await reinService.saveTask(
        task!.id,
        { ...draft, ...(status ? { status } : {}) },
        action,
      )
      const next = taskDraft(saved)
      setDraft(next)
      setBaseline(JSON.stringify(next))
      notify(
        status === 'done'
          ? '任务已完成，后续阶段已解锁'
          : status === 'running'
            ? '任务已开始'
            : '草稿已保存',
      )
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : '保存失败，请重试。')
    } finally {
      setSaving(false)
    }
  }
  async function repair() {
    const development = related.find((value) => value.type === 'tasks')
    if (!development) return
    setSaving(true)
    setError('')
    try {
      await reinService.saveTask(task!.id, draft, '记录未通过的验收结果')
      await reinService.moveTask(development.id, 'running')
      onTask(development.id)
      notify('开发任务已重新打开，修复后请重新验证。')
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : '无法返回开发任务。')
    } finally {
      setSaving(false)
    }
  }
  function changeDraft(patch: Partial<TaskDraft>) {
    setDraft((current) => ({ ...current, ...patch }))
    setError('')
  }
  function openDependency(id: string) {
    if (dirty) {
      setError('请先保存草稿，再切换到前置任务。')
      return
    }
    onTask(id)
  }
  function resize(nextWidth: number) {
    const next = Math.max(minimumWidth, Math.min(maximumWidth, nextWidth))
    setSnappedToTodo(false)
    setReturning(false)
    setDockedToSidebar(false)
    onWidthRatioChange(next / viewportWidth)
    if (expanded) onExpand()
  }
  function cycleWidth() {
    setDockedToSidebar(false)
    // Snap widths never replace the saved custom drag position.
    if (restoringCustom) {
      setSnappedToTodo(false)
      setReturning(false)
    } else if (restoringTodo) {
      if (expanded) onExpand()
      setSnappedToTodo(true)
      setReturning(true)
    } else if (!coversTodo) {
      setSnappedToTodo(true)
      setReturning(false)
    } else onExpand()
  }
  return (
    <>
      <Drawer
        anchor="right"
        variant="persistent"
        open
        slotProps={{
          root: { sx: { position: 'fixed', inset: 0, pointerEvents: 'none', zIndex: 1200 } },
          paper: {
            sx: {
              pointerEvents: 'auto',
              width: expanded ? `calc(100vw - ${availableLeft}px)` : normalWidth,
              height: '100dvh',
              boxSizing: 'border-box',
              borderLeft: '1px solid #e5e8ef',
              boxShadow: '-6px 0 18px #1726401f',
              overflow: 'visible',
            },
          },
        }}
      >
        <section
          className={`task-detail ${resizing ? 'is-resizing' : ''}`}
          aria-label="任务详情"
          ref={detailRef}
          tabIndex={-1}
        >
          <div
            className="detail-resize-handle"
            role="separator"
            aria-label="调整任务详情宽度"
            title={`双击依次覆盖 ${panelLabel}、${chatLabel}，再逐级恢复；也可按 Enter`}
            aria-orientation="vertical"
            aria-valuemin={Math.round(minimumWidth)}
            aria-valuemax={maximumWidth}
            aria-valuenow={Math.round(renderedWidth)}
            tabIndex={0}
            onDoubleClick={cycleWidth}
            onKeyDown={(event) => {
              if (event.key === 'Enter') {
                event.preventDefault()
                cycleWidth()
              } else if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
                event.preventDefault()
                resize(renderedWidth + (event.key === 'ArrowLeft' ? 24 : -24))
              }
            }}
            onPointerDown={(event) => {
              event.preventDefault()
              event.currentTarget.setPointerCapture(event.pointerId)
              setResizing(true)
            }}
            onPointerMove={(event) => {
              if (event.currentTarget.hasPointerCapture(event.pointerId))
                resize(window.innerWidth - event.clientX)
            }}
            onPointerUp={(event) => {
              event.currentTarget.releasePointerCapture(event.pointerId)
              setResizing(false)
            }}
            onPointerCancel={() => setResizing(false)}
            onLostPointerCapture={() => setResizing(false)}
          >
            <span className="split-handle">
              <Icon name="drag" size={14} />
            </span>
          </div>
          <header className="panel-header detail-header">
            <TaskTypeBadge type={task.type} />
            <small>{task.displayId ?? taskNumber(task)}</small>
            <h2>{task.title}</h2>
            <NodeStatus taskId={task.id} source />
            <span className="spacer" />
            <Action label={widthActionLabel} icon="expand" onClick={cycleWidth} />
            <Action label="关闭任务详情" icon="close" onClick={requestClose} />
          </header>
          <div className="detail-participants sdd-participants">
            <span className="sdd-task-status">
              <StatusDot status={task.status} />
              {statusLabels[task.status]}
            </span>
            <span className="spacer" />
            <span>负责人</span>
            <Select
              inputProps={{ 'aria-label': '负责人' }}
              displayEmpty
              value={assignedAgent}
              disabled={readOnly || saving || !!task.queue}
              onChange={(event) => changeDraft({ agent_id: event.target.value })}
            >
              <MenuItem value="">未分配</MenuItem>
              {assignedAgent && !data.agents.some((agent) => agent.id === assignedAgent) && (
                <MenuItem value={assignedAgent}>{assignedAgent}（已移除）</MenuItem>
              )}
              {data.agents.map((agent) => (
                <MenuItem key={agent.id} value={agent.id}>
                  {agent.name}
                </MenuItem>
              ))}
            </Select>
          </div>
          {task.queue && task.status === 'todo' && (
            <section className="task-acp-config" aria-label="任务 ACP 配置">
              <div className="task-acp-config-row">
                <div className="task-acp-agent-field">
                  <span>执行 Agent</span>
                  <Select
                    displayEmpty
                    inputProps={{ 'aria-label': '任务执行 Agent' }}
                    value={preferredAgent}
                    onChange={(event) => {
                      setPreferredAgent(event.target.value)
                      setTaskConfig({})
                    }}
                  >
                    <MenuItem value="">按角色自动分配</MenuItem>
                    {preferredAgent && !eligibleAgents?.includes(preferredAgent) && (
                      <MenuItem value={preferredAgent} disabled>{preferredAgent}（不可用）</MenuItem>
                    )}
                    {eligibleAgents?.map((name) => (
                      <MenuItem key={name} value={name}>
                        {name}
                      </MenuItem>
                    ))}
                  </Select>
                </div>
                <Button
                  size="small"
                  variant="outlined"
                  className="task-acp-save-btn"
                  disabled={saving}
                  onClick={async () => {
                    setSaving(true)
                    try {
                      await workflowService.configureTask(task.id, preferredAgent || null, taskConfig)
                      await reinService.refreshWorkflow()
                      notify('任务执行配置已保存')
                    } catch (failure) {
                      setError(String(failure))
                    } finally {
                      setSaving(false)
                    }
                  }}
                >
                  保存执行配置
                </Button>
              </div>
              {preferredAgent && (
                <div className="task-acp-config-controls">
                  <ComposerConfig
                    agent={preferredAgent}
                    session=""
                    active={false}
                    draft={taskConfig}
                    onDraft={setTaskConfig}
                  />
                </div>
              )}
            </section>
          )}
          {!!dependencies.length && (
            <div className="sdd-dependencies" aria-label="前置任务">
              <span>前置任务</span>
              {dependencies.map((value) => (
                <Button key={value.id} onClick={() => openDependency(value.id)}>
                  {taskNumber(value)} {value.title}
                  <span className={value.status === 'done' ? 'sdd-success' : 'muted'}>
                    {value.status === 'done' ? '已完成' : '未完成'}
                  </span>
                </Button>
              ))}
            </div>
          )}
          {error && (
            <Alert severity="error" className="sdd-task-alert">
              {error}
            </Alert>
          )}
          <div className="detail-tabs">
            <Tabs
              value={tab}
              onChange={(_, value: number) => setTab(value)}
              aria-label="任务详情页签"
              variant={task.queue ? 'scrollable' : 'standard'}
            >
              <Tab
                label={info?.tab ?? '任务说明'}
                id="detail-tab-0"
                aria-controls="detail-panel-0"
              />
              <Tab
                label={task.queue ? 'Agent 会话' : '操作记录'}
                id="detail-tab-1"
                aria-controls="detail-panel-1"
              />
              {task.queue && (
                <Tab
                  icon={<Icon name="artifacts" size={14} />}
                  iconPosition="start"
                  label="变更"
                  id="detail-tab-2"
                  aria-controls="detail-panel-2"
                />
              )}
              {task.queue && (
                <Tab
                  icon={<Icon name="handoff" size={14} />}
                  iconPosition="start"
                  label="Handoff"
                  id="detail-tab-3"
                  aria-controls="detail-panel-3"
                />
              )}
            </Tabs>
          </div>
          <div
            className={`detail-body sdd-detail-body${(tab === 1 || tab === 2) && task.queue ? ' task-session-body' : ''}`}
            role="tabpanel"
            id={`detail-panel-${tab}`}
            aria-labelledby={`detail-tab-${tab}`}
          >
            {tab === 0 ? (
              <fieldset className="sdd-editor-fields" disabled={saving}>
                <TaskContent task={task} tasks={data.tasks} draft={draft} onChange={changeDraft} />
                {task.queue && (
                  <>
                    <p className="sdd-section-note task-context-source">
                      <Icon name="doc" size={14} />
                      {task.queue.role === 'coding' ? 'Coding' : 'Review'} ·{' '}
                      {task.queue.spec_id
                        ? data.workflow?.specs.find((spec) => spec.id === task.queue?.spec_id)
                            ?.title
                        : '需求直接任务'}
                    </p>
                    {task.queue.error && <Alert severity="error">{task.queue.error}</Alert>}
                  </>
                )}
              </fieldset>
            ) : task.queue && tab === 3 ? (
              <div className="task-handoffs">
                <HandoffLinks
                  task={task.queue}
                  workflow={data.workflow}
                  empty="暂无交接文件。任务提交的 Handoff 会显示在这里。"
                  inline
                />
              </div>
            ) : task.queue && tab === 2 ? (
              <Suspense fallback={<p>正在加载变更…</p>}>
                <TaskChanges key={task.queue.id} task={task.queue} />
              </Suspense>
            ) : task.queue ? (
              <TaskRun
                key={task.queue.run_id ?? task.queue.last_run_id ?? task.queue.id}
                task={task.queue}
                agents={data.agents}
                directory={project?.preferred_directory ?? project?.directories[0]}
              />
            ) : (
              <div className="sdd-task-history">
                <h3>操作记录</h3>
                <p className="sdd-section-note">
                  这里记录任务的创建、保存和确认操作。负责人分配不会自动启动 Agent。
                </p>
                {task.history?.length ? (
                  [...task.history].reverse().map((item, index) => (
                    <div className="sdd-history-row" key={`${item.at}-${index}`}>
                      <time dateTime={new Date(item.at).toISOString()}>
                        {new Date(item.at).toLocaleString('zh-CN')}
                      </time>
                      <span>{item.message}</span>
                    </div>
                  ))
                ) : (
                  <p className="muted">尚无操作记录。</p>
                )}
              </div>
            )}
          </div>
          <footer className="detail-footer sdd-detail-footer">
            <div className="readonly-status">
              <Icon name={blocked ? 'lock' : 'info'} size={13} />
              <span>
                {task.queue
                  ? '任务由对应角色 Agent 执行，完成后校验结果和 handoff。'
                  : blocked ||
                    (readOnly
                      ? '已确认；重新打开会将后续阶段移回待开始。'
                      : task.status === 'running' && completion
                        ? completion
                        : dirty
                          ? '有尚未保存的更改'
                          : '任务进度与验收结果由你确认。')}
              </span>
            </div>
            <div className="detail-controls">
              {!readOnly && tab === 0 && (
                <Button
                  variant="outlined"
                  disabled={!dirty || saving}
                  onClick={() => {
                    void save()
                  }}
                >
                  保存草稿
                </Button>
              )}
              {canRepair && (
                <Button
                  disabled={saving}
                  onClick={() => {
                    void repair()
                  }}
                >
                  保存并返回开发修复
                </Button>
              )}
              <span className="spacer" />
              {task.queue ? (
                task.status !== 'done' && (
                  <Button
                    variant="contained"
                    disabled={saving}
                    onClick={() => void save(taskHasActiveAgent(task) ? 'todo' : 'running')}
                  >
                    {taskHasActiveAgent(task) ? '停止任务' : '开始任务'}
                  </Button>
                )
              ) : readOnly ? (
                <Button
                  variant="outlined"
                  disabled={saving}
                  onClick={() => {
                    void save('running')
                  }}
                >
                  重新打开
                </Button>
              ) : task.status === 'todo' ? (
                <Button
                  variant="contained"
                  disabled={!!blocked || saving}
                  onClick={() => {
                    void save('running')
                  }}
                >
                  开始任务
                </Button>
              ) : (
                <Button
                  variant="contained"
                  disabled={!!completion || saving}
                  onClick={() => {
                    void save('done')
                  }}
                >
                  {task.type === 'verification'
                    ? '确认验收'
                    : task.type === 'tasks'
                      ? '完成开发'
                      : '确认并完成'}
                </Button>
              )}
            </div>
          </footer>
        </section>
      </Drawer>
      <Dialog
        open={discard}
        onClose={() => setDiscard(false)}
        maxWidth="xs"
        fullWidth
        aria-labelledby="discard-task-title"
      >
        <DialogTitle id="discard-task-title">草稿尚未保存</DialogTitle>
        <DialogContent>关闭任务详情会丢失尚未保存的任务说明修改。</DialogContent>
        <DialogActions>
          <Button onClick={() => setDiscard(false)}>继续编辑</Button>
          <Button
            color="error"
            onClick={() => {
              setDiscard(false)
              onClose()
            }}
          >
            放弃更改并关闭
          </Button>
        </DialogActions>
      </Dialog>
    </>
  )
}
