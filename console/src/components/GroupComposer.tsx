import { ComposerConfig } from './ComposerConfig'
import { ComposerPlusMenu } from './ComposerPlusMenu'
import type { ConfigOverrides } from '../services/acpConfig'
import { defaultKeymap } from '@codemirror/commands'
import { EditorState, Prec, StateEffect, StateField } from '@codemirror/state'
import { Decoration, EditorView, keymap, placeholder } from '@codemirror/view'
import { ButtonBase, Paper } from '@mui/material'
import { Bot, CornerDownLeft } from 'lucide-react'
import { useEffect, useId, useRef, useState } from 'react'
import type { Agent } from '../types'
import type { GroupPart } from '../services/workflow'
import { AgentAvatar, ChatSendButton } from './shared'

type Mention = { from: number; to: number; agent: string }
type Draft = { doc: string; mentions: readonly Mention[] }
type Query = { from: number; to: number; text: string }
type MentionCategoryKind = 'agent'
type MentionCandidate = {
  kind: 'agent'
  id: string
  label: string
  subtitle?: string
  online: boolean
  agent: Agent
}
type MentionCategoryGroup = {
  kind: MentionCategoryKind
  label: string
  items: MentionCandidate[]
}
const drafts = new Map<string, Draft>()
const addMention = StateEffect.define<Mention>()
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
        items.map(({ from, to }) => Decoration.mark({ class: 'group-mention' }).range(from, to)),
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
  for (const { from, to, agent } of state.field(mentions)) {
    if (from > start) items.push({ type: 'text', text: state.sliceDoc(start, from) })
    items.push({ type: 'mention', agent_id: agent })
    start = to
  }
  if (start < state.doc.length) items.push({ type: 'text', text: state.sliceDoc(start) })
  return items
}

export function GroupComposer({
  requirementId,
  agents,
  sendMode,
  onSend,
}: {
  requirementId: string
  agents: Agent[]
  sendMode: string
  onSend: (parts: GroupPart[], config?: ConfigOverrides) => Promise<boolean>
}) {
  const element = useRef<HTMLDivElement>(null)
  const editor = useRef<EditorView>(null)
  const listId = useId()
  const [query, setQuery] = useState<Query>()
  const [selected, setSelected] = useState(0)
  const [editorState, setEditorState] = useState<{
    scope: string
    empty: boolean
    recipient: string
  }>(() => {
    const draft = drafts.get(requirementId)
    const addressed = [...new Set((draft?.mentions ?? []).map((item) => item.agent))]
    return {
      scope: requirementId,
      empty: !draft?.doc.trim(),
      recipient: addressed.length === 1 ? addressed[0] : '',
    }
  })
  const initialDraft = drafts.get(requirementId)
  const initialAddressed = [...new Set((initialDraft?.mentions ?? []).map((item) => item.agent))]
  const empty =
    editorState.scope === requirementId ? editorState.empty : !initialDraft?.doc.trim()
  const recipient =
    editorState.scope === requirementId
      ? editorState.recipient
      : initialAddressed.length === 1
        ? initialAddressed[0]
        : ''
  const [sending, setSending] = useState(false)
  const configScope = `${requirementId}:${recipient}`
  const [configEntry, setConfigEntry] = useState<{ scope: string; value: ConfigOverrides }>({
    scope: configScope,
    value: {},
  })
  const config = configEntry.scope === configScope ? configEntry.value : {}
  const setConfig = (value: ConfigOverrides) => setConfigEntry({ scope: configScope, value })
  const busy = useRef(false)
  const keyboard = useRef<(event: KeyboardEvent) => boolean>(() => false)
  const optionRefs = useRef(new Map<number, HTMLElement>())
  const needle = query ? query.text.toLocaleLowerCase() : ''
  const mentionGroups: MentionCategoryGroup[] = query
    ? (
        [
          {
            kind: 'agent' as const,
            label: 'Agent',
            items: agents
              .filter((agent) => agent.name.toLocaleLowerCase().includes(needle))
              .map((agent) => ({
                kind: 'agent' as const,
                id: agent.id,
                label: agent.name,
                subtitle: agent.role && agent.role !== agent.name ? agent.role : undefined,
                online: agent.online,
                agent,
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
    const { agent } = candidate
    const inserted = `@${agent.name}`
    view.dispatch({
      changes: { from: query.from, to: query.to, insert: inserted + ' ' },
      effects: addMention.of({
        from: query.from,
        to: query.from + inserted.length,
        agent: agent.id,
      }),
      selection: { anchor: query.from + inserted.length + 1 },
    })
    setQuery(undefined)
    view.focus()
  }
  async function send() {
    const view = editor.current
    if (!view || busy.current || !view.state.doc.toString().trim()) return
    const submitted = view.state.doc
    busy.current = true
    setSending(true)
    setQuery(undefined)
    try {
      if (await onSend(partsFrom(view.state), recipient ? config : undefined)) {
        if (editor.current === view && view.state.doc === submitted) {
          view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: '' } })
          view.focus()
        } else if (!editor.current && drafts.get(requirementId)?.doc === submitted.toString()) {
          drafts.delete(requirementId)
        }
      }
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
          placeholder('发消息到群聊… 输入 @ 引用对象'),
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
              if (doc) drafts.set(requirementId, { doc, mentions: update.state.field(mentions) })
              else drafts.delete(requirementId)
              const addressed = [...new Set(update.state.field(mentions).map((item) => item.agent))]
              setEditorState({
                scope: requirementId,
                empty: !doc.trim(),
                recipient: addressed.length === 1 ? addressed[0] : '',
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
    <Paper
      component="form"
      variant="outlined"
      className="composer group-composer"
      onSubmit={(event) => {
        event.preventDefault()
        void send()
      }}
    >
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
                      <Bot size={12} aria-hidden="true" />
                      <span>{group.label}</span>
                      <span className="group-mention-group-count">{group.items.length}</span>
                    </div>
                    {group.items.map((candidate) => {
                      const position = cursor++
                      const isSelected = index === position
                      return (
                        <ButtonBase
                          key={`${candidate.kind}:${candidate.id}`}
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
                          <AgentAvatar agent={candidate.agent} size={20} />
                          <span className="group-mention-item-main">
                            <span className="group-mention-item-name">{candidate.label}</span>
                            {candidate.subtitle && (
                              <span className="group-mention-item-meta">{candidate.subtitle}</span>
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
        <ComposerPlusMenu disabled={sending} />
        {recipient && (
          <ComposerConfig
            agent={recipient}
            session=""
            active={false}
            draft={config}
            onDraft={setConfig}
          />
        )}
        <span className="spacer" />
        <ChatSendButton
          label="发送消息按钮"
          sendMode={sendMode}
          disabled={empty || sending}
          className="send-button"
        />
      </div>
    </Paper>
  )
}
