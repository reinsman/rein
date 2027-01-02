import { RequestNotice } from './RequestNotice'
import { useRequestSlot, type Receipt, type RequestAction } from './requestSlot'
import { HttpError, request } from '../services/localService'
import { ComposerPlusMenu } from './ComposerPlusMenu'
import type { ConfigOverrides } from '../services/acpConfig'
import { defaultKeymap } from '@codemirror/commands'
import { EditorState, Prec, StateEffect, StateField } from '@codemirror/state'
import { Decoration, EditorView, keymap, placeholder } from '@codemirror/view'
import { Button, ButtonBase, Paper, TextField, MenuItem } from '@mui/material'
import { Bot, Users, CornerDownLeft, ListTodo, FileText } from 'lucide-react'
import { useEffect, useId, useRef, useState } from 'react'
import { pushInputHistory, stepInputHistory, type HistoryNavState } from './inputHistory'
import type { Agent } from '../types'
import { workflowService } from '../services/workflow'
import type {
  GroupConversation,
  GroupTarget,
  GroupPart,
  GroupTaskTarget,
  QueueTask,
  Spec,
} from '../services/workflow'
import { AgentAvatar, ChatSendButton } from './shared'

type ReferencePart = Exclude<GroupPart, { type: 'text' }>
type Mention = { from: number; to: number; part: ReferencePart }
type Draft = { doc: string; mentions: readonly Mention[] }
type Query = { from: number; to: number; text: string }
type MentionCategoryKind = 'agent' | 'task' | 'spec'
type MentionCandidate = {
  kind: MentionCategoryKind
  id: string
  label: string
  subtitle?: string
  online: boolean
  agent?: Agent
  part: ReferencePart
}
type MentionCategoryGroup = {
  kind: MentionCategoryKind
  label: string
  items: MentionCandidate[]
}
type Submission = {
  id: string
  parts: GroupPart[]
  draft: Draft
  config?: ConfigOverrides
  explicit?: GroupTarget
  quote?: string
}
const drafts = new Map<string, Draft>()
const addMention = StateEffect.define<Mention>()
const addressedAgents = (items: readonly Mention[]) => [
  ...new Set(
    items.flatMap(({ part }) =>
      part.type === 'all' ? ['@所有人'] : part.type === 'mention' ? [part.agent_id] : [],
    ),
  ),
]
const mentions = StateField.define<readonly Mention[]>({
  create: () => [],
  update(previous, transaction) {
    const current = previous.flatMap((mention) => {
      let edited = false
      transaction.changes.iterChangedRanges((from, to) => {
        if (from < mention.to && to > mention.from) edited = true
      })
      return edited
        ? []
        : [
            {
              ...mention,
              from: transaction.changes.mapPos(mention.from, 1),
              to: transaction.changes.mapPos(mention.to, -1),
            },
          ]
    })
    for (const effect of transaction.effects) if (effect.is(addMention)) current.push(effect.value)
    return current.sort((a, b) => a.from - b.from)
  },
  provide: (field) =>
    EditorView.decorations.from(field, (items) =>
      Decoration.set(
        items.flatMap(({ from, to, part }) => [
          Decoration.mark({
            class: `group-mention group-mention-${part.type === 'reference' ? part.kind : part.type === 'all' ? 'all' : 'agent'}`,
          }).range(from, to),
          // Keep the trigger in the editable document, even when the icon replaces it visually.
          Decoration.mark({ class: 'mention-prefix' }).range(from, from + 1),
        ]),
      ),
    ),
})

function queryAt(state: EditorState): Query | undefined {
  const { head, empty } = state.selection.main
  if (!empty || state.field(mentions).some(({ from, to }) => from < head && head <= to)) return
  const line = state.doc.lineAt(head)
  const match = line.text
    .slice(0, head - line.from)
    .match(/(?:^|[^A-Za-z0-9_.%+@-])@([\p{L}\p{N}_-]*)$/u)
  if (match) return { from: head - match[1].length - 1, to: head, text: match[1] }
}

function partsFrom(state: EditorState): GroupPart[] {
  const items: GroupPart[] = []
  let start = 0
  for (const { from, to, part } of state.field(mentions)) {
    if (from > start) items.push({ type: 'text', text: state.sliceDoc(start, from) })
    items.push(part)
    start = to
  }
  if (start < state.doc.length) items.push({ type: 'text', text: state.sliceDoc(start) })
  return items
}

export function GroupComposer({
  requirementId,
  agents,
  mainAgent,
  codingAgents,
  reviewAgents,
  taskTargets,
  tasks,
  specs,
  target,
  onTarget,
  sendMode,
  onSent,
  onNotify,
  taskDraft,
  decisionEnabled,
}: {
  requirementId: string
  agents: Agent[]
  mainAgent?: string | null
  codingAgents: string[]
  reviewAgents: string[]
  taskTargets: GroupTaskTarget[]
  tasks: QueueTask[]
  specs: Spec[]
  target?: GroupConversation
  onTarget: (target?: GroupConversation) => void
  sendMode: string
  decisionEnabled: boolean
  taskDraft?: { title: string; description: string; agent: string }
  onNotify: (message: string) => void
  onSent: (quote?: string) => void
}) {
  const element = useRef<HTMLDivElement>(null)
  const editor = useRef<EditorView>(null)
  const listId = useId()
  const [query, setQuery] = useState<Query>()
  const [selected, setSelected] = useState(0)
  const [editorState, setEditorState] = useState<{
    scope: string
    empty: boolean
    recipients: string[]
  }>(() => {
    const draft = drafts.get(requirementId)
    const addressed = addressedAgents(draft?.mentions ?? [])
    return {
      scope: requirementId,
      empty: !draft?.doc.trim(),
      recipients: addressed,
    }
  })
  const initialDraft = drafts.get(requirementId)
  const initialAddressed = addressedAgents(initialDraft?.mentions ?? [])
  const empty = editorState.scope === requirementId ? editorState.empty : !initialDraft?.doc.trim()
  const addressed = editorState.scope === requirementId ? editorState.recipients : initialAddressed
  const online = agents.filter((agent) => agent.online)
  const all =
    addressed.includes('@所有人') || (initialDraft?.doc ?? '').trimStart().startsWith('@所有人')
  const mentioned = all ? online.map((agent) => agent.id) : addressed
  const recipients = mentioned.length
    ? mentioned
    : target?.agent_id
      ? [target.agent_id]
      : mainAgent
        ? [mainAgent]
        : online.length === 1
          ? [online[0].id]
          : []
  const reachable =
    recipients.length > 0 && recipients.every((id) => online.some((agent) => agent.id === id))
  const fixedCreate =
    !target &&
    !mentioned.length &&
    /^(添加任务|新建任务)[：:]\s*\S/.test((initialDraft?.doc ?? '').trim())
  const text = (initialDraft?.doc ?? '').trimStart()
  const direct = text.replace(/^(?:请让|请|让|麻烦|叫)\s*/, '').toLowerCase()
  const possibleAddress =
    !target &&
    !mentioned.length &&
    (/^(?:请|让)?\s*(?:大家|所有人|全员|各位)/.test(text) ||
      online.some((agent) => direct.startsWith(agent.id.toLowerCase())))
  const canSubmit =
    reachable ||
    fixedCreate ||
    possibleAddress ||
    (decisionEnabled && !target?.agent_id && !mentioned.length)
  const [taskForm, setTaskForm] = useState<
    { title: string; agent: string; description: string } | undefined
  >(taskDraft)
  const [lastTaskDraft, setLastTaskDraft] = useState(taskDraft)
  if (taskDraft !== lastTaskDraft) {
    setLastTaskDraft(taskDraft)
    if (taskDraft) setTaskForm(taskDraft)
  }
  const [creating, setCreating] = useState(false)
  async function createTask(start: boolean) {
    if (!taskForm || creating) return
    setCreating(true)
    try {
      const role = codingAgents.includes(taskForm.agent) ? 'coding' : 'review'
      const { task } = await workflowService.createTask(
        requirementId,
        taskForm.title,
        taskForm.description,
        role,
        taskForm.agent,
      )
      setTaskForm(undefined)
      if (start) await workflowService.taskAction(task.id, 'start')
      onNotify(start ? '任务已创建并提交执行' : '任务已创建')
    } catch (error) {
      onNotify(String(error))
    } finally {
      setCreating(false)
    }
  }
  const [sending, setSending] = useState(false)
  const busy = useRef(false)
  const historyNav = useRef<HistoryNavState>({
    scope: `group:${requirementId}`,
    index: -1,
    stashed: '',
  })
  const keyboard = useRef<(event: KeyboardEvent) => boolean>(() => false)
  const optionRefs = useRef(new Map<number, HTMLElement>())
  useEffect(() => {
    if (target) editor.current?.focus()
  }, [target])
  const needle = query ? query.text.toLocaleLowerCase() : ''
  const mentionGroups: MentionCategoryGroup[] = query
    ? (
        [
          {
            kind: 'agent' as const,
            label: 'Agent',
            items: [
              ...agents
                .filter((agent) => agent.name.toLocaleLowerCase().includes(needle))
                .map((agent) => ({
                  kind: 'agent' as const,
                  id: agent.id,
                  label: agent.name,
                  subtitle:
                    [
                      agent.id === mainAgent ? '主 Agent' : '',
                      codingAgents.includes(agent.id) ? 'Coding' : '',
                      reviewAgents.includes(agent.id) ? 'Review' : '',
                    ]
                      .filter(Boolean)
                      .join(' · ') ||
                    (agent.role && agent.role !== agent.name ? agent.role : undefined),
                  online: agent.online,
                  agent,
                  part: { type: 'mention', agent_id: agent.id, label: agent.name } as const,
                })),
              ...('所有人'.includes(needle)
                ? [
                    {
                      kind: 'agent' as const,
                      id: '@所有人',
                      label: '所有人',
                      subtitle: `${online.length} 位可用成员`,
                      online: online.length > 0,
                      part: { type: 'all' } as const,
                    },
                  ]
                : []),
            ],
          },
          {
            kind: 'task' as const,
            label: '任务',
            items: tasks
              .filter(
                (task) =>
                  !task.superseded &&
                  `${task.title} ${task.plan_id ?? ''}`.toLocaleLowerCase().includes(needle),
              )
              .map((task) => ({
                kind: 'task' as const,
                id: task.id,
                label: task.title,
                subtitle: [
                  task.status === 'running'
                    ? '执行中'
                    : task.status === 'done'
                      ? '已完成'
                      : task.error
                        ? '执行失败'
                        : task.paused
                          ? '已暂停'
                          : '待执行',
                  taskTargets.find((item) => item.task_id === task.id)?.agent_id,
                ]
                  .filter(Boolean)
                  .join(' · '),
                online: true,
                part: { type: 'reference', kind: 'task', id: task.id, label: task.title } as const,
              })),
          },
          {
            kind: 'spec' as const,
            label: 'Spec',
            items: specs
              .filter((spec) => spec.title.toLocaleLowerCase().includes(needle))
              .map((spec) => ({
                kind: 'spec' as const,
                id: spec.id,
                label: spec.title,
                online: true,
                part: { type: 'reference', kind: 'spec', id: spec.id, label: spec.title } as const,
              })),
          },
        ] satisfies MentionCategoryGroup[]
      ).filter((group) => group.items.length > 0)
    : []
  const candidates = mentionGroups.flatMap((group) => group.items)
  const index = candidates.length ? Math.min(selected, candidates.length - 1) : -1
  useEffect(() => {
    const input = editor.current?.contentDOM
    if (!input) return
    input.setAttribute('aria-expanded', String(index >= 0))
    if (index >= 0) {
      input.setAttribute('aria-controls', listId)
      input.setAttribute('aria-activedescendant', `${listId}-${index}`)
    } else {
      input.removeAttribute('aria-controls')
      input.removeAttribute('aria-activedescendant')
    }
  }, [index, listId])
  useEffect(() => {
    if (index < 0) return
    optionRefs.current.get(index)?.scrollIntoView({ block: 'nearest' })
  }, [index, query])
  function choose(candidate: MentionCandidate) {
    const view = editor.current
    if (!view || !query) return
    const inserted = `@${candidate.label}`
    view.dispatch({
      changes: { from: query.from, to: query.to, insert: inserted + ' ' },
      effects: addMention.of({
        from: query.from,
        to: query.from + inserted.length,
        part: candidate.part,
      }),
      selection: { anchor: query.from + inserted.length + 1 },
    })
    setQuery(undefined)
    view.focus()
  }
  const { pending, open, key } = useRequestSlot<Submission>(
    `rein:group:{instance}:${requirementId}`,
  )
  const pendingKey = pending ? key + ':edit:' + pending.id : ''
  const editStorage = useRef('')
  useEffect(() => {
    editStorage.current = pendingKey
    if (!pendingKey || !pending) return
    const view = editor.current
    if (!view || view.state.doc.length) return
    const raw = sessionStorage.getItem(pendingKey)
    const saved: Draft = raw ? JSON.parse(raw) : pending.draft
    if (saved.doc)
      view.dispatch({
        changes: { from: 0, insert: saved.doc },
        effects: saved.mentions.map((m) => addMention.of(m)),
      })
  }, [pendingKey, pending])

  async function send(discuss = false, action?: RequestAction) {
    const view = editor.current
    if (!view || busy.current || (!action && (!canSubmit || !view.state.doc.toString().trim())))
      return
    const submitted = view.state.doc
    const proposed: Submission = {
      id: crypto.randomUUID(),
      parts: partsFrom(view.state),
      draft: { doc: submitted.toString(), mentions: view.state.field(mentions) },
      explicit: discuss ? { type: 'discussion' } : undefined,
      quote: target?.id,
    }
    busy.current = true
    setSending(true)
    setQuery(undefined)
    try {
      const slot = await open()
      if (action && (!slot.saved || slot.saved.id !== pending?.id)) return
      const intent = slot.saved ?? proposed
      const clear = () => {
        if (!slot.clear(intent.id)) return false
        sessionStorage.removeItem(key + ':edit:' + intent.id)
        editStorage.current = ''
        return true
      }
      let accepted = false
      const same = JSON.stringify(intent.parts) === JSON.stringify(proposed.parts)
      if (slot.saved) {
        const result = await request<Receipt>(
          `/api/requirements/${requirementId}/chat/requests/${intent.id}`,
          { method: action === 'discard' ? 'DELETE' : 'GET' },
        )
        if (result.state === 'discarded') {
          clear()
          onNotify('原消息已放弃，草稿已保留')
          return
        }
        accepted = result.state === 'accepted'
        if (
          !accepted &&
          (action === 'check' || action === 'discard' || result.state !== 'missing')
        ) {
          onNotify('尚未查到原消息，请重试或放弃')
          return
        }
        if (
          !accepted &&
          action !== 'retry' &&
          (!same ||
            intent.quote !== proposed.quote ||
            intent.explicit?.type !== proposed.explicit?.type)
        ) {
          onNotify('请先核对上次提交，当前输入已保留')
          return
        }
      }
      if (!accepted) {
        if (!slot.save(intent)) return
        try {
          await workflowService.postGroupMessage(
            requirementId,
            intent.parts,
            intent.id,
            intent.config,
            intent.explicit,
            intent.quote,
          )
        } catch (error) {
          if (!slot.saved && error instanceof HttpError && error.status < 500) clear()
          throw error
        }
      }
      if (!clear()) return
      onSent(intent.quote)
      pushInputHistory(`group:${requirementId}`, intent.draft.doc)
      historyNav.current = { scope: `group:${requirementId}`, index: -1, stashed: '' }
      if (
        same &&
        (!proposed.quote || proposed.quote === intent.quote) &&
        editor.current === view &&
        view.state.doc === submitted
      ) {
        view.dispatch({ changes: { from: 0, to: submitted.length, insert: '' } })
        view.focus()
      } else if (!editor.current && drafts.get(requirementId)?.doc === intent.draft.doc) {
        drafts.delete(requirementId)
      }
      if (accepted) onNotify('已确认原群聊消息，无需重复发送')
    } catch (error) {
      onNotify(error instanceof Error ? error.message : '发送失败，消息已保留')
    } finally {
      busy.current = false
      setSending(false)
    }
  }
  useEffect(() => {
    keyboard.current = (event) => {
      if (event.isComposing) return false
      if (query && event.key === 'Escape') {
        setQuery(undefined)
        return true
      }
      if (event.key === 'Escape' && target && empty && !sending) {
        onTarget(undefined)
        return true
      }
      if (candidates.length && query) {
        if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
          const delta = event.key === 'ArrowDown' ? 1 : -1
          setSelected((prev) => {
            const current = Math.min(prev, candidates.length - 1)
            return (current + delta + candidates.length) % candidates.length
          })
          return true
        }
        if (
          (event.key === 'Enter' || event.key === 'Tab') &&
          !event.ctrlKey &&
          !event.metaKey &&
          !event.shiftKey
        ) {
          choose(candidates[index])
          return true
        }
      }
      if (
        (event.key === 'ArrowUp' || event.key === 'ArrowDown') &&
        !event.altKey &&
        !event.ctrlKey &&
        !event.metaKey &&
        !event.shiftKey &&
        !(candidates.length && query)
      ) {
        const view = editor.current
        if (view && view.state.selection.main.empty) {
          const pos = view.state.selection.main.head
          const line = view.state.doc.lineAt(pos)
          const onEdge =
            event.key === 'ArrowUp' ? line.number === 1 : line.number === view.state.doc.lines
          if (onEdge) {
            const scope = `group:${requirementId}`
            const result = stepInputHistory(
              historyNav.current,
              scope,
              event.key === 'ArrowUp' ? 'up' : 'down',
              view.state.doc.toString(),
            )
            if (result) {
              historyNav.current = result.nextState
              view.dispatch({
                changes: { from: 0, to: view.state.doc.length, insert: result.nextText },
                selection: { anchor: result.nextText.length },
              })
              return true
            }
          }
        }
      }
      if (
        event.key === 'Enter' &&
        !event.shiftKey &&
        !event.altKey &&
        (sendMode === 'Enter 发送' || event.metaKey || event.ctrlKey)
      ) {
        void send()
        return true
      }
      return false
    }
  })
  useEffect(() => {
    const draft = drafts.get(requirementId)
    if (!element.current) return
    const view = new EditorView({
      parent: element.current,
      state: EditorState.create({
        doc: draft?.doc ?? '',
        extensions: [
          mentions.init(() => draft?.mentions ?? []),
          EditorView.lineWrapping,
          keymap.of(defaultKeymap),
          EditorView.contentAttributes.of({
            'aria-label': '发送消息',
            'aria-autocomplete': 'list',
          }),
          placeholder('发送消息，@ 成员、任务或 Spec…'),
          Prec.highest(
            EditorView.domEventHandlers({
              keydown(event) {
                if (!keyboard.current(event)) return false
                event.preventDefault()
                return true
              },
              blur() {
                setQuery(undefined)
              },
            }),
          ),
          EditorView.updateListener.of((update) => {
            if (update.docChanged) {
              const doc = update.state.doc.toString()
              if (editStorage.current)
                sessionStorage.setItem(
                  editStorage.current,
                  JSON.stringify({ doc, mentions: update.state.field(mentions) }),
                )
              if (doc) drafts.set(requirementId, { doc, mentions: update.state.field(mentions) })
              else drafts.delete(requirementId)
              const addressed = addressedAgents(update.state.field(mentions))
              setEditorState({
                scope: requirementId,
                empty: !doc.trim(),
                recipients: addressed,
              })
            }
            if (update.docChanged || update.selectionSet) {
              setQuery(queryAt(update.state))
              if (update.docChanged) setSelected(0)
            }
          }),
        ],
      }),
    })
    editor.current = view
    return () => {
      editor.current = null
      view.destroy()
    }
  }, [requirementId])

  return (
    <>
      {pending && !sending && (
        <RequestNotice
          text={pending.draft.doc}
          busy={sending}
          act={(action) => void send(false, action)}
        />
      )}
      <Paper
        component="form"
        variant="outlined"
        className="composer group-composer"
        onSubmit={(event) => {
          event.preventDefault()
          void send()
        }}
      >
        {target && (
          <div className="group-conversation-target">
            <span>
              引用 {target.author} · {target.snippet}
            </span>
            <ButtonBase
              className="group-target-reset"
              aria-label="取消引用"
              onClick={() => onTarget(undefined)}
              disabled={sending}
            >
              ×
            </ButtonBase>
          </div>
        )}
        {taskForm && (
          <div className="group-task-form">
            <TextField
              size="small"
              label="任务标题"
              value={taskForm.title}
              onChange={(e) => setTaskForm({ ...taskForm, title: e.target.value })}
              disabled={creating}
            />
            <TextField
              size="small"
              select
              label="执行人"
              value={taskForm.agent}
              onChange={(e) => setTaskForm({ ...taskForm, agent: e.target.value })}
              disabled={creating}
            >
              {online
                .filter(
                  (agent) => codingAgents.includes(agent.id) || reviewAgents.includes(agent.id),
                )
                .map((agent) => (
                  <MenuItem key={agent.id} value={agent.id}>
                    {agent.name}
                  </MenuItem>
                ))}
            </TextField>
            <TextField
              size="small"
              multiline
              label="任务描述"
              value={taskForm.description}
              onChange={(e) => setTaskForm({ ...taskForm, description: e.target.value })}
              disabled={creating}
            />
            <Button disabled={creating} onClick={() => setTaskForm(undefined)}>
              取消
            </Button>
            <Button
              disabled={creating || !taskForm.title.trim() || !taskForm.agent}
              onClick={() => void createTask(false)}
            >
              仅创建
            </Button>
            <Button
              disabled={creating || !taskForm.title.trim() || !taskForm.agent}
              onClick={() => void createTask(true)}
            >
              创建并执行
            </Button>
          </div>
        )}
        {!!candidates.length && (
          <div className="group-mention-picker">
            <div
              className="group-mention-list"
              id={listId}
              role="listbox"
              aria-label="选择要 @ 的 Agent"
            >
              {(() => {
                let cursor = 0
                return mentionGroups.map((group) => {
                  const groupLabelId = `${listId}-group-${group.kind}`
                  return (
                    <div
                      key={group.kind}
                      className="group-mention-group"
                      role="group"
                      aria-labelledby={groupLabelId}
                    >
                      <div id={groupLabelId} className="group-mention-group-header">
                        {group.kind === 'task' ? (
                          <ListTodo size={12} aria-hidden="true" />
                        ) : group.kind === 'spec' ? (
                          <FileText size={12} aria-hidden="true" />
                        ) : (
                          <Bot size={12} aria-hidden="true" />
                        )}
                        <span>{group.label}</span>
                        <span className="group-mention-group-count">{group.items.length}</span>
                      </div>
                      {group.items.map((candidate) => {
                        const position = cursor++
                        const isSelected = index === position
                        return (
                          <div
                            key={`${candidate.kind}:${candidate.id}`}
                            className="group-mention-row"
                          >
                            <ButtonBase
                              ref={(node: HTMLButtonElement | null) => {
                                if (node) optionRefs.current.set(position, node)
                                else optionRefs.current.delete(position)
                              }}
                              className={`group-mention-item${isSelected ? ' is-selected' : ''}`}
                              role="option"
                              id={`${listId}-${position}`}
                              aria-selected={isSelected}
                              onMouseDown={(event) => event.preventDefault()}
                              onMouseMove={() => {
                                if (index !== position) setSelected(position)
                              }}
                              onClick={() => choose(candidate)}
                            >
                              {candidate.part.type === 'all' ? (
                                <Users size={20} />
                              ) : candidate.kind === 'agent' ? (
                                <AgentAvatar agent={candidate.agent} size={20} />
                              ) : candidate.kind === 'task' ? (
                                <ListTodo size={20} />
                              ) : (
                                <FileText size={20} />
                              )}
                              <span className="group-mention-item-main">
                                <span className="group-mention-item-name">{candidate.label}</span>
                                {candidate.subtitle && (
                                  <span className="group-mention-item-meta">
                                    {candidate.subtitle}
                                  </span>
                                )}
                              </span>
                              {!candidate.online && (
                                <small className="group-mention-offline">离线</small>
                              )}
                              {isSelected && (
                                <CornerDownLeft
                                  size={12}
                                  className="group-mention-enter"
                                  aria-hidden="true"
                                />
                              )}
                            </ButtonBase>
                          </div>
                        )
                      })}
                    </div>
                  )
                })
              })()}
            </div>
            <div className="group-mention-footer" aria-hidden="true">
              <span>↑↓ 选择</span>
              <span>Enter 确认</span>
              <span>Esc 关闭</span>
            </div>
          </div>
        )}
        <div
          ref={element}
          className="group-compose-editor"
          onMouseDown={(event) => {
            if (event.target === event.currentTarget) {
              event.preventDefault()
              editor.current?.focus()
            }
          }}
        />
        <div className="composer-actions">
          <ComposerPlusMenu
            disabled={sending || creating}
            onCreateTask={() => {
              const description = editor.current?.state.doc.toString() ?? ''
              setTaskForm({
                title: description.trim().slice(0, 80),
                description,
                agent:
                  online.find(
                    (agent) => codingAgents.includes(agent.id) || reviewAgents.includes(agent.id),
                  )?.id ?? '',
              })
            }}
          />
          <span className="spacer" />
          {
            <span className="group-target-hint" aria-live="polite">
              {fixedCreate
                ? '创建待办'
                : all
                  ? `所有可用成员（${online.length}）`
                  : !mentioned.length && !target && !empty && canSubmit
                    ? '自动选择收件人'
                    : reachable
                      ? recipients
                          .map((id) => agents.find((agent) => agent.id === id)?.name ?? id)
                          .join('、')
                      : recipients.length
                        ? '成员不可用，请重选'
                        : decisionEnabled
                          ? '智能路由'
                          : '用 @ 选择成员'}
            </span>
          }
          {!target && mentioned.length >= 2 && reachable && (
            <Button size="small" disabled={empty || sending} onClick={() => void send(true)}>
              发起讨论
            </Button>
          )}
          <ChatSendButton
            label="发送消息按钮"
            sendMode={sendMode}
            disabled={empty || sending || !canSubmit}
            className="send-button"
          />
        </div>
      </Paper>
    </>
  )
}
