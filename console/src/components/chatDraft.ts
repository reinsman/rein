import { createContext, useCallback, useContext } from 'react'
import type { Dispatch, KeyboardEvent, SetStateAction } from 'react'
import { pushInputHistory, textareaCaretOnEdge, useInputHistory } from './inputHistory'

type Draft = { text: string; sending: boolean }
const emptyDraft: Draft = { text: '', sending: false }
export type ChatDrafts = ReadonlyMap<string, Draft>
export const ChatDraftContext = createContext<
  [ChatDrafts, Dispatch<SetStateAction<ChatDrafts>>] | null
>(null)

function writeDraft(drafts: Map<string, Draft>, key: string, draft: Draft) {
  if (draft.text || draft.sending) drafts.set(key, draft)
  else drafts.delete(key)
}

export function useChatDraft(key: string) {
  const context = useContext(ChatDraftContext)
  if (!context) throw new Error('ChatDraftContext provider is missing')
  const [drafts, setDrafts] = context
  const { text: draft, sending } = drafts.get(key) ?? emptyDraft
  const history = useInputHistory(`chat:${key}`)
  function update(patch: Partial<Draft>) {
    setDrafts((previous) => {
      const next = new Map(previous)
      writeDraft(next, key, { ...(previous.get(key) ?? emptyDraft), ...patch })
      return next
    })
  }
  const restoreDraft = useCallback(
    (text: string) => {
      setDrafts((previous) => {
        if (previous.get(key)?.text) return previous
        const next = new Map(previous)
        writeDraft(next, key, { ...(previous.get(key) ?? emptyDraft), text })
        return next
      })
    },
    [key, setDrafts],
  )
  function handleHistoryKeyDown(
    event: KeyboardEvent<HTMLInputElement | HTMLTextAreaElement>,
  ): boolean {
    if (
      (event.key !== 'ArrowUp' && event.key !== 'ArrowDown') ||
      event.nativeEvent.isComposing ||
      event.altKey ||
      event.ctrlKey ||
      event.metaKey ||
      event.shiftKey
    )
      return false
    const target = event.currentTarget
    const direction = event.key === 'ArrowUp' ? 'up' : 'down'
    if (!textareaCaretOnEdge(target, direction === 'up' ? 'first' : 'last')) return false
    const handled = history.handleArrow(direction, draft, (text) => {
      update({ text })
      window.requestAnimationFrame(() => {
        target.setSelectionRange(text.length, text.length)
      })
    })
    if (handled) event.preventDefault()
    return handled
  }
  function finishSend(nextKey = key, submitted = draft) {
    if (submitted.trim()) pushInputHistory(`chat:${key}`, submitted)
    history.reset()
    setDrafts((previous) => {
      const current = previous.get(key)
      const destination = previous.get(nextKey) ?? emptyDraft
      if (!current?.text) return previous
      const edited = current.text !== submitted
      if (edited && (nextKey === key || destination.text)) return previous
      const next = new Map(previous)
      writeDraft(next, key, { ...current, text: '' })
      if (edited) writeDraft(next, nextKey, { ...destination, text: current.text })
      return next
    })
  }
  return {
    draft,
    restoreDraft,
    setDraft: (text: string) => {
      history.reset()
      update({ text })
    },
    sending,
    setSending: (sending: boolean) => update({ sending }),
    finishSend,
    handleHistoryKeyDown,
  }
}

export const steerShortcut = /^Mac/.test(navigator.platform) ? '⌘+Enter' : 'Ctrl+Enter'

export function chatEnter(event: KeyboardEvent, active: boolean, sendMode: string) {
  if (event.key !== 'Enter' || event.nativeEvent.isComposing || event.shiftKey || event.altKey)
    return
  const shortcut = event.ctrlKey || event.metaKey
  if (!active && !shortcut && sendMode !== 'Enter 发送') return
  event.preventDefault()
  return active && shortcut ? 'steer' : 'send'
}
