import { useCallback, useEffect, useState } from 'react'
import { localService, type SessionInboxSnapshot } from '../services/localService'

export function useSessionInbox(sessionId: string | undefined, active: boolean, tick: number) {
  const [snapshot, setSnapshot] = useState<SessionInboxSnapshot | null>(null)
  const [busyId, setBusyId] = useState<string | null>(null)
  const [resuming, setResuming] = useState(false)
  const [inboxError, setInboxError] = useState('')

  const reload = useCallback(
    async (signal?: AbortSignal) => {
      if (!sessionId) return
      try {
        const next = await localService.sessionInbox(sessionId, signal)
        setSnapshot(next)
        setInboxError('')
      } catch (err) {
        if (err instanceof DOMException && err.name === 'AbortError') return
      }
    },
    [sessionId],
  )

  useEffect(() => {
    if (!sessionId) return
    const controller = new AbortController()
    let cancelled = false
    const fetchInbox = () => {
      void localService
        .sessionInbox(sessionId, controller.signal)
        .then((next) => {
          if (!cancelled) {
            setSnapshot(next)
            setInboxError('')
          }
        })
        .catch(() => {})
    }
    fetchInbox()
    const timer = window.setInterval(() => {
      if (!document.hidden) fetchInbox()
    }, active ? 900 : 2000)
    return () => {
      cancelled = true
      controller.abort()
      window.clearInterval(timer)
    }
  }, [sessionId, active, tick])

  const effectiveSnapshot = sessionId && snapshot?.session_id === sessionId ? snapshot : null
  const sessionState = effectiveSnapshot?.session_state ?? null
  const messages = effectiveSnapshot?.messages ?? []
  const pendingMessages = messages.filter(
    (m) =>
      m.delivery_mode === 'queue' &&
      (m.state === 'queued' || m.state === 'delivering' || m.state === 'uncertain'),
  )
  const steerMessages = messages.filter((m) => m.delivery_mode === 'steer')
  const protocolVersion = sessionState?.protocol_version ?? null
  const canSteer = Boolean(active && protocolVersion === 2)
  const paused = Boolean(sessionState?.auto_dispatch_paused)
  const pauseReason = sessionState?.pause_reason ?? null

  async function editMessage(messageId: string, body: string) {
    if (!sessionId) return
    setBusyId(messageId)
    setInboxError('')
    try {
      await localService.editInbox(sessionId, messageId, body)
      await reload()
    } catch (err) {
      setInboxError(err instanceof Error ? err.message : '编辑排队消息失败')
    } finally {
      setBusyId(null)
    }
  }

  async function withdrawMessage(messageId: string): Promise<string | null> {
    if (!sessionId) return null
    const existing = messages.find((m) => m.id === messageId)
    setBusyId(messageId)
    setInboxError('')
    try {
      await localService.withdrawInbox(sessionId, messageId)
      await reload()
      return existing?.body ?? null
    } catch (err) {
      setInboxError(err instanceof Error ? err.message : '撤回排队消息失败')
      return null
    } finally {
      setBusyId(null)
    }
  }

  async function resolveUncertain(messageId: string, action: 'confirmed' | 'discard') {
    if (!sessionId) return
    setBusyId(messageId)
    setInboxError('')
    try {
      await localService.resolveInbox(sessionId, messageId, action)
      await reload()
    } catch (err) {
      setInboxError(err instanceof Error ? err.message : '处理待确认消息失败')
    } finally {
      setBusyId(null)
    }
  }

  async function resume() {
    if (!sessionId) return
    setResuming(true)
    setInboxError('')
    try {
      await localService.resumeInbox(sessionId)
      await reload()
    } catch (err) {
      setInboxError(err instanceof Error ? err.message : '恢复投递失败')
    } finally {
      setResuming(false)
    }
  }

  return {
    snapshot: effectiveSnapshot,
    sessionState,
    messages,
    pendingMessages,
    steerMessages,
    protocolVersion,
    canSteer,
    paused,
    pauseReason,
    busyId,
    resuming,
    inboxError,
    reload,
    editMessage,
    withdrawMessage,
    resolveUncertain,
    resume,
  }
}
