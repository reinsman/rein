import { useEffect, useMemo, useState, useSyncExternalStore } from 'react'
import { request } from '../services/localService'

export type RequestAction = 'check' | 'discard' | 'retry'
export type Receipt = { state: 'missing' | 'accepted' | 'discarded' | 'legacy' | 'deleted' }

function subscribe(listener: () => void) {
  window.addEventListener('rein-pending', listener)
  return () => window.removeEventListener('rein-pending', listener)
}

export function useTabValue(key: string) {
  return useSyncExternalStore(subscribe, () => (key ? sessionStorage.getItem(key) : null))
}

export function storeTabValue(key: string, value: string | null) {
  if (value === null) sessionStorage.removeItem(key)
  else sessionStorage.setItem(key, value)
  window.dispatchEvent(new Event('rein-pending'))
}

// The operation lives as long as the tab, including when its editor is unmounted.
// Check the daemon identity again before acting on a saved request.
export function useRequestSlot<T extends { id: string }>(scope: string) {
  const [instance, setInstance] = useState('')
  useEffect(() => {
    let live = true
    void request<{ id: string }>('/api/instance')
      .then(({ id }) => {
        if (live) setInstance(id)
      })
      .catch(() => {})
    return () => {
      live = false
    }
  }, [])
  const key = instance ? scope.replace('{instance}', instance) : ''
  const raw = useTabValue(key)
  const pending = useMemo<T | null>(() => (raw ? JSON.parse(raw) : null), [raw])
  async function open() {
    const { id } = await request<{ id: string }>('/api/instance')
    if (instance && id !== instance) throw new Error('本机服务已切换，请刷新后重新核对目标。')
    if (!instance) setInstance(id)
    const name = scope.replace('{instance}', id)
    const read = (): T | null => JSON.parse(sessionStorage.getItem(name) ?? 'null')
    const saved = read()
    function save(value: T) {
      if (read()?.id !== saved?.id) return false
      storeTabValue(name, JSON.stringify(value))
      return true
    }
    return {
      saved,
      save,
      clear: (expected: string) => {
        if (read()?.id !== expected) return false
        storeTabValue(name, null)
        return true
      },
    }
  }
  return { key, pending, open }
}
