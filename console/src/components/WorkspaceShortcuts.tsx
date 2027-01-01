import { useEffect, useEffectEvent } from 'react'
import { desktop, available, chord, type Bindings, type Command } from '../shortcuts'

interface Props {
  bindings: Bindings
  searchOpen: boolean
  actions: Partial<Record<Command, () => void>>
}
export function WorkspaceShortcuts({ bindings, searchOpen, actions }: Props) {
  const handle = useEffectEvent((event: KeyboardEvent | CustomEvent<Command>) => {
    const native = event instanceof CustomEvent
    if (event.defaultPrevented || (!native && event.repeat)) return
    const key = native ? '' : chord(event)
    const command = available.find(({ id }) =>
      native ? desktop && event.detail === id : key && bindings[id] === key,
    )
    if (!command) return
    const run = actions[command.id]
    if (!run) return
    if (searchOpen) {
      if (command.id !== 'search') return
    } else if (
      document.querySelector(
        '.MuiModal-root:not([aria-hidden="true"]), [role="dialog"]:not([aria-hidden="true"])',
      )
    )
      return
    if (
      !native &&
      event.target instanceof Element &&
      !event.metaKey &&
      !event.ctrlKey &&
      event.target.closest(
        'input, textarea, select, [contenteditable], [role="textbox"], [role="combobox"]',
      )
    )
      return
    event.preventDefault()
    event.stopPropagation()
    run()
  })
  useEffect(() => {
    if (!desktop) return
    window
      .__REIN_SYNC_SHORTCUTS__?.(bindings)
      .catch((error) => console.warn('无法同步原生快捷键，继续使用页面按键监听', error))
  }, [bindings])
  useEffect(() => {
    let composing = false
    const start = () => {
      composing = true
    }
    const end = () => {
      composing = false
    }
    const listener = (event: KeyboardEvent | CustomEvent<Command>) => {
      if (!composing) handle(event)
    }
    window.addEventListener('compositionstart', start, true)
    window.addEventListener('compositionend', end, true)
    window.addEventListener('blur', end)
    window.addEventListener('rein:shortcut', listener)
    window.addEventListener('keydown', listener, true)
    return () => {
      window.removeEventListener('compositionstart', start, true)
      window.removeEventListener('compositionend', end, true)
      window.removeEventListener('blur', end)
      window.removeEventListener('rein:shortcut', listener)
      window.removeEventListener('keydown', listener, true)
    }
  }, [])
  return null
}
