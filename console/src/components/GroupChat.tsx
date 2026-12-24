import type { ConfigOverrides } from '../services/acpConfig'
import { Alert, Button, Paper, Tooltip } from '@mui/material'
import { CornerUpLeft, ListPlus, ListTodo, MessagesSquare, RotateCcw, Square } from 'lucide-react'
import { Fragment, useEffect, useLayoutEffect, useRef, useState } from 'react'
import {
  taskMessagePreview,
  workflowService,
  type GroupExecution,
  type GroupRoute,
  type GroupDiscussion,
  type GroupConversation,
  type GroupMessage,
  type GroupPart,
  type GroupTarget,
  type GroupTaskTarget,
  type WorkflowState,
} from '../services/workflow'
import {
  localService,
  request,
  terminalRun,
  toUpdate,
  type ChatContext,
} from '../services/localService'
import { sseHub } from '../services/sseHub'
import { preferencesService } from '../services/preferences'
import type { Agent } from '../types'
import { RunInteraction, RunMessages, runModelId, runModelSummary } from './AgentChat'
import { TaskArtifactSummary } from './HandoffLinks'
import { ChatText } from './ChatContent'
import { formatChatTime } from './chatTime'
import { taskMentionKey } from './chatMentions'
import { GroupComposer } from './GroupComposer'
import { Action, AgentAvatar, Icon, StatusDot } from './shared'

const taskRunModelCache = new Map<string, string>()

function TaskNoteAvatar({
  agent,
  runId,
  runtime,
}: {
  agent?: Agent
  runId?: string | null
  runtime?: boolean
}) {
  const fallback = [agent?.model, agent?.reasoning_effort]
    .filter((value): value is string => !!value?.trim())
    .join(' · ')
  const [summary, setSummary] = useState<string>(() =>
    runId ? (taskRunModelCache.get(runId) ?? '') : '',
  )
  useEffect(() => {
    if (!runId || taskRunModelCache.has(runId)) return
    const controller = new AbortController()
    request<Parameters<typeof toUpdate>[0]>(`/api/runs/${encodeURIComponent(runId)}`, {
      signal: controller.signal,
    })
      .then((raw) => {
        const modelText = runModelSummary(toUpdate(raw).run)
        taskRunModelCache.set(runId, modelText)
        if (!controller.signal.aborted) setSummary(modelText)
      })
      .catch(() => {
        // Ignore unavailable run records; fall back to agent defaults if present.
      })
    return () => controller.abort()
  }, [runId])
  const title = summary || fallback
  const avatar = <AgentAvatar agent={agent} runtime={runtime} />
  if (!title) return avatar
  return (
    <Tooltip title={title} placement="top" arrow>
      <span className="agent-avatar-hover">{avatar}</span>
    </Tooltip>
  )
}

export function GroupChat({
  requirementId,
  title,
  agents,
  workflow,
  onTask,
  notify,
  sendMode,
  userName,
  onSettings,
}: {
  requirementId: string
  title: string
  agents: Agent[]
  workflow?: WorkflowState
  onTask: (id: string) => void
  notify: (message: string) => void
  sendMode: string
  userName: string
  onSettings: () => void
}) {
  const [routes, setRoutes] = useState<GroupRoute[]>([])
  const [discussion, setDiscussion] = useState<GroupDiscussion | null>(null)
  const [decisionEnabled, setDecisionEnabled] = useState(false)
  const [messages, setMessages] = useState<GroupMessage[]>([])
  const [executions, setExecutions] = useState<GroupExecution[]>([])
  const [mainAgent, setMainAgent] = useState(workflow?.settings.main_agent)
  const [taskTargets, setTaskTargets] = useState<GroupTaskTarget[]>([])
  const [target, setTarget] = useState<GroupConversation>()
  const [taskDraft, setTaskDraft] = useState<{
    title: string
    description: string
    agent: string
  }>()
  const [context, setContext] = useState<ChatContext>()
  const [before, setBefore] = useState<number | null>(null)
  const [older, setOlder] = useState(false)
  const [loaded, setLoaded] = useState(false)
  const [error, setError] = useState('')
  const log = useRef<HTMLDivElement>(null)
  const bottom = useRef(true)
  const restoreHeight = useRef<number | null>(null)
  const nextRequest = useRef<{ key: string; id: string } | undefined>(undefined)
  const cancelIds = useRef(new Map<string, string>())
  const refresh = useRef(async () => {})
  const byAgent = new Map(agents.map((agent) => [agent.id, agent]))
  const taskNotes = new Map(
    workflow?.messages
      ?.filter((note) => note.requirement_id === requirementId)
      .map((note) => [note.id, note]),
  )
  const latestInteraction = new Map<string, string>()
  for (const note of taskNotes.values()) {
    if (note.kind === 'update_waiting' && note.run_id) latestInteraction.set(note.run_id, note.id)
  }

  useEffect(() => {
    const controller = new AbortController()
    let after: number | undefined
    let fetching = false
    let pending = false
    async function load() {
      if (controller.signal.aborted) return
      if (fetching) {
        pending = true
        return
      }
      fetching = true
      pending = false
      try {
        const page = await workflowService.groupHistory(requirementId, { after }, controller.signal)
        if (controller.signal.aborted) return
        if (after === undefined) setBefore(page.next_cursor)
        else if (page.messages.length === 50) pending = true
        after = page.messages.at(-1)?.sequence ?? after ?? 0
        if (page.messages.length) setMessages((previous) => [...previous, ...page.messages])
        setExecutions(page.executions)
        setRoutes(page.routes ?? [])
        setDiscussion(page.discussion ?? null)
        setDecisionEnabled(page.decision_enabled ?? false)
        setMainAgent(page.main_agent ?? null)
        setTaskTargets(page.task_targets ?? [])
        setContext(page.context)
        setLoaded(true)
        setError('')
      } catch (failure) {
        if (!controller.signal.aborted)
          setError(failure instanceof Error ? failure.message : '无法读取群聊')
      } finally {
        fetching = false
        if (pending && !controller.signal.aborted) void load()
      }
    }
    refresh.current = load
    const unsubscribe = sseHub.subscribeGroup(requirementId, {
      onRevision: () => void load(),
      onError: (message) => setError(message),
      onConnectionError: () => setError('群聊实时连接已断开，正在重连…'),
    })
    return () => {
      unsubscribe()
      controller.abort()
    }
  }, [requirementId])

  useLayoutEffect(() => {
    if (!log.current) return
    if (restoreHeight.current !== null) {
      log.current.scrollTop += log.current.scrollHeight - restoreHeight.current
      restoreHeight.current = null
    } else if (bottom.current) {
      log.current.scrollTop = log.current.scrollHeight
    }
  }, [messages, executions.length])

  async function loadOlder() {
    if (!before || older) return
    setOlder(true)
    try {
      const page = await workflowService.groupHistory(requirementId, { before })
      restoreHeight.current = log.current?.scrollHeight ?? null
      setBefore(page.next_cursor)
      setMessages((previous) => [...page.messages, ...previous])
    } catch (failure) {
      notify(failure instanceof Error ? failure.message : '无法读取更早的消息')
    } finally {
      setOlder(false)
    }
  }

  async function send(parts: GroupPart[], config?: ConfigOverrides, explicit?: GroupTarget) {
    const key = JSON.stringify({ parts, config, target: explicit, quote: target?.id })
    if (nextRequest.current?.key !== key) nextRequest.current = { key, id: crypto.randomUUID() }
    try {
      await workflowService.postGroupMessage(
        requirementId,
        parts,
        nextRequest.current.id,
        config,
        explicit,
        target?.id,
      )
      nextRequest.current = undefined
      setTarget((current) => (current === target ? undefined : current))
      bottom.current = true
      void refresh.current()
      return true
    } catch (failure) {
      notify(failure instanceof Error ? failure.message : '发送失败，消息已保留')
      return false
    }
  }

  function routeFor(message: GroupMessage) {
    return routes.find((route) => route.message_id === message.id) ?? message.route
  }
  async function controlRoute(message: string, command: string) {
    try {
      await workflowService.controlGroupRoute(requirementId, message, command)
      void refresh.current()
    } catch (failure) {
      notify(String(failure))
    }
  }
  async function controlDiscussion(command: string) {
    if (!discussion) return
    try {
      await workflowService.controlGroupDiscussion(requirementId, discussion.id, command)
      void refresh.current()
    } catch (failure) {
      notify(String(failure))
    }
  }
  function taskTarget(id?: string | null, session?: string | null) {
    return taskTargets.find(
      (item) => item.task_id === id && (!session || item.session_id === session),
    )
  }

  function taskTargetLabel(id?: string | null, session?: string | null) {
    return (
      taskTarget(id, session)?.title ?? workflow?.tasks.find((task) => task.id === id)?.title ?? id
    )
  }

  function taskChipStatus(id: string) {
    const taskItem = workflow?.tasks.find((item) => item.id === id)
    if (!taskItem) return undefined
    if (taskItem.error) return 'error'
    if (taskItem.status === 'running') return 'running'
    if (taskItem.status === 'done') return 'done'
    return 'todo'
  }

  function renderTaskChip(id: string, label: string) {
    const status = taskChipStatus(id)
    return (
      <button
        type="button"
        className={`group-mention group-mention-task is-clickable${status ? ` is-${status}` : ''}`}
        onClick={() => onTask(id)}
      >
        <ListTodo size={12} strokeWidth={1.9} className="group-mention-icon" aria-hidden="true" />
        <span>{label}</span>
      </button>
    )
  }

  async function jumpToMessage(id: string) {
    const container = log.current
    if (!container) return
    const find = () =>
      container.querySelector<HTMLElement>(`[data-message-anchor="${CSS.escape(id)}"]`)
    let targetEl = find()
    if (!targetEl && before && !older) {
      setOlder(true)
      try {
        let cursor: number | null | undefined = before
        const pages: GroupMessage[] = []
        while (cursor && !pages.some((item) => item.id === id)) {
          const page = await workflowService.groupHistory(requirementId, { before: cursor })
          if (log.current !== container) return
          pages.unshift(...page.messages)
          cursor = page.next_cursor
        }
        restoreHeight.current = container.scrollHeight
        setBefore(cursor)
        setMessages((previous) => [...pages, ...previous])
        await new Promise(requestAnimationFrame)
        targetEl = find()
      } catch {
        notify('无法读取引用消息')
        return
      } finally {
        setOlder(false)
      }
    }
    if (!targetEl) return
    targetEl.scrollIntoView({ behavior: 'smooth', block: 'center' })
    const anchor = targetEl
    anchor.classList.remove('is-quote-highlighted')
    void targetEl.offsetWidth
    targetEl.classList.add('is-quote-highlighted')
    window.setTimeout(() => anchor.classList.remove('is-quote-highlighted'), 1600)
  }

  function snippetOf(text: string, max = 56) {
    const single = text.replace(/\s+/g, ' ').trim()
    return single.length > max ? single.slice(0, max) + '…' : single
  }

  function renderReplyQuote(targetId: string, label: string, snippet?: string) {
    return (
      <button
        type="button"
        className="group-reply-quote"
        onClick={() => jumpToMessage(targetId)}
        title="跳转到引用消息"
      >
        <CornerUpLeft size={12} className="group-reply-quote-icon" aria-hidden="true" />
        <span className="group-reply-quote-author">{label}</span>
        {snippet && <span className="group-reply-quote-text">{snippet}</span>}
      </button>
    )
  }

  function messageAuthorLabel(msg: GroupMessage) {
    if (msg.kind === 'user') return userName
    if (msg.agent_id) return byAgent.get(msg.agent_id)?.name ?? msg.agent_id
    return '系统'
  }

  function renderSystemContent(text: string, taskId?: string, receipt?: string) {
    const taskTitle = taskId ? taskTargetLabel(taskId) : undefined
    if (taskId && taskTitle && taskTitle !== taskId) {
      const bracketed = `「${taskTitle}」`
      if (text.includes(bracketed)) {
        const segments = text.split(bracketed)
        return segments.map((segment, index) => (
          <Fragment key={index}>
            {segment && <ChatText text={segment} receipt={receipt} />}
            {index < segments.length - 1 && renderTaskChip(taskId, taskTitle)}
          </Fragment>
        ))
      }
      if (text.includes(taskTitle)) {
        const segments = text.split(taskTitle)
        return segments.map((segment, index) => (
          <Fragment key={index}>
            {segment && <ChatText text={segment} receipt={receipt} />}
            {index < segments.length - 1 && renderTaskChip(taskId, taskTitle)}
          </Fragment>
        ))
      }
    }
    return <ChatText text={text} receipt={receipt} />
  }

  function quote(message: GroupMessage) {
    chooseTarget({
      id: message.id,
      author: messageAuthorLabel(message),
      snippet: snippetOf(message.content),
      agent_id:
        message.kind === 'assistant' && !message.target_task_id ? message.agent_id : undefined,
    })
  }

  function chooseTarget(next?: GroupConversation) {
    setTarget(next)
  }

  return (
    <section className="chat-panel" aria-label="需求群聊">
      <header className="panel-header chat-header">
        <Icon name="people" size={24} />
        <div className="chat-heading">
          <h1>{title}</h1>
          <span>群聊</span>
        </div>
        <Action label="需求配置" icon="settings" onClick={onSettings} />
      </header>
      <ul className="group-members" aria-label="群聊成员">
        {agents.map((agent) => (
          <li key={agent.id}>
            <Tooltip title={agent.online ? '在线' : '离线'}>
              <span className="group-member">
                <AgentAvatar agent={agent} size={18} />
                {agent.name}
              </span>
            </Tooltip>
          </li>
        ))}
      </ul>
      {discussion && (
        <div className="group-discussion-bar" aria-label="群聊讨论">
          <span>
            {discussion.state === 'paused'
              ? '讨论已暂停'
              : discussion.state === 'summarizing'
                ? '正在总结'
                : '讨论中'}{' '}
            · {discussion.members.join('、')} · {discussion.turns}/{discussion.budget}
          </span>
          {discussion.state === 'paused' && (
            <>
              <Button size="small" onClick={() => void controlDiscussion('continue')}>
                继续讨论
              </Button>
              <Button size="small" onClick={() => void controlDiscussion('continue_with_input')}>
                继续并补充
              </Button>
            </>
          )}
          {discussion.state !== 'summarizing' && (
            <Button size="small" onClick={() => void controlDiscussion('summarize')}>
              立即总结
            </Button>
          )}
          <Button size="small" onClick={() => void controlDiscussion('stop')}>
            停止讨论
          </Button>
        </div>
      )}
      {context && (
        <p className="hub-chat-context">
          {context.project_name} / {context.requirement_title}
        </p>
      )}
      {error && (
        <Alert severity="error" className="hub-alert">
          {error}
        </Alert>
      )}
      <div
        ref={log}
        role="log"
        aria-label="群聊记录"
        aria-busy={!loaded}
        className="messages"
        onScroll={(event) => {
          const pane = event.currentTarget
          bottom.current = pane.scrollHeight - pane.clientHeight - pane.scrollTop < 64
        }}
      >
        {before !== null && (
          <Button size="small" disabled={older} onClick={() => void loadOlder()}>
            加载更早消息
          </Button>
        )}
        {!messages.length && !executions.length && (
          <div className="empty-message">
            <Icon name="chat" />
            <p>{loaded ? '在群聊中发起讨论' : '正在读取群聊…'}</p>
          </div>
        )}
        {(() => {
          const lastModelByAgent = new Map<string, string>()
          const messageById = new Map(messages.map((item) => [item.id, item]))
          const startedByTaskRun = new Map<string, GroupMessage>()
          const startedByTask = new Map<string, GroupMessage>()
          const latestByTask = new Map<string, GroupMessage>()
          return messages.map((message) => {
            const agent = message.agent_id ? byAgent.get(message.agent_id) : undefined
            const note = taskNotes.get(message.id)
            const currentTask = note && workflow?.tasks.find((item) => item.id === note.task_id)
            const noteTaskId = note?.task_id ?? message.target_task_id
            const matchedStart =
              note && note.kind !== 'started'
                ? ((note.run_id
                    ? startedByTaskRun.get(`${note.task_id}:${note.run_id}`)
                    : undefined) ?? startedByTask.get(note.task_id))
                : undefined
            const referencedMsg = message.reply_to
              ? messageById.get(message.reply_to)
              : message.kind === 'user' && message.target_task_id
                ? latestByTask.get(message.target_task_id)
                : undefined
            const canRetry =
              currentTask?.status === 'todo' &&
              !currentTask.superseded &&
              (currentTask.error || (currentTask.paused && currentTask.attempt > 0)) &&
              (note?.kind === 'dispatch_failed' ||
                (note?.run_id === currentTask.last_run_id &&
                  ['stopped', 'completed'].includes(note?.kind ?? '')))
            const system = message.kind === 'system'
            const preview = note ? taskMessagePreview(note, workflow) : { content: message.content }
            const matchingTask = taskTarget(
              note?.task_id ?? message.target_task_id,
              message.target_session_id,
            )
            const task = note && matchingTask?.run_id !== note.run_id ? undefined : matchingTask
            if (note?.kind === 'started') {
              if (note.run_id) startedByTaskRun.set(`${note.task_id}:${note.run_id}`, message)
              startedByTask.set(note.task_id, message)
            }
            if (noteTaskId) latestByTask.set(noteTaskId, message)
            if (message.record && agent && message.kind === 'assistant') {
              const currentModel = runModelId(message.record.run)
              const previousModel = lastModelByAgent.get(agent.id)
              const modelChanged =
                !!currentModel && !!previousModel && previousModel !== currentModel
              if (currentModel) lastModelByAgent.set(agent.id, currentModel)
              const canCreateTask =
                !message.target_task_id &&
                message.reply_to &&
                !message.coordinator &&
                (workflow?.settings.coding_agents.includes(agent.id) ||
                  workflow?.settings.review_agents.includes(agent.id))
              const replyHeader = referencedMsg ? (
                renderReplyQuote(
                  referencedMsg.id,
                  messageAuthorLabel(referencedMsg),
                  snippetOf(referencedMsg.content),
                )
              ) : message.target_task_id ? (
                <div className="group-reply-context">
                  <CornerUpLeft size={12} className="group-reply-quote-icon" aria-hidden="true" />
                  {renderTaskChip(
                    message.target_task_id,
                    taskTargetLabel(message.target_task_id, message.target_session_id) ??
                      message.target_task_id,
                  )}
                </div>
              ) : undefined
              const extraActions =
                canCreateTask || task ? (
                  <>
                    {canCreateTask && (
                      <Action
                        label={`创建任务并指派给 ${agent.name}`}
                        onClick={() => {
                          const description =
                            messages.find((item) => item.id === message.reply_to)?.content ??
                            message.content
                          setTaskDraft({
                            title: description.trim().slice(0, 80),
                            description,
                            agent: agent.id,
                          })
                        }}
                      >
                        <ListPlus size={14} />
                      </Action>
                    )}
                    {task && (
                      <>
                        <Action
                          label="查看会话"
                          onClick={() => {
                            preferencesService.setTaskTab(task.task_id, 1)
                            onTask(task.task_id)
                          }}
                        >
                          <MessagesSquare size={14} />
                        </Action>
                      </>
                    )}
                    <Action label="引用消息" onClick={() => quote(message)}>
                      <CornerUpLeft size={14} />
                    </Action>
                  </>
                ) : (
                  <Action label="引用消息" onClick={() => quote(message)}>
                    <CornerUpLeft size={14} />
                  </Action>
                )
              return (
                <Fragment key={message.id}>
                  <RunMessages
                    record={message.record}
                    agent={agent}
                    userName={userName}
                    hidePrompt
                    modelChanged={modelChanged}
                    extraActions={extraActions}
                    replyHeader={replyHeader}
                    anchorId={message.id}
                  />
                </Fragment>
              )
            }
            const isNoteRunning =
              note?.kind === 'started' &&
              currentTask?.status === 'running' &&
              (!note.run_id || note.run_id === currentTask.last_run_id)
            const noteStateTitle =
              note?.kind === 'completed'
                ? '已完成'
                : note?.kind === 'stopped'
                  ? '已停止'
                  : note?.kind === 'dispatch_failed'
                    ? '启动失败'
                    : isNoteRunning
                      ? '执行中'
                      : undefined
            return (
              <Fragment key={message.id}>
                <article
                  className={`message ${message.kind === 'user' ? 'own' : 'agent-message'}`}
                  data-run-anchor={message.kind === 'user' ? `${message.id}-user` : undefined}
                  data-message-anchor={message.id}
                  data-task-message={note?.kind}
                  data-task-running={isNoteRunning ? 'true' : undefined}
                  data-task-state={note ? taskChipStatus(note.task_id) : undefined}
                  aria-label={
                    noteStateTitle
                      ? `${noteStateTitle}的${note?.kind === 'started' ? '任务状态' : '任务结果'}消息`
                      : undefined
                  }
                >
                  {note ? (
                    <TaskNoteAvatar
                      agent={agent}
                      runId={note.run_id ?? currentTask?.run_id ?? currentTask?.last_run_id}
                      runtime={system || message.kind === 'notice'}
                    />
                  ) : (
                    <AgentAvatar agent={agent} runtime={system || message.kind === 'notice'} />
                  )}
                  <div className="message-content">
                    <div className="message-author">
                      <strong>
                        {message.kind === 'user'
                          ? userName
                          : (agent?.name ?? message.agent_id ?? '系统')}
                      </strong>
                      <time dateTime={new Date(message.created_at).toISOString()}>
                        {formatChatTime(message.created_at)}
                      </time>
                      {isNoteRunning && (
                        <span className="task-note-running" title="执行中">
                          <StatusDot status="running" />
                        </span>
                      )}
                    </div>
                    {matchedStart &&
                      renderReplyQuote(
                        matchedStart.id,
                        messageAuthorLabel(matchedStart),
                        snippetOf(matchedStart.content),
                      )}
                    {message.kind === 'user' &&
                      message.reply_to &&
                      !message.target_task_id &&
                      renderReplyQuote(
                        message.reply_to,
                        referencedMsg
                          ? messageAuthorLabel(referencedMsg)
                          : (message.quote_author ?? '原消息'),
                        snippetOf(referencedMsg?.content ?? message.quote_text ?? ''),
                      )}
                    {message.kind === 'user' &&
                      message.target_task_id &&
                      message.target_agent_id &&
                      (referencedMsg ? (
                        renderReplyQuote(
                          referencedMsg.id,
                          byAgent.get(message.target_agent_id)?.name ?? message.target_agent_id,
                          snippetOf(referencedMsg.content),
                        )
                      ) : (
                        <div className="group-reply-context">
                          <CornerUpLeft
                            size={12}
                            className="group-reply-quote-icon"
                            aria-hidden="true"
                          />
                          <span>
                            {byAgent.get(message.target_agent_id)?.name ?? message.target_agent_id}
                          </span>
                          {renderTaskChip(
                            message.target_task_id,
                            taskTargetLabel(message.target_task_id, message.target_session_id) ??
                              message.target_task_id,
                          )}
                        </div>
                      ))}
                    <Paper elevation={0} className="message-bubble">
                      <span>
                        {message.kind === 'user'
                          ? (message.parts?.map((part, index) => {
                              if (part.type === 'text')
                                return <Fragment key={index}>{part.text}</Fragment>
                              if (part.type === 'mention') {
                                const displayName =
                                  part.label ?? byAgent.get(part.agent_id)?.name ?? part.agent_id
                                return (
                                  <span
                                    key={index}
                                    className="group-mention group-mention-agent"
                                    aria-label={`已提及 ${displayName}`}
                                  >
                                    @{displayName}
                                  </span>
                                )
                              }
                              if (part.kind === 'task') {
                                const status = taskChipStatus(part.id)
                                return (
                                  <button
                                    key={index}
                                    type="button"
                                    className={`group-mention group-mention-task is-clickable${status ? ` is-${status}` : ''}`}
                                    aria-label={`已提及 ${part.label}`}
                                    onClick={() => onTask(part.id)}
                                  >
                                    <ListTodo
                                      size={12}
                                      strokeWidth={1.9}
                                      className="group-mention-icon"
                                      aria-hidden="true"
                                    />
                                    <span>{part.label}</span>
                                  </button>
                                )
                              }
                              return (
                                <span
                                  key={index}
                                  className="group-mention group-mention-spec"
                                  aria-label={`已提及 ${part.label}`}
                                >
                                  @{part.label}
                                </span>
                              )
                            }) ?? <ChatText text={message.content} />)
                          : renderSystemContent(
                              preview.content,
                              note?.task_id,
                              system ? taskMentionKey(message.id) : undefined,
                            )}
                      </span>
                    </Paper>
                    {message.kind === 'user' &&
                      routeFor(message) &&
                      (() => {
                        const route = routeFor(message)!
                        const action = route.action
                        const labels: Record<string, string> = {
                          create_task: '创建任务',
                          open_task: '打开任务会话',
                          choose_task: '有多个可重试任务，请引用具体任务',
                          stop_task: '停止任务',
                          retry_task: '重试任务',
                          reassign_task: '改派任务',
                          task_status: '任务状态',
                          continue: '继续与成员讨论',
                          direct: '直接讨论',
                          plan: '交给主 Agent 规划',
                          discussion: '发起讨论',
                          discussion_continue: '继续讨论',
                          discussion_summary: '总结讨论',
                        }
                        return (
                          <div className="group-route-status" aria-live="polite">
                            {route.status === 'pending' ? (
                              <>
                                <span>正在判断消息去向…</span>
                                <Button
                                  size="small"
                                  onClick={() => void controlRoute(message.id, 'fallback')}
                                >
                                  按基础规则发送
                                </Button>
                                <Button
                                  size="small"
                                  onClick={() => void controlRoute(message.id, 'cancel')}
                                >
                                  取消
                                </Button>
                              </>
                            ) : route.status === 'cancelled' ? (
                              <span>已取消派发</span>
                            ) : route.status === 'awaiting_confirmation' && action ? (
                              <>
                                <span>
                                  {labels[action.kind]} · {action.agent_id ?? action.title}
                                </span>
                                <Button
                                  size="small"
                                  onClick={() => void controlRoute(message.id, 'confirm')}
                                >
                                  {action.kind === 'create_task' ? '仅创建' : '确认'}
                                </Button>
                                {action.kind === 'create_task' && (
                                  <Button
                                    size="small"
                                    onClick={() => void controlRoute(message.id, 'confirm_start')}
                                  >
                                    创建并执行
                                  </Button>
                                )}
                                <Button
                                  size="small"
                                  onClick={() => void controlRoute(message.id, 'fallback')}
                                >
                                  按基础规则发送
                                </Button>
                                <Button
                                  size="small"
                                  onClick={() => void controlRoute(message.id, 'cancel')}
                                >
                                  取消
                                </Button>
                              </>
                            ) : (
                              <>
                                {action ? (
                                  <span>
                                    System 1 · {labels[action.kind] ?? action.kind}
                                    {action.agent_id ? ` · ${action.agent_id}` : ''}
                                  </span>
                                ) : route.fallback ? (
                                  <span>
                                    基础规则（System 1 降级）
                                    {route.recipients?.length === 1
                                      ? ` · ${byAgent.get(route.recipients[0])?.name ?? route.recipients[0]}`
                                      : ''}
                                  </span>
                                ) : (
                                  <span>
                                    System 1 路由
                                    {route.recipients?.length === 1
                                      ? ` · ${byAgent.get(route.recipients[0])?.name ?? route.recipients[0]}`
                                      : ''}
                                  </span>
                                )}
                                {action?.task_id && (
                                  <Action
                                    label="查看任务"
                                    onClick={() => {
                                      if (action.kind === 'open_task')
                                        preferencesService.setTaskTab(action.task_id!, 1)
                                      onTask(action.task_id!)
                                    }}
                                  >
                                    <ListTodo size={14} />
                                  </Action>
                                )}
                                {route.status === 'stopping' && <span>正在停止任务</span>}
                                {(route.recipients?.length ?? 0) > 1 && (
                                  <span>
                                    {route.recipients
                                      ?.map((id) => {
                                        const reply = messages.find(
                                          (item) =>
                                            item.reply_to === message.id && item.agent_id === id,
                                        )
                                        return `${byAgent.get(id)?.name ?? id} · ${reply ? (reply.kind === 'notice' ? '未完成' : '已回复') : '等待回复'}`
                                      })
                                      .join('　')}
                                  </span>
                                )}
                              </>
                            )}
                          </div>
                        )
                      })()}
                    {message.kind === 'user' && !routeFor(message) && (
                      <div className="group-route-status">
                        <span>
                          {message.target_task_id
                            ? '基础规则 · 任务会话回复'
                            : message.reply_to
                              ? '基础规则 · 引用回复'
                              : message.parts?.some((part) => part.type === 'mention')
                                ? '基础规则 · @提及'
                                : '基础规则 · 默认路由'}
                          {message.recipients?.length === 1
                            ? ` · ${byAgent.get(message.recipients[0])?.name ?? message.recipients[0]}`
                            : ''}
                        </span>
                        {(message.recipients?.length ?? 0) > 1 && (
                          <span>
                            {message.recipients
                              ?.map((id) => {
                                const reply = messages.find(
                                  (item) => item.reply_to === message.id && item.agent_id === id,
                                )
                                return `${byAgent.get(id)?.name ?? id} · ${reply ? (reply.kind === 'notice' ? '未完成' : '已回复') : '等待回复'}`
                              })
                              .join('　')}
                          </span>
                        )}
                      </div>
                    )}
                    {note && preview.preview && (
                      <div className="message-handoff-row">
                        <TaskArtifactSummary {...preview.preview} runId={note.run_id} />
                      </div>
                    )}
                    {message.kind !== 'user' && (
                      <div className="hub-message-footer">
                        <div className="hub-message-actions">
                          {note && (
                            <Action
                              label={note.kind === 'waiting' ? '查看任务交互' : '打开任务'}
                              onClick={() => onTask(note.task_id)}
                            >
                              <ListTodo size={14} />
                            </Action>
                          )}
                          <Action label="引用消息" onClick={() => quote(message)}>
                            <CornerUpLeft size={14} />
                          </Action>
                          {note && task?.status === 'running' && (
                            <Action
                              label="停止任务"
                              onClick={() =>
                                void workflowService
                                  .taskAction(task.task_id, 'stop')
                                  .catch((failure) => notify(String(failure)))
                              }
                            >
                              <Square size={12} />
                            </Action>
                          )}
                          {note && canRetry && (
                            <Action
                              label="重试任务"
                              onClick={() =>
                                void workflowService
                                  .taskAction(note.task_id, 'retry')
                                  .catch((failure) => notify(String(failure)))
                              }
                            >
                              <RotateCcw size={14} />
                            </Action>
                          )}
                        </div>
                      </div>
                    )}
                    {note?.update_error && (
                      <Button
                        onClick={() =>
                          void workflowService
                            .retryTaskUpdate(note.id)
                            .catch((failure) => notify(String(failure)))
                        }
                      >
                        重试文档同步
                      </Button>
                    )}
                  </div>
                </article>
                {note?.kind === 'update_waiting' &&
                  note.run_id &&
                  latestInteraction.get(note.run_id) === note.id && (
                    <RunInteraction id={note.run_id} />
                  )}
              </Fragment>
            )
          })
        })()}
        {executions.map(({ id, agent_id, record, target_task_id, target_session_id }) => {
          const agent = byAgent.get(agent_id)
          if (!record || !agent)
            return (
              <p key={id} className="hub-placeholder" role="status">
                {agent_id}
                {target_task_id ? ` · ${taskTargetLabel(target_task_id, target_session_id)}` : ''} ·
                等待执行
              </p>
            )
          if (terminalRun(record.run)) return null
          return (
            <Fragment key={id}>
              <RunMessages
                record={record}
                agent={agent}
                userName={userName}
                hidePrompt
                replyHeader={
                  target_task_id ? (
                    <div className="group-reply-context">
                      <CornerUpLeft
                        size={12}
                        className="group-reply-quote-icon"
                        aria-hidden="true"
                      />
                      {renderTaskChip(
                        target_task_id,
                        taskTargetLabel(target_task_id, target_session_id) ?? target_task_id,
                      )}
                    </div>
                  ) : undefined
                }
                onStop={() => {
                  const command = cancelIds.current.get(id) ?? crypto.randomUUID()
                  cancelIds.current.set(id, command)
                  void localService
                    .cancel(record.run, command)
                    .then(() => refresh.current())
                    .catch((failure) => notify(String(failure)))
                }}
              />
            </Fragment>
          )
        })}
      </div>
      <div className="composer-dock hub-composer-dock">
        <GroupComposer
          requirementId={requirementId}
          agents={agents}
          mainAgent={mainAgent}
          codingAgents={workflow?.settings.coding_agents ?? []}
          reviewAgents={workflow?.settings.review_agents ?? []}
          taskTargets={taskTargets}
          tasks={(workflow?.tasks ?? []).filter((task) => task.requirement_id === requirementId)}
          specs={(workflow?.specs ?? []).filter((spec) => spec.requirement_id === requirementId)}
          target={target}
          onTarget={chooseTarget}
          sendMode={sendMode}
          onSend={send}
          onNotify={notify}
          taskDraft={taskDraft}
          decisionEnabled={decisionEnabled}
        />
      </div>
    </section>
  )
}
