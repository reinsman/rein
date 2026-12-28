import { useEffect } from 'react'
import { HttpError, request } from '../services/localService'
import type { ConfigOverrides } from '../services/acpConfig'

type DirectIntent = {
  id: string
  body: string
  config?: ConfigOverrides
  target?: string
}

let instance: Promise<string> | undefined
function instanceId() {
  instance ??= request<{ id: string }>('/api/instance')
    .then(({ id }) => id)
    .catch((error) => {
      instance = undefined
      throw error
    })
  return instance
}

// Resolve the original direct request before considering an active-turn Queue.
// Keep the request ID and submitted config across remounts and response loss.
export function useDirectIntent(scope: string, restore: (body: string) => void) {
  const storageKey = async () => `rein:direct:${await instanceId()}:${scope}`
  useEffect(() => {
    let disposed = false
    void instanceId()
      .then((id) => {
        if (disposed) return
        const raw = sessionStorage.getItem(`rein:direct:${id}:${scope}`)
        if (raw) restore((JSON.parse(raw) as DirectIntent).body)
      })
      .catch(() => {
        /* A failed lookup is retried before sending. */
      })
    return () => {
      disposed = true
    }
  }, [scope, restore])

  return async function send(
    body: string,
    target: string | undefined,
    config: ConfigOverrides | undefined,
    route: () => Promise<'chat' | 'confirmed' | 'preserved'>,
    post: (intent: DirectIntent) => Promise<string | undefined>,
  ) {
    const key = await storageKey()
    const raw = sessionStorage.getItem(key)
    const previous: DirectIntent | null = raw ? JSON.parse(raw) : null
    if (previous) {
      const { run } = await request<{ run: { id: string; session: string } | null }>(
        `/api/run-requests/${previous.id}`,
      )
      if (sessionStorage.getItem(key) !== raw) return { confirmed: false }
      if (run && previous.target) {
        sessionStorage.removeItem(key)
        return { confirmed: previous.body === body }
      }
      if (previous.body !== body) {
        throw new Error('上次发送仍待确认，请先重试原消息。')
      }
    } else {
      const result = await route()
      if (result !== 'chat') return { confirmed: result === 'confirmed' }
    }
    const intent = previous ?? { id: crypto.randomUUID(), body, target, config }
    sessionStorage.setItem(key, JSON.stringify(intent))
    try {
      const nextKey = await post(intent)
      sessionStorage.removeItem(key)
      return { confirmed: true, nextKey }
    } catch (error) {
      if (error instanceof HttpError && error.status >= 400 && error.status < 500) {
        sessionStorage.removeItem(key)
      }
      throw error
    }
  }
}
