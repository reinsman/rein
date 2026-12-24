import { useRef } from 'react'

export const MAX_INPUT_HISTORY = 20
const STORAGE_KEY = 'rein.inputHistory.v1'

type HistoryMap = Record<string, string[]>

function readAll(): HistoryMap {
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY)
    if (!raw) return {}
    const parsed = JSON.parse(raw) as unknown
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {}
    return parsed as HistoryMap
  } catch {
    return {}
  }
}

function writeAll(map: HistoryMap) {
  try {
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify(map))
  } catch {
    // Ignore storage quota or private-mode errors.
  }
}

export function getInputHistory(scope: string): string[] {
  const entries = readAll()[scope]
  return Array.isArray(entries) ? entries.filter((item): item is string => typeof item === 'string') : []
}

export function pushInputHistory(scope: string, raw: string) {
  const text = raw.trim()
  if (!text) return
  const map = readAll()
  const existing = Array.isArray(map[scope])
    ? map[scope].filter((item): item is string => typeof item === 'string')
    : []
  const deduped = existing.filter((item) => item !== text)
  deduped.push(text)
  map[scope] = deduped.slice(-MAX_INPUT_HISTORY)
  writeAll(map)
}

export type HistoryNavState = {
  scope: string
  index: number // -1 means editing live draft (not browsing history)
  stashed: string
}

export function stepInputHistory(
  state: HistoryNavState,
  scope: string,
  direction: 'up' | 'down',
  currentText: string,
): { nextState: HistoryNavState; nextText: string } | null {
  const entries = getInputHistory(scope)
  if (!entries.length) return null
  const active = state.scope === scope ? state : { scope, index: -1, stashed: '' }
  if (direction === 'up') {
    if (active.index === -1) {
      const nextIndex = entries.length - 1
      return {
        nextState: { scope, index: nextIndex, stashed: currentText },
        nextText: entries[nextIndex],
      }
    }
    if (active.index <= 0) return null
    const nextIndex = active.index - 1
    return {
      nextState: { ...active, index: nextIndex },
      nextText: entries[nextIndex],
    }
  }
  if (active.index === -1) return null
  const nextIndex = active.index + 1
  if (nextIndex >= entries.length) {
    return {
      nextState: { scope, index: -1, stashed: '' },
      nextText: active.stashed,
    }
  }
  return {
    nextState: { ...active, index: nextIndex },
    nextText: entries[nextIndex],
  }
}

export function textareaCaretOnEdge(
  el: HTMLTextAreaElement | HTMLInputElement,
  edge: 'first' | 'last',
) {
  const start = el.selectionStart ?? 0
  const end = el.selectionEnd ?? 0
  if (start !== end) return false
  if (edge === 'first') return !el.value.slice(0, start).includes('\n')
  return !el.value.slice(end).includes('\n')
}

export function useInputHistory(scope: string) {
  const nav = useRef<HistoryNavState>({ scope, index: -1, stashed: '' })
  function reset() {
    nav.current = { scope, index: -1, stashed: '' }
  }
  function handleArrow(
    direction: 'up' | 'down',
    currentText: string,
    apply: (text: string) => void,
  ): boolean {
    const result = stepInputHistory(nav.current, scope, direction, currentText)
    if (!result) return false
    nav.current = result.nextState
    apply(result.nextText)
    return true
  }
  return { reset, handleArrow }
}
