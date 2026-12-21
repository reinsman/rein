import { useCallback, useEffect, useRef, useState } from 'react'
import { localService, type SessionInboxSnapshot } from '../services/localService'
import { sseHub } from '../services/sseHub'

export function useSessionInbox(sessionId: string | undefined, active: boolean, _tick?: number) {
  const [snapshot, setSnapshot] = useState<SessionInboxSnapshot | null>(null)
  const [busyId, setBusyId] = useState<string | null>(null)
  const [resuming, setResuming] = useState(false)
  const [stopping, setStopping] = useState(false)
  const requestVersion = useRef(0)
  const activeRef = useRef(active)
  useEffect(() => {
    activeRef.current = active
  }, [active])
  const [inboxError, setInboxError] = useState('')

  const reload = useCallback(
    async (signal?: AbortSignal) => {
      if (!sessionId) return
      const version = ++requestVersion.current
      try {
        const next = await localService.sessionInbox(sessionId, signal)
        if (requestVersion.current === version) {
          setSnapshot(next)
          setInboxError('')
        }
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
    const version = ++requestVersion.current
    void localService
      .sessionInbox(sessionId, controller.signal)
      .then((next) => {
        if (!cancelled && requestVersion.current === version) {
          setSnapshot(next)
          setInboxError('')
        }
      })
      .catch((err: unknown) => {
        if (!cancelled && requestVersion.current === version && activeRef.current) {
          setInboxError(err instanceof Error ? err.message : '读取 Session Inbox 失败')
        }
      })

    const unsubscribe = sseHub.subscribeSessionInbox(sessionId, {
      onSnapshot: (next) => {
        if (cancelled) return
        setSnapshot(next)
        setInboxError('')
      },
      onError: (error) => {
        if (cancelled || !activeRef.current) return
        if (error) setInboxError(error)
      },
    })
    return () => {
      cancelled = true
      unsubscribe()
      controller.abort()
    }
  }, [sessionId])

  const effectiveSnapshot = sessionId && snapshot?.session_id === sessionId ? snapshot : null
  const sessionState = effectiveSnapshot?.session_state ?? null
  const messages = effectiveSnapshot?.messages ?? []
  const pendingMessages = messages.filter(
    (m) =>
      (m.delivery_mode === 'queue' && m.state === 'queued') ||
      m.state === 'delivering' || m.state === 'uncertain',
  )
  const steerMessages = messages.filter((m) => m.delivery_mode === 'steer')
  const notifications = messages.filter((m) => m.delivery_mode === 'notify' && m.state === 'unread')
  const protocolVersion = sessionState?.protocol_version ?? null
  const canSteer = Boolean(active && protocolVersion === 2 && sessionState?.live_worker?.active &&
    (sessionState.foreground_state === 'running' || sessionState.foreground_state === 'requires_action'))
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

  async function readNotification(messageId: string) {
    if (!sessionId) return
    setBusyId(messageId)
    try {
      await localService.readInbox(sessionId, messageId)
      await reload()
    } catch (err) {
      setInboxError(err instanceof Error ? err.message : '读取通知失败')
    } finally {
      setBusyId(null)
    }
  }

  async function stopBackground() {
    if (!sessionId) return
    setStopping(true)
    try {
      await localService.stopSession(sessionId)
      await reload()
    } catch (err) {
      setInboxError(err instanceof Error ? err.message : '停止后台工作失败')
    } finally {
      setStopping(false)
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
    notifications,
    steerMessages,
    protocolVersion,
    canSteer,
    paused,
    pauseReason,
    busyId,
    resuming,
    stopping,
    inboxError,
    reload,
    editMessage,
    withdrawMessage,
    resolveUncertain,
    readNotification,
    stopBackground,
    resume,
  }
}
