import type { SessionInboxSnapshot } from './localService'

type ConnectionListener = {
  onOpen?: () => void
  onError?: () => void
}

type AgentListener = {
  sessionId?: string
  onUpdate: (rawRecord: unknown) => void
  onSessionsDeleted?: (ids: string[]) => void
  onStreamError?: (error: string) => void
  onOpen?: () => void
  onError?: () => void
}

type SessionInboxListener = {
  onOpen?: () => void
  onSnapshot: (snapshot: SessionInboxSnapshot) => void
  onError?: (error: string) => void
}

type SpecListener = {
  onRevision: () => void
  onError?: (error: string) => void
  onConnectionError?: () => void
}

type GroupListener = {
  onRevision: () => void
  onError?: (error: string) => void
  onConnectionError?: () => void
}

const GLOBAL_EVENTS = [
  'agents',
  'projects',
  'roles',
  'spec-index',
  'task-index',
  'chat-mentions',
  'pending-actions',
] as const

const clientId =
  typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function'
    ? crypto.randomUUID()
    : `client-${Math.random().toString(36).slice(2)}-${Date.now()}`

let source: EventSource | undefined
let syncScheduled = false
let lastPayload = ''
let pendingActions: string | undefined

const globalHandlers = new Map<string, Set<(data: string) => void>>()
const connectionHandlers = new Set<ConnectionListener>()
const agentHandlers = new Map<string, Set<AgentListener>>()
const sessionHandlers = new Map<string, Set<SessionInboxListener>>()
const specHandlers = new Map<string, Set<SpecListener>>()
const groupHandlers = new Map<string, Set<GroupListener>>()

function buildSubscriptionPayload() {
  return JSON.stringify({
    client_id: clientId,
    agents: Array.from(agentHandlers.keys()).sort(),
    sessions: [
      ...new Set([
        ...sessionHandlers.keys(),
        ...Array.from(agentHandlers.values()).flatMap((set) =>
          [...set].flatMap((listener) => (listener.sessionId ? [listener.sessionId] : [])),
        ),
      ]),
    ].sort(),
    specs: Array.from(specHandlers.keys()).sort(),
    groups: Array.from(groupHandlers.keys()).sort(),
  })
}

let syncing = false
let retryTimer: number | undefined
let generation = 0

async function sendSubscriptions(force = false) {
  syncScheduled = false
  if (force) lastPayload = ''
  if (syncing || source?.readyState !== EventSource.OPEN) return
  const payload = buildSubscriptionPayload()
  if (payload === lastPayload) return
  const current = generation
  syncing = true
  try {
    const response = await fetch('/api/events/subscriptions', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: payload,
      signal: AbortSignal.timeout(10000),
    })
    if (!response.ok) throw new Error(`订阅失败 (${response.status})`)
    if (current !== generation) return
    lastPayload = payload
    window.clearTimeout(retryTimer)
    for (const listener of connectionHandlers) listener.onOpen?.()
    for (const set of agentHandlers.values()) {
      for (const listener of set) listener.onOpen?.()
    }
    for (const set of sessionHandlers.values()) {
      for (const listener of set) listener.onOpen?.()
    }
  } catch {
    if (current !== generation) return
    lastPayload = ''
    for (const set of agentHandlers.values()) {
      for (const listener of set) listener.onStreamError?.('订阅失败，正在重新同步。')
    }
    for (const set of sessionHandlers.values()) {
      for (const listener of set) listener.onError?.('订阅失败，正在重新同步。')
    }
    window.clearTimeout(retryTimer)
    retryTimer = window.setTimeout(() => void sendSubscriptions(true), 1000)
  } finally {
    syncing = false
    if (current !== generation || (lastPayload && buildSubscriptionPayload() !== lastPayload))
      scheduleSync()
  }
}

function scheduleSync() {
  if (syncScheduled) return
  syncScheduled = true
  queueMicrotask(() => sendSubscriptions(false))
}

window.addEventListener('offline', () => {
  if (!source) return
  const stream = source
  source = undefined
  pendingActions = undefined
  stream.close()
  stream.dispatchEvent(new Event('error'))
})
window.addEventListener('online', () => {
  ensureConnected()
  void sendSubscriptions(true)
})
document.addEventListener('visibilitychange', () => {
  if (document.hidden) return
  if (!source || source.readyState === EventSource.CLOSED) {
    source = undefined
    ensureConnected()
  } else if (!lastPayload) {
    void sendSubscriptions(true)
  }
})

function ensureConnected() {
  if (source) return
  const es = new EventSource(`/api/events?client_id=${encodeURIComponent(clientId)}`)
  source = es

  es.onopen = () => {
    generation++
    void sendSubscriptions(true)
  }
  es.onerror = () => {
    generation++
    lastPayload = ''
    for (const set of sessionHandlers.values()) {
      for (const listener of set) listener.onError?.('实时连接已断开，正在重连。')
    }
    for (const listener of connectionHandlers) listener.onError?.()
    for (const set of agentHandlers.values()) {
      for (const listener of set) listener.onError?.()
    }
    for (const set of specHandlers.values()) {
      for (const listener of set) listener.onConnectionError?.()
    }
    for (const set of groupHandlers.values()) {
      for (const listener of set) listener.onConnectionError?.()
    }
  }

  for (const name of GLOBAL_EVENTS) {
    es.addEventListener(name, (event) => {
      const data = (event as MessageEvent<string>).data
      if (name === 'pending-actions') pendingActions = data
      const listeners = globalHandlers.get(name)
      if (!listeners) return
      for (const handler of listeners) handler(data)
    })
  }

  es.addEventListener('agent_update', (event) => {
    try {
      const payload = JSON.parse((event as MessageEvent<string>).data) as {
        agent: string
        record: unknown
      }
      const listeners = agentHandlers.get(payload.agent)
      if (!listeners) return
      for (const listener of listeners) listener.onUpdate(payload.record)
    } catch {
      // ignore malformed frame
    }
  })

  es.addEventListener('agent_sessions_deleted', (event) => {
    try {
      const payload = JSON.parse((event as MessageEvent<string>).data) as {
        agent: string
        ids: string[]
      }
      const listeners = agentHandlers.get(payload.agent)
      if (!listeners) return
      for (const listener of listeners) listener.onSessionsDeleted?.(payload.ids)
    } catch {
      // ignore malformed frame
    }
  })

  es.addEventListener('agent_stream_error', (event) => {
    try {
      const payload = JSON.parse((event as MessageEvent<string>).data) as {
        agent: string
        error: string
      }
      const listeners = agentHandlers.get(payload.agent)
      if (!listeners) return
      for (const listener of listeners) listener.onStreamError?.(payload.error)
    } catch {
      // ignore malformed frame
    }
  })

  es.addEventListener('session_inbox', (event) => {
    try {
      const payload = JSON.parse((event as MessageEvent<string>).data) as {
        session_id: string
        snapshot: SessionInboxSnapshot
      }
      const listeners = sessionHandlers.get(payload.session_id)
      if (!listeners) return
      for (const listener of listeners) listener.onSnapshot(payload.snapshot)
    } catch {
      // ignore malformed frame
    }
  })

  es.addEventListener('session_inbox_error', (event) => {
    try {
      const payload = JSON.parse((event as MessageEvent<string>).data) as {
        session_id: string
        error: string
      }
      const listeners = sessionHandlers.get(payload.session_id)
      if (!listeners) return
      for (const listener of listeners) listener.onError?.(payload.error)
    } catch {
      // ignore malformed frame
    }
  })

  es.addEventListener('spec_revision', (event) => {
    try {
      const payload = JSON.parse((event as MessageEvent<string>).data) as { spec_id: string }
      const listeners = specHandlers.get(payload.spec_id)
      if (!listeners) return
      for (const listener of listeners) listener.onRevision()
    } catch {
      // ignore malformed frame
    }
  })

  es.addEventListener('spec_error', (event) => {
    try {
      const payload = JSON.parse((event as MessageEvent<string>).data) as {
        spec_id: string
        error: string
      }
      const listeners = specHandlers.get(payload.spec_id)
      if (!listeners) return
      for (const listener of listeners) listener.onError?.(payload.error)
    } catch {
      // ignore malformed frame
    }
  })

  es.addEventListener('group_revision', (event) => {
    try {
      const payload = JSON.parse((event as MessageEvent<string>).data) as {
        requirement_id: string
      }
      const listeners = groupHandlers.get(payload.requirement_id)
      if (!listeners) return
      for (const listener of listeners) listener.onRevision()
    } catch {
      // ignore malformed frame
    }
  })

  es.addEventListener('group_error', (event) => {
    try {
      const payload = JSON.parse((event as MessageEvent<string>).data) as {
        requirement_id: string
        error: string
      }
      const listeners = groupHandlers.get(payload.requirement_id)
      if (!listeners) return
      for (const listener of listeners) listener.onError?.(payload.error)
    } catch {
      // ignore malformed frame
    }
  })
}

function addTopicListener<T>(map: Map<string, Set<T>>, key: string, listener: T) {
  ensureConnected()
  let set = map.get(key)
  if (!set) {
    set = new Set<T>()
    map.set(key, set)
  }
  set.add(listener)
  scheduleSync()
  return () => {
    const current = map.get(key)
    if (!current) return
    current.delete(listener)
    if (current.size === 0) {
      map.delete(key)
    }
    scheduleSync()
  }
}

export const sseHub = {
  subscribeGlobal(eventName: (typeof GLOBAL_EVENTS)[number], handler: (data: string) => void) {
    ensureConnected()
    let set = globalHandlers.get(eventName)
    if (!set) {
      set = new Set()
      globalHandlers.set(eventName, set)
    }
    set.add(handler)
    if (eventName === 'pending-actions' && pendingActions) handler(pendingActions)
    return () => {
      set?.delete(handler)
      if (eventName === 'pending-actions' && !set?.size) pendingActions = undefined
    }
  },
  subscribeConnection(listener: ConnectionListener) {
    ensureConnected()
    connectionHandlers.add(listener)
    return () => {
      connectionHandlers.delete(listener)
    }
  },
  retry() {
    void sendSubscriptions(true)
  },
  subscribeAgent(agentName: string, listener: AgentListener) {
    return addTopicListener(agentHandlers, agentName, listener)
  },
  subscribeSessionInbox(sessionId: string, listener: SessionInboxListener) {
    return addTopicListener(sessionHandlers, sessionId, listener)
  },
  subscribeSpec(specId: string, listener: SpecListener) {
    return addTopicListener(specHandlers, specId, listener)
  },
  subscribeGroup(requirementId: string, listener: GroupListener) {
    return addTopicListener(groupHandlers, requirementId, listener)
  },
}
