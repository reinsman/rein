import type { ConfigOverrides } from '../services/acpConfig'
import { Alert, Button, Paper, Tooltip } from '@mui/material'
import { Fragment, useEffect, useLayoutEffect, useRef, useState } from 'react'
import {
  taskMessagePreview,
  workflowService,
  type GroupExecution,
  type GroupMessage,
  type GroupPart,
  type WorkflowState,
} from '../services/workflow'
import { localService, terminalRun, type ChatContext } from '../services/localService'
import type { Agent } from '../types'
import { RunInteraction, RunMessages } from './AgentChat'
import { HandoffLinks } from './HandoffLinks'
import { ChatText } from './ChatContent'
import { taskMentionKey } from './chatMentions'
import { GroupComposer } from './GroupComposer'
import { Action, AgentAvatar, Icon } from './shared'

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
  const [messages, setMessages] = useState<GroupMessage[]>([])
  const [executions, setExecutions] = useState<GroupExecution[]>([])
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
    const source = new EventSource(
      `/api/requirements/${encodeURIComponent(requirementId)}/chat/events`,
    )
    source.addEventListener('revision', () => void load())
    source.addEventListener('resource-error', (event) =>
      setError(JSON.parse(event.data).error),
    )
    source.onerror = () => setError('群聊实时连接已断开，正在重连…')
    return () => {
      source.close()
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

  async function send(parts: GroupPart[], config?: ConfigOverrides) {
    const key = JSON.stringify({ parts, config })
    if (nextRequest.current?.key !== key) nextRequest.current = { key, id: crypto.randomUUID() }
    try {
      await workflowService.postGroupMessage(requirementId, parts, nextRequest.current.id, config)
      nextRequest.current = undefined
      bottom.current = true
      void refresh.current()
      return true
    } catch (failure) {
      notify(failure instanceof Error ? failure.message : '发送失败，消息已保留')
      return false
    }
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
        {messages.map((message) => {
          const agent = message.agent_id ? byAgent.get(message.agent_id) : undefined
          const note = taskNotes.get(message.id)
          const system = message.kind === 'system'
          const preview = note ? taskMessagePreview(note, workflow) : { content: message.content }
          if (message.record && agent && message.kind === 'assistant')
            return (
              <RunMessages
                key={message.id}
                record={message.record}
                agent={agent}
                userName={userName}
                hidePrompt
              />
            )
          return (
            <Fragment key={message.id}>
              <article
                className={`message ${message.kind === 'user' ? 'own' : 'agent-message'}`}
                data-run-anchor={message.kind === 'user' ? `${message.id}-user` : undefined}
                data-task-message={note?.kind}
              >
                <AgentAvatar agent={agent} runtime={system || message.kind === 'notice'} />
                <div className="message-content">
                  <div className="message-author">
                    <strong>
                      {message.kind === 'user'
                        ? userName
                        : (agent?.name ?? message.agent_id ?? '系统')}
                    </strong>
                    <time dateTime={new Date(message.created_at).toISOString()}>
                      {new Date(message.created_at).toLocaleTimeString('zh-CN', {
                        hour: '2-digit',
                        minute: '2-digit',
                      })}
                    </time>
                  </div>
                  <Paper elevation={0} className="message-bubble">
                    <span>
                      {message.kind === 'user' ? (
                        (message.parts?.map((part, index) =>
                          part.type === 'mention' ? (
                            <span
                              key={index}
                              className="group-mention"
                              aria-label={`已提及 ${part.agent_id}`}
                            >
                              @{part.agent_id}
                            </span>
                          ) : (
                            <Fragment key={index}>{part.text}</Fragment>
                          ),
                        ) ?? message.content)
                      ) : (
                        <ChatText
                          text={preview.content}
                          receipt={system ? taskMentionKey(message.id) : undefined}
                        />
                      )}
                    </span>
                  </Paper>
                  {note && (
                    <div className="message-task-actions">
                      {preview.preview && <HandoffLinks {...preview.preview} />}
                      <Button onClick={() => onTask(note.task_id)}>
                        {note.kind === 'waiting' ? '查看任务交互' : '查看任务'}
                      </Button>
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
        })}
        {executions.map(({ id, agent_id, record }) => {
          const agent = byAgent.get(agent_id)
          if (!record || !agent)
            return (
              <p key={id} className="hub-placeholder" role="status">
                {agent_id} · 等待执行
              </p>
            )
          if (terminalRun(record.run)) return null
          return (
            <Fragment key={id}>
              <RunMessages record={record} agent={agent} userName={userName} hidePrompt />
              <Button
                size="small"
                color="error"
                disabled={record.run.cancelRequested}
                onClick={() => {
                  const command = cancelIds.current.get(id) ?? crypto.randomUUID()
                  cancelIds.current.set(id, command)
                  void localService
                    .cancel(record.run, command)
                    .then(() => refresh.current())
                    .catch((failure) => notify(String(failure)))
                }}
              >
                停止执行
              </Button>
            </Fragment>
          )
        })}
      </div>
      <div className="composer-dock hub-composer-dock">
        <GroupComposer
          requirementId={requirementId}
          agents={agents}
          sendMode={sendMode}
          onSend={send}
        />
      </div>
    </section>
  )
}
