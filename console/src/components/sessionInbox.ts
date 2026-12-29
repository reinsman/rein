import { useCallback, useEffect, useRef, useState } from 'react'
import {
  HttpError,
  localService,
  type InboxMessageRecord,
  type InboxSubmission,
  type SessionInboxSnapshot,
} from '../services/localService'
import { useTabValue, storeTabValue } from './requestSlot'
import { sseHub } from '../services/sseHub'

type PendingIntent = { id: string; digest: string; bodyDigest?: string; draft?: string }

async function digest(value: string) {
  const bytes = new TextEncoder().encode(value)
  return Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes))).join('.')
}

export function useSessionInbox(
  sessionId: string | undefined,
  active: boolean,
  draft: string,
  finishSend: () => void,
  restoreDraft: (text: string) => void,
) {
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
        if (version === requestVersion.current) setInboxError('收件箱同步失败，请重试。')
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
      onOpen: () => {
        if (!cancelled) void reload(controller.signal)
      },
      onSnapshot: (next) => {
        if (cancelled) return
        requestVersion.current++
        setSnapshot(next)
        setInboxError('')
      },
      onError: (error) => {
        if (cancelled) return
        if (error) setInboxError(error)
      },
    })
    return () => {
      cancelled = true
      unsubscribe()
      controller.abort()
    }
  }, [sessionId, reload])

  const effectiveSnapshot = sessionId && snapshot?.session_id === sessionId ? snapshot : null
  const sessionState = effectiveSnapshot?.session_state ?? null
  const messages = effectiveSnapshot?.messages ?? []
  const intentKey =
    sessionState?.instance_id && sessionId
      ? `rein:inbox:${sessionState.instance_id}:${sessionId}`
      : ''
  const submitting = useRef(false)
  const [notice, setNotice] = useState({ key: '', text: '' })
  const [checking, setChecking] = useState(false)
  const pendingIntent = Boolean(intentKey && sessionStorage.getItem(intentKey))
  const intentNotice = notice.key === intentKey ? notice.text : ''

  const confirm = useCallback(
    (raw: string, message: InboxMessageRecord) => {
      if (sessionStorage.getItem(intentKey) !== raw) return
      sessionStorage.removeItem(intentKey)
      setNotice({
        key: intentKey,
        text: message.state === 'delivered' ? '原消息已送达' : '已确认原消息入箱',
      })
      void reload()
    },
    [intentKey, reload],
  )

  useEffect(() => {
    // A retained composer draft must be reconciled by the next send, even
    // when the user switches away and remounts the conversation.
    if (!sessionId || !intentKey || draft) return
    const raw = sessionStorage.getItem(intentKey)
    if (!raw) return
    const controller = new AbortController()
    const { id, draft: original } = JSON.parse(raw) as PendingIntent
    void localService
      .inboxIntent(sessionId, id, controller.signal)
      .then(({ message }) => {
        if (controller.signal.aborted || sessionStorage.getItem(intentKey) !== raw) return
        if (message) confirm(raw, message)
        else if (original) restoreDraft(original)
      })
      .catch(() => {
        if (!controller.signal.aborted && sessionStorage.getItem(intentKey) === raw) {
          if (original) restoreDraft(original)
          setNotice({ key: intentKey, text: '无法查询原消息，请稍后重试。' })
        }
      })
    return () => controller.abort()
  }, [intentKey, sessionId, confirm, draft, restoreDraft])

  async function discardPending() {
    const raw = intentKey && sessionStorage.getItem(intentKey)
    if (!sessionId || !raw || submitting.current) return
    submitting.current = true
    setChecking(true)
    try {
      const saved = JSON.parse(raw) as PendingIntent
      const { message } = await localService.discardInboxIntent(sessionId, saved.id)
      if (sessionStorage.getItem(intentKey) !== raw) return
      if (message) {
        const matches = saved.bodyDigest && saved.bodyDigest === (await digest(draft))
        confirm(raw, message)
        if (matches) finishSend()
      } else {
        sessionStorage.removeItem(intentKey)
        setNotice({ key: intentKey, text: '已放弃待确认消息' })
      }
    } catch {
      setNotice({ key: intentKey, text: '无法查询原消息，请稍后重试。' })
    } finally {
      submitting.current = false
      setChecking(false)
    }
  }

  async function submit(payload: InboxSubmission): Promise<'chat' | 'confirmed' | 'preserved'> {
    if (
      !intentKey &&
      sessionId &&
      Object.keys(sessionStorage).some(
        (key) => key.startsWith('rein:inbox:') && key.endsWith(':' + sessionId),
      )
    )
      throw new Error('正在同步待确认消息，请稍后重试。')
    const raw = intentKey && sessionStorage.getItem(intentKey)
    if (!raw && !active) return 'chat'
    if (!sessionId || !intentKey) throw new Error('正在同步会话，请稍后重试。')
    if (submitting.current) throw new Error('正在提交，请等待结果。')
    submitting.current = true
    try {
      const previous = raw ? (JSON.parse(raw) as PendingIntent) : null
      const saved: PendingIntent = {
        id: previous?.id ?? crypto.randomUUID(),
        digest: await digest(JSON.stringify(payload)),
        bodyDigest: await digest(payload.body),
        draft: payload.body,
      }
      if (previous && raw) {
        const { message } = await localService.inboxIntent(sessionId, previous.id)
        if (sessionStorage.getItem(intentKey) !== raw) return 'preserved'
        if (message) {
          confirm(raw, message)
          const matches = previous.bodyDigest
            ? previous.bodyDigest === saved.bodyDigest
            : previous.digest === saved.digest
          return matches ? 'confirmed' : 'preserved'
        }
        if (!active || previous.digest !== saved.digest) {
          throw new Error('上次提交待确认，服务端尚无记录。请确认后放弃待确认消息。')
        }
      }
      const id = saved.id
      setNotice({ key: intentKey, text: '' })
      sessionStorage.setItem(intentKey, JSON.stringify(saved))
      try {
        const result = await localService.sendInbox(sessionId, { ...payload, idempotency_key: id })
        if (!result.message?.id) throw new Error('未收到投递结果')
      } catch (failure) {
        const result = await localService.inboxIntent(sessionId, id).catch(() => null)
        if (!result?.message) {
          if (
            result &&
            failure instanceof HttpError &&
            failure.status >= 400 &&
            failure.status < 500
          ) {
            sessionStorage.removeItem(intentKey)
            throw failure
          }
          setNotice({ key: intentKey, text: '请查询原消息或放弃后重新发送。' })
          throw new Error('提交待确认，草稿已保留。')
        }
      }
      sessionStorage.removeItem(intentKey)
      await reload()
      return 'confirmed'
    } finally {
      submitting.current = false
    }
  }
  const pendingMessages = messages.filter(
    (m) =>
      (m.delivery_mode === 'queue' && m.state === 'queued') ||
      m.state === 'delivering' ||
      m.state === 'uncertain',
  )
  const steerMessages = messages.filter((m) => m.delivery_mode === 'steer')
  const notifications = messages.filter((m) => m.delivery_mode === 'notify' && m.state === 'unread')
  const canSteer = Boolean(active && sessionState?.available_actions?.steer.enabled)
  const steerUnsupported = sessionState?.available_actions?.steer.reason === 'unsupported'
  const paused = Boolean(sessionState?.auto_dispatch_paused)
  const pauseReason = sessionState?.pause_reason ?? null

  // Keep a receipt pointer, not a second copy of the queue body. A reload can
  // finish a withdrawal even if DELETE committed just before the connection died.
  const receiptKey = intentKey && 'rein:withdraw:' + intentKey
  const receipts: Record<string, number> = JSON.parse(useTabValue(receiptKey) || '{}')
  const withdrawn = messages.filter(
    (m) => m.state === 'withdrawn' && receipts[m.id] + 1 === m.revision,
  )
  const recordWithdrawal = useCallback(
    (id: string, revision?: number) => {
      const saved = JSON.parse(sessionStorage.getItem(receiptKey) || '{}')
      if (revision === undefined) delete saved[id]
      else saved[id] = revision
      storeTabValue(receiptKey, Object.keys(saved).length ? JSON.stringify(saved) : null)
    },
    [receiptKey],
  )
  const recovered = withdrawn[0]
  useEffect(() => {
    if (!receiptKey || !recovered || busyId) return
    if (!draft) restoreDraft(recovered.body)
    if (draft === recovered.body) recordWithdrawal(recovered.id)
  }, [recovered, draft, receiptKey, restoreDraft, busyId, recordWithdrawal])

  async function editMessage(messageId: string, revision: number, body: string): Promise<boolean> {
    if (!sessionId) return false
    setBusyId(messageId)
    setInboxError('')
    try {
      await localService.editInbox(sessionId, messageId, revision, body)
      await reload()
      return true
    } catch (err) {
      const latest = await localService.sessionInbox(sessionId).catch(() => null)
      const saved = latest?.messages.find((m) => m.id === messageId)
      await reload()
      if (!(err instanceof HttpError) && saved?.revision === revision + 1 && saved.body === body)
        return true
      setInboxError(err instanceof Error ? err.message : '编辑排队消息失败')
      return false
    } finally {
      setBusyId(null)
    }
  }

  async function withdrawMessage(messageId: string, revision: number) {
    if (!sessionId || !receiptKey) return
    setBusyId(messageId)
    setInboxError('')
    recordWithdrawal(messageId, revision)
    try {
      await localService.withdrawInbox(sessionId, messageId, revision)
      await reload()
    } catch (err) {
      if (err instanceof HttpError && err.status < 500) recordWithdrawal(messageId)
      await reload()
      setInboxError(err instanceof HttpError ? err.message : '撤回回执中断，请核对队列状态。')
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
    submit,
    discardPending,
    pendingIntent,
    intentNotice,
    checking,
    sessionState,
    messages,
    pendingMessages,
    notifications,
    steerMessages,
    steerUnsupported,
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
    withdrawn,
    dismissWithdrawal: (id: string) => recordWithdrawal(id),
    resolveUncertain,
    readNotification,
    stopBackground,
    resume,
  }
}
