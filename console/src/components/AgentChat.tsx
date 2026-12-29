import {RequestNotice} from './RequestNotice'
import { ComposerConfig } from './ComposerConfig'
import { ComposerPlusMenu } from './ComposerPlusMenu'
import type { ConfigOverrides } from '../services/acpConfig'
import {
  Fragment,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from 'react'
import {
  Alert,
  Button,
  Checkbox,
  ClickAwayListener,
  FormControlLabel,
  InputAdornment,
  InputBase,
  IconButton,
  Paper,
  Popover,
  Radio,
  RadioGroup,
  TextField,
  Tooltip,
} from '@mui/material'
import {
  Check,
  ChevronLeft,
  Copy,
  CornerUpLeft,
  GitFork,
  History,
  Info,
  ListTodo,
  Plus,
  RotateCcw,
  Search,
  Square,
  Trash2,
} from 'lucide-react'
import type {
  Agent,
  AgentEvent,
  AgentRun,
  ChatFork,
  ChatContext,
  HistoryPage,
  RunRecord,
  RunUpdate,
} from '../services/localService'
import {
  decodeJson,
  localService,
  runModelId,
  runModelSummary,
  runStatus,
  terminalRun,
  toUpdate,
  request,
} from '../services/localService'
import { AgentAvatarConfig } from './AgentAvatarConfig'
import { Action, AgentAvatar, ChatSendButton, Icon, StatusDot } from './shared'
import { ChatMarkdown, ChatText } from './ChatContent'
import { formatChatTime } from './chatTime'
import { runMentionKey, taskMentionKey } from './chatMentions'
import {
  taskExecution,
  taskMessagePreview,
  workflowService,
  type Spec,
  type TaskMessage,
  type WorkflowState,
} from '../services/workflow'
import { reinService } from '../services/reinService'
import { sseHub } from '../services/sseHub'
import { RunChanges } from './RunChanges'
import { TaskArtifactSummary } from './HandoffLinks'
import { chatEnter, steerShortcut, useChatDraft } from './chatDraft'
import { SessionInboxPanel } from './SessionInboxPanel'
import { type RequestAction } from './requestSlot'
import { useDirectIntent } from './directIntent'
import { useSessionInbox } from './sessionInbox'
import { SessionUsageBadge } from './UsageIndicator'
import { BranchHeader, BranchHistory } from './ChatBranch'
import { minimumPaneWidth } from '../constants'

function visiblePrompt(prompt: string) {
  const marker = '\nREIN_SPEC_USER_MESSAGE:\n'
  const index = prompt.lastIndexOf(marker)
  if (index >= 0 && prompt.startsWith('Use the installed rein-spec skill.')) {
    try {
      const message = JSON.parse(prompt.slice(index + marker.length)) as { text?: string }
      if (typeof message.text === 'string') return message.text
    } catch {
      /* Older records still display their saved prompt. */
    }
  }
  return prompt.split('\nUSER MESSAGE:\n').pop() ?? prompt
}

type LoadedRun = RunUpdate
type DraftFork = Pick<ChatFork, 'source_run_id' | 'source_session_id'> & {
  id: null
  title: null
}
type OpenFork = ChatFork | DraftFork
type Interaction = NonNullable<AgentEvent['interaction']>
type SessionSummary = HistoryPage['sessions'][number]
function pendingRecord(run: AgentRun, prompt: string): LoadedRun {
  return { version: '0', run, prompt, created_at: new Date().toISOString(), events: [] }
}
function savedSession(agentId: string) {
  try {
    return localStorage.getItem(`rein.session.${agentId}`)
  } catch {
    return null
  }
}
function persistSession(agentId: string, session: string) {
  try {
    localStorage.setItem(`rein.session.${agentId}`, session)
  } catch {
    /* 当前页仍保留会话。 */
  }
}

export function AgentChat({
  agent,
  initialSession,
  userName,
  sendMode,
  spec,
  title,
  hasUnsavedSpec,
  onActiveChange,
  messages = [],
  members = [],
  workflow,
  onTask,
  canSplitChat = true,
  hidden,
  onForkVisibilityChange,
  fork,
  onCloseFork,
  onDeleteFork,
  onForkSource,
  onForkSubmitted,
  onForkActivity,
  onSessionsDeleted,
}: {
  agent: Agent
  initialSession?: string
  userName: string
  sendMode: string
  spec?: Spec
  title?: string
  onSettings?: () => void
  hasUnsavedSpec?: () => boolean
  onActiveChange?: (active: boolean) => void
  messages?: TaskMessage[]
  members?: Agent[]
  workflow?: WorkflowState
  onTask?: (id: string) => void
  canSplitChat?: boolean
  hidden?: boolean
  onForkVisibilityChange?: (open: boolean) => void
  fork?: OpenFork
  onCloseFork?: () => void
  onDeleteFork?: () => void
  onForkSource?: () => void
  onForkActivity?: (activity: string) => void
  onForkSubmitted?: (fork: ChatFork) => void
  onSessionsDeleted?: () => void
}) {
  const contextId = spec?.id ?? ''
  const contextPath = contextId && `/api/specs/${encodeURIComponent(contextId)}/sessions`
  const currentScopeSession = spec?.session_id
  const branchSession = fork?.id
  const isSideChat = !!fork
  const [records, setRecords] = useState<LoadedRun[]>([])
  const cache = useRef(new Map<string, LoadedRun>())
  const deletedSessions = useRef(new Set<string>())
  const [selectedSession, setSession] = useState(() =>
    fork ? (fork.id ?? '') : (spec?.session_id ?? initialSession ?? savedSession(agent.id)),
  )
  const session = selectedSession ?? ''
  const configScope = `${agent.id}:${session}`
  const [draftEntry, setDraftEntry] = useState<{ scope: string; value: ConfigOverrides }>({
    scope: configScope,
    value: {},
  })
  const draftConfig = draftEntry.scope === configScope ? draftEntry.value : {}
  const setDraftConfig = useCallback(
    (value: ConfigOverrides) => setDraftEntry({ scope: configScope, value }),
    [configScope],
  )
  const sessionRef = useRef(session)
  const draftKey = fork
    ? `fork:${agent.id}:${fork.source_run_id}`
    : spec
      ? `spec:${spec.id}:${session}`
      : `agent:${agent.id}:${session}`
  const {
    draft,
    restoreDraft,
    setDraft,
    sending,
    setSending,
    finishSend,
    handleHistoryKeyDown,
  } = useChatDraft(draftKey)
  const [error, setError] = useState('')
  const [pollError, setPollError] = useState('')
  const [loading, setLoading] = useState(!isSideChat || !!branchSession)
  const [loadingOlder, setLoadingOlder] = useState(false)
  const [hasMore, setHasMore] = useState(false)
  const [sessions, setSessions] = useState<SessionSummary[]>([])
  const [historyOpen, setHistoryOpen] = useState(false)
  const [context, setContext] = useState<ChatContext>()
  const [switching, setSwitching] = useState(false)
  const [archived, setArchived] = useState(false)
  const selectedSummary = sessions.find(({ id }) => id === session)
  const persistedSession = selectedSummary || records.some(({ run }) => run.sessionId === session)
    ? session
    : ''
  const scopeReadOnly =
    archived || (spec?.session_id === session && !!spec?.agent_id && spec.agent_id !== agent.id)
  const readOnly = scopeReadOnly || (!contextId && !!selectedSummary?.context)
  const scopeLabel = contextLabel(selectedSummary?.context ?? context)
  const historyButton = useRef<HTMLButtonElement>(null)
  const [starting, setStarting] = useState(false)
  const [cancelling, setCancelling] = useState<string>()
  const direct = useDirectIntent(draftKey, restoreDraft, draft, spec?.id)
  const log = useRef<HTMLDivElement>(null)
  const input = useRef<HTMLTextAreaElement>(null)
  const freshSession = useRef(!contextId && selectedSession === '')
  const loadHistory = useRef<
    (session: string, older: boolean, background?: boolean) => Promise<void>
  >(async () => {})
  const cursors = useRef(new Map<string, string>())
  const cancelHistory = useRef<() => void>(() => {})
  const followBottom = useRef(true)
  const restoreScroll = useRef<{ key: string; top: number } | null>(null)
  const [forks, setForks] = useState<ChatFork[]>([])
  const [selectedFork, setSelectedFork] = useState<OpenFork>()
  const [mainPaneWidth, setMainPaneWidth] = useState<string>()
  const [showSideChat, setShowSideChat] = useState(true)
  const forgetSessions = useCallback(
    (ids: string[]) => {
      const deleted = deletedSessions.current
      if (ids.every((id) => deleted.has(id))) return
      for (const id of ids) {
        deleted.add(id)
        cursors.current.delete(id)
      }
      for (const [id, { run }] of cache.current) {
        if (deleted.has(run.sessionId)) cache.current.delete(id)
      }
      setRecords((previous) => previous.filter(({ run }) => !deleted.has(run.sessionId)))
      setSessions((previous) => previous.filter(({ id }) => !deleted.has(id)))
      onSessionsDeleted?.()
      if (deleted.has(sessionRef.current)) {
        setSelectedFork(undefined)
        setArchived(false)
        void loadHistory.current('', false)
      }
    },
    [onSessionsDeleted, setSelectedFork],
  )
  const panes = useRef<HTMLDivElement>(null)
  const forkOpener = useRef<HTMLElement | null>(null)
  const forkRequest = useRef<AbortController | null>(null)
  const openedFork =
    selectedFork?.source_session_id === session
      ? (forks.find((entry) => entry.source_run_id === selectedFork.source_run_id) ?? selectedFork)
      : undefined
  const hasSideChat = !!openedFork
  const showChatSwitch = hasSideChat && !canSplitChat
  const [forkActivity, setForkActivity] = useState('')
  useEffect(() => {
    if (onForkActivity) {
      onForkActivity(records.map(({ run }) => `${run.id}:${run.state}:${run.lastSequence}`).join(','))
    }
  }, [records, onForkActivity])
  useLayoutEffect(() => {
    onForkVisibilityChange?.(hasSideChat)
    return () => onForkVisibilityChange?.(false)
  }, [hasSideChat, onForkVisibilityChange])
  useEffect(() => {
    if (!onForkVisibilityChange || !persistedSession) return
    const controller = new AbortController()
    forkRequest.current = controller
    void localService.chatForks(persistedSession, controller.signal).then(
      (value) => {
        if (!controller.signal.aborted) setForks(value)
      },
      () => {},
    )
    return () => controller.abort()
  }, [onForkVisibilityChange, persistedSession, forkActivity])
  function openFork(record: LoadedRun, source: HTMLElement) {
    forkOpener.current = source
    setMainPaneWidth(undefined)
    setShowSideChat(true)
    setSelectedFork(
      forks.find((entry) => entry.source_run_id === record.run.id) ?? {
        id: null,
        source_session_id: record.run.sessionId,
        source_run_id: record.run.id,
        title: null,
      },
    )
  }
  function closeFork() {
    setSelectedFork(undefined)
    requestAnimationFrame(() => forkOpener.current?.focus())
  }
  function resizeChatPanes(clientX: number) {
    const rect = panes.current?.getBoundingClientRect()
    if (!rect) return
    const width = Math.max(
      minimumPaneWidth,
      Math.min(rect.width - minimumPaneWidth - 1, clientX - rect.left),
    )
    setMainPaneWidth(`${width}px`)
  }
  function centerChatPanes() {
    setMainPaneWidth('calc((100% - 1px) / 2)')
  }
  function focusForkSource(runId: string) {
    if (showChatSwitch) setShowSideChat(false)
    requestAnimationFrame(() => {
      const source = log.current?.querySelector<HTMLElement>(
        `[data-run-anchor="${CSS.escape(runId)}-agent"]`,
      )
      if (source) {
        source.scrollIntoView({ block: 'center', inline: 'nearest' })
        source.focus({ preventScroll: true })
      } else {
        void loadHistory.current(session, true)
      }
    })
  }
  function publishRecords() {
    setRecords(
      [...cache.current.values()].sort(
        (a, b) => a.created_at.localeCompare(b.created_at) || a.run.id.localeCompare(b.run.id),
      ),
    )
  }
  function merge(record: RunUpdate) {
    if (deletedSessions.current.has(record.run.sessionId)) return
    const old = cache.current.get(record.run.id)
    const newer = !old || BigInt(record.version) > BigInt(old.version)
    const sameAttempt = old?.run.attemptId === record.run.attemptId
    if (old && (!sameAttempt && !newer || terminalRun(old.run) && !terminalRun(record.run))) return
    const events = new Map((sameAttempt ? old!.events : []).map((event) => [event.sequence, event]))
    for (const event of record.events) {
      if (newer || !events.has(event.sequence)) events.set(event.sequence, event)
    }
    cache.current.set(record.run.id, {
      ...(newer ? record : old!),
      events: [...events.values()].sort((a, b) =>
        BigInt(a.sequence) < BigInt(b.sequence) ? -1 : 1,
      ),
    })
  }
  const rememberSession = useCallback(
    (record: RunRecord) => {
      if (record.run.fork || isSideChat) return
      const { sessionId: id } = record.run
      if (deletedSessions.current.has(id)) return
      setSessions((previous) =>
        previous.some((item) => item.id === id)
          ? previous
          : [{ id, prompt: record.prompt, created_at: record.created_at }, ...previous],
      )
    },
    [isSideChat],
  )
  const chooseSession = useCallback(
    (value: string, fetchHistory = true) => {
      const previous = sessionRef.current
      sessionRef.current = value
      setSession(value)
      if (!contextId && !isSideChat) persistSession(agent.id, value)
      if (value !== previous) {
        setSelectedFork(undefined)
        restoreScroll.current = null
      }
      followBottom.current = true
      setHasMore(!!cursors.current.get(value))
      if (fetchHistory) {
        if (value) void loadHistory.current(value, false)
        else cancelHistory.current()
      }
    },
    [agent.id, contextId, isSideChat, setSelectedFork],
  )
  const lastScopeSession = useRef(currentScopeSession)
  useEffect(() => {
    if (currentScopeSession === lastScopeSession.current) return
    lastScopeSession.current = currentScopeSession
    if (currentScopeSession && !archived && currentScopeSession !== sessionRef.current) {
      chooseSession(currentScopeSession)
    }
  }, [currentScopeSession, archived, chooseSession])
  function closeSessionHistory(focusComposer = false) {
    setHistoryOpen(false)
    requestAnimationFrame(() => {
      if (focusComposer) input.current?.focus()
      else historyButton.current?.focus()
    })
  }
  useEffect(() => {
    if (isSideChat && !branchSession) return
    let disposed = false
    let unsubscribeStream: (() => void) | undefined
    let historyController: AbortController | undefined
    let requestNumber = 0
    let olderController: AbortController | undefined
    let streamSession: string | undefined
    let recovery: AbortController | undefined
    let reconnect = false
    cancelHistory.current = () => {
      historyController?.abort()
      requestNumber++
      olderController?.abort()
      olderController = undefined
      setLoading(false)
      setLoadingOlder(false)
    }
    function hasGap(record: RunUpdate) {
      return record.events.filter((event) => event.sequence !== '0').length < (record.run.lastSequence ?? 0)
    }
    function connect(selected: string) {
      if (unsubscribeStream && streamSession === selected) return
      unsubscribeStream?.()
      recovery?.abort()
      streamSession = selected
      reconnect = true
      const controller = new AbortController()
      recovery = controller
      const recovering = new Set<string>()
      async function recover(id: string) {
        if (recovering.has(id)) return
        recovering.add(id)
        let retry = false
        try {
          const record = await localService.runSnapshot(id, controller.signal)
          if (disposed || controller.signal.aborted || record.run.sessionId !== sessionRef.current) return
          merge(record)
          publishRecords()
          const current = cache.current.get(id)
          if (current && hasGap(current)) {
            // An incremental update may have arrived while the older snapshot was in flight.
            retry = BigInt(current.version) > BigInt(record.version)
            if (!retry) setPollError('同步消息失败，请重试。')
          }
        } catch {
          if (!controller.signal.aborted) setPollError('同步消息失败，请重试。')
        } finally {
          recovering.delete(id)
          if (retry && !controller.signal.aborted) void recover(id)
        }
      }
      unsubscribeStream = sseHub.subscribeAgent(agent.id, {
        sessionId: selected || undefined,
        onOpen: () => {
          if (disposed || controller.signal.aborted || !reconnect) return
          reconnect = false
          if (selected) setPollError('正在同步对话记录…')
          void loadHistory.current(sessionRef.current, false, true)
        },
        onError: () => {
          reconnect = true
          if (!disposed) setPollError('实时连接已断开，正在重连；已有记录仍可查看。')
        },
        onUpdate: (rawRecord) => {
          if (disposed || controller.signal.aborted) return
          try {
            const record = toUpdate(rawRecord as Parameters<typeof toUpdate>[0])
            if (record.run.sessionId !== sessionRef.current) {
              if (!contextId && !record.run.specTurn) {
                rememberSession(record)
              }
              return
            }
            const old = cache.current.get(record.run.id)
            if (old && BigInt(old.version) > BigInt(record.version)) return
            merge(record)
            const merged = cache.current.get(record.run.id)
            if (merged && hasGap(merged)) {
              void recover(record.run.id)
            }
            if (!contextId) rememberSession(record)
            publishRecords()
          } catch {
            reconnect = true
            setPollError('reind 实时事件无效，请重试加载。')
          }
        },
        onStreamError: (errorMessage) => {
          reconnect = true
          if (!disposed) setPollError(errorMessage)
        },
        onSessionsDeleted: (ids) => {
          if (!disposed) forgetSessions(ids)
        },
      })
    }
    loadHistory.current = async (requestedSession, older, background = false) => {
      const before = older ? cursors.current.get(requestedSession) || '' : ''
      if (older && (olderController || !before)) return
      const controller = new AbortController()
      if (older) {
        olderController = controller
        setLoadingOlder(true)
      } else {
        historyController?.abort()
        historyController = controller
        requestNumber++
        if (!background) {
          olderController?.abort()
          olderController = undefined
          setLoadingOlder(false)
        }
        setLoading(!background)
      }
      const currentRequest = requestNumber
      try {
        const page = await localService.history(
          agent.id,
          requestedSession,
          before,
          controller.signal,
          contextPath || undefined,
        )
        if (disposed || controller.signal.aborted || deletedSessions.current.has(page.session_id)) return
        if (older) {
          if (page.session_id !== sessionRef.current || requestedSession !== page.session_id) return
        } else if (currentRequest !== requestNumber) return
        if (older && log.current) {
          const top = log.current.getBoundingClientRect().top
          const anchor = [...log.current.querySelectorAll<HTMLElement>('[data-run-anchor]')].find(
            (item) => item.getBoundingClientRect().bottom > top,
          )
          if (anchor)
            restoreScroll.current = {
              key: anchor.dataset.runAnchor!,
              top: anchor.getBoundingClientRect().top,
            }
        }
        for (const record of page.runs) merge(record)
        if (older) {
          cursors.current.set(page.session_id, page.next_cursor)
          setHasMore(!!page.next_cursor)
          publishRecords()
          return
        }
        if (page.session_id && !deletedSessions.current.has(page.session_id)) {
          for (const [id, item] of cache.current) {
            if (item.run.sessionId !== page.session_id && !item.run.fork) cache.current.delete(id)
          }
        }
        setContext(page.context ?? undefined)
        setSessions((previous) => {
          const loaded = contextPath
            ? page.sessions
            : [
                ...page.sessions,
                ...previous.filter((item) => !page.sessions.some((entry) => entry.id === item.id)),
              ]
          return loaded.filter(({ id }) => !deletedSessions.current.has(id))
        })
        cursors.current.set(page.session_id, page.next_cursor)
        if (!freshSession.current || requestedSession) {
          if (contextPath && page.session_id !== requestedSession) setArchived(false)
          sessionRef.current = page.session_id
          setSession(page.session_id)
          if (!contextId && !isSideChat) persistSession(agent.id, page.session_id)
          setHasMore(!!page.next_cursor)
        }
        publishRecords()
        if (!reconnect) setPollError('')
        if (!document.hidden) connect(sessionRef.current)
      } catch (failure) {
        if (!disposed && !controller.signal.aborted)
          setPollError(failure instanceof Error ? failure.message : '读取对话记录失败')
      } finally {
        if (!disposed && olderController === controller) {
          olderController = undefined
          setLoadingOlder(false)
        }
        if (!disposed && historyController === controller) setLoading(false)
      }
    }
    function visibility() {
      if (document.hidden) {
        unsubscribeStream?.()
        recovery?.abort()
        unsubscribeStream = undefined
        reconnect = true
      } else {
        reconnect = false
        void loadHistory.current(sessionRef.current, false, true)
      }
    }
    document.addEventListener('visibilitychange', visibility)
    void loadHistory.current(branchSession ?? sessionRef.current, false)
    return () => {
      disposed = true
      historyController?.abort()
      olderController?.abort()
      recovery?.abort()
      unsubscribeStream?.()
      document.removeEventListener('visibilitychange', visibility)
      loadHistory.current = async () => {}
      cancelHistory.current = () => {}
    }
  }, [agent.id, branchSession, contextId, contextPath, isSideChat, rememberSession, forgetSessions])
  const visible = records.filter((record) => record.run.sessionId === session)
  const sessionMessages = messages.filter((message) => message.session_id === session)
  const timeline = [
    ...visible.map((record) => ({
      kind: 'run' as const,
      record,
      time: Date.parse(record.created_at),
    })),
    ...sessionMessages.map((message) => ({
      kind: 'task' as const,
      message,
      time: message.created_at,
      ...taskMessagePreview(message, workflow),
    })),
  ].sort((a, b) => a.time - b.time)
  const active = visible.find((record) => !terminalRun(record.run))
  const inboxSessionId = active?.run.sessionId || persistedSession || undefined
  const inbox = useSessionInbox(inboxSessionId, Boolean(active), spec ? draft : draft.trim(), finishSend, restoreDraft)
  const canGuide =
    !readOnly &&
    active?.run.state === 'RUN_STATE_RUNNING' &&
    !active.run.cancelRequested &&
    inbox.canSteer
  const running = Boolean(active || sending || starting || loading)
  useEffect(() => {
    onActiveChange?.(running)
    return () => onActiveChange?.(false)
  }, [running, onActiveChange])
  useLayoutEffect(() => {
    const panel = log.current
    if (!panel || historyOpen) return
    if (restoreScroll.current) {
      const anchor = panel.querySelector<HTMLElement>(
        `[data-run-anchor="${CSS.escape(restoreScroll.current.key)}"]`,
      )
      if (anchor) panel.scrollTop += anchor.getBoundingClientRect().top - restoreScroll.current.top
      restoreScroll.current = null
    } else if (followBottom.current) panel.scrollTop = panel.scrollHeight
  }, [records, session, sessionMessages.length, historyOpen])
  async function postChat(text: string, requestId: string, config: ConfigOverrides = {}, target = session, revision?: string) {
    if (spec && hasUnsavedSpec?.()) {
      throw new Error('请先保存右侧 Spec 草稿，再继续对话或确认阶段。')
    }
    const submittedFork =
      fork && !fork.id
        ? await localService.submitFork(agent.id, fork.source_run_id, text, requestId, config)
        : undefined
    const response =
      submittedFork ??
      (spec
        ? await workflowService.chat(
            spec.id,
            text,
            requestId,
            { session_config: config },
            target,
            revision,
          )
        : await localService.create(agent.id, target, text, requestId, target ? undefined : config))
    if (submittedFork) onForkSubmitted?.(submittedFork.fork)
    const record = cache.current.get(response.run.id) ?? pendingRecord(response.run, text)
    cache.current.set(response.run.id, record)
    if (!contextId) rememberSession(record)
    publishRecords()
    const stillSelected = sessionRef.current === session
    if (stillSelected) {
      const newSession = response.run.sessionId !== session
      chooseSession(response.run.sessionId, false)
      freshSession.current = false
      if (newSession && !submittedFork) void loadHistory.current(response.run.sessionId, false, true)
    }
    return stillSelected && !fork && !contextId && !session
      ? `agent:${agent.id}:${response.run.sessionId}`
      : draftKey
  }
  async function send(steer = false, action?: RequestAction) {
    const text = spec ? draft : draft.trim()
    if (
      (!action && !text.trim()) ||
      readOnly ||
      switching ||
      loading ||
      sending ||
      (!action && !agent.online) ||
      (steer && !canGuide)
    )
      return
    if (!action && spec && hasUnsavedSpec?.()) {
      setError('请先保存右侧 Spec 草稿，再继续对话或确认阶段。')
      return
    }
    const limit = contextId && !steer ? 32 : 48
    if (!action && new TextEncoder().encode(text).length > limit * 1024) {
      setError(`消息不能超过 ${limit} KiB，请缩短后重试。`)
      return
    }
    setError('')
    setSending(true)
    try {
      const result = await direct.send(
        text,
        branchSession ?? session,
        draftConfig,
        () => inbox.submit({ delivery_mode: steer ? 'steer' : 'queue', body: text }),
        (saved) => postChat(saved.body, saved.id, saved.config, saved.target, saved.revision),
        action,
        async (receipt) => {
          if (sessionRef.current !== session) return
          if (fork && !fork.id) {
            const forks = await localService.chatForks(fork.source_session_id)
            const created = forks.find((item) => item.id === receipt.session)
            if (!created) throw new Error('原分支已不可用，请检查历史。')
            onForkSubmitted?.(created)
          }
          if (sessionRef.current !== session) return
          freshSession.current = false
          chooseSession(receipt.session, false)
          void loadHistory.current(receipt.session, false, true)
          return !fork && !contextId ? `agent:${agent.id}:${receipt.session}` : draftKey
        },
      )
      if (result.notice) setError(result.notice)
      if (result.confirmed) finishSend(result.nextKey, result.submitted)
    } catch (failure) {
      setError(
        failure instanceof Error
          ? failure.message
          : '发送失败，消息已保留，请重试。',
      )
    } finally {
      setSending(false)
      if (document.activeElement === document.body || document.activeElement?.closest('.composer'))
        input.current?.focus()
    }
  }
  async function selectSession(entry?: SessionSummary) {
    if (switching) return
    setError('')
    if (!contextPath) {
      freshSession.current = !entry
      chooseSession(entry?.id ?? '')
      closeSessionHistory(!entry)
      return
    }
    if (entry?.agent_id && entry.agent_id !== agent.id) {
      setArchived(true)
      chooseSession(entry.id)
      closeSessionHistory()
      return
    }
    if (entry && entry.id === currentScopeSession) {
      setArchived(false)
      chooseSession(entry.id)
      closeSessionHistory()
      return
    }
    setSwitching(true)
    try {
      const { session_id, context } = await request<{ session_id: string; context: ChatContext }>(
        contextPath,
        {
          method: 'POST',
          body: JSON.stringify({ session_id: entry?.id ?? null }),
        },
      )
      setContext(context)
      setPollError('')
      setArchived(false)
      chooseSession(session_id, !!entry)
      if (!entry) void loadHistory.current(session_id, false, true)
      closeSessionHistory(!entry)
      void reinService.refreshWorkflow()
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : '切换会话失败')
    } finally {
      setSwitching(false)
    }
  }
  async function begin() {
    if (!spec) return
    setStarting(true)
    setError('')
    try {
      await workflowService.beginSpec(spec.id)
      await reinService.refreshWorkflow()
      await loadHistory.current(sessionRef.current, false)
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : '开始对话失败，请重试。')
    } finally {
      setStarting(false)
    }
  }
  async function cancel(run: AgentRun) {
    setCancelling(run.id)
    try {
      await localService.stopSession(run.sessionId)
      await inbox.reload()
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : '取消请求失败，请重试。')
    } finally {
      setCancelling(undefined)
    }
  }
  const panel = (
    <section
      className="chat-panel"
      aria-label={fork ? '侧边对话' : 'Agent 对话'}
      hidden={hidden || (showChatSwitch && showSideChat)}
    >
      {fork && onCloseFork && onDeleteFork ? (
        <BranchHeader
          id={fork.id}
          title={fork.title ?? (hasMore ? null : (visible[0]?.prompt ?? null))}
          onClose={onCloseFork}
          onDelete={() => {
            setDraft('')
            onDeleteFork()
          }}
        />
      ) : (
        <header className="panel-header chat-header">
          <AgentAvatar agent={agent} size={24} />
          <div className="chat-heading">
            <h1>{title ?? agent.name}</h1>
            <span>
              {spec ? `主 Agent · ${agent.name}` : `${agent.cli} · ACP`} ·{' '}
              {agent.disabled
                  ? 'Agent 已下线'
                  : agent.online
                    ? '在线'
                    : 'reind 离线'}
            </span>
          </div>
          {!historyOpen && (
            <Button
              ref={historyButton}
              color="inherit"
              startIcon={<Icon name={History} />}
              onClick={() => {
                setHistoryOpen(true)
                if (contextPath) void loadHistory.current(sessionRef.current, false)
              }}
            >
              会话历史
            </Button>
          )}
          <Button
            startIcon={<Icon name={Plus} />}
            aria-busy={switching || undefined}
            disabled={!!contextId && (switching || !!active || sending || starting)}
            onClick={() => void selectSession()}
          >
            新对话
          </Button>
        </header>
      )}
      {scopeLabel && contextId && (
        <p className="hub-chat-context" title={scopeLabel}>
          {scopeLabel}
        </p>
      )}
      {(error || pollError) && (
        <Alert
          severity="error"
          className="hub-alert"
          action={
            <Button
              onClick={() => {
                sseHub.retry()
                void loadHistory.current(sessionRef.current, false)
              }}
            >
              重试
            </Button>
          }
        >
          {error || pollError}
        </Alert>
      )}
      {!agent.online && (
        <Alert severity="warning" className="hub-alert">
          {agent.disabled
              ? `此 Agent 已下线，历史记录仍可查看。通过 rein agent up ${agent.name} 上线后可继续对话。`
              : 'Daemon 当前离线。执行记录仍可查看，连接恢复后可继续对话。'}
        </Alert>
      )}
      {historyOpen && (
        <SessionHistory
          sessions={sessions}
          session={session}
          loading={loading}
          scopeSession={contextPath ? (archived ? currentScopeSession : session) : undefined}
          canDeleteRemote={(entry) => {
            const owner =
              entry.agent_id && entry.agent_id !== agent.id
                ? members.find(({ id }) => id === entry.agent_id)
                : agent
            return owner?.memory?.provider === 'openviking'
          }}
          onBack={() => closeSessionHistory()}
          selecting={switching || (!!contextPath && (sending || starting))}
          onDelete={async (id, deleteRemote) => {
            await localService.deleteSession(
              agent.id,
              id,
              sessionRef.current,
              deleteRemote,
              contextPath || undefined,
            )
            forgetSessions([id])
          }}
          onSelect={(entry) => void selectSession(entry)}
        />
      )}
      <div
        className="messages"
        hidden={historyOpen}
        ref={log}
        role="log"
        aria-label={fork ? '侧边对话聊天记录' : `${agent.name}的聊天记录`}
        aria-live="polite"
        aria-busy={loading}
        onScroll={(event) => {
          if (historyOpen) return
          const panel = event.currentTarget
          followBottom.current = panel.scrollHeight - panel.clientHeight - panel.scrollTop < 64
          if (panel.scrollTop < 40 && hasMore && !loading && !loadingOlder)
            void loadHistory.current(sessionRef.current, true)
        }}
      >
        {fork && onForkSource && (
          <BranchHistory
            source={fork.source_run_id}
            agent={agent}
            userName={userName}
            prompt={visiblePrompt}
            onSource={onForkSource}
          />
        )}
        {hasMore && (
          <Button
            size="small"
            disabled={loading || loadingOlder}
            onClick={() => {
              void loadHistory.current(sessionRef.current, true)
            }}
          >
            {loadingOlder ? '正在加载更早记录…' : '加载更早记录'}
          </Button>
        )}
        {(() => {
          const lastModelByAgent = new Map<string, string>()
          const startedByTaskRun = new Map<string, TaskMessage>()
          const startedByTask = new Map<string, TaskMessage>()
          const taskChipStatus = (id: string) => {
            const taskItem = workflow?.tasks.find((task) => task.id === id)
            if (!taskItem) return undefined
            if (taskExecution(taskItem) === 'waiting') return 'waiting'
            if (taskItem.error) return 'error'
            if (taskItem.status === 'running') return 'running'
            if (taskItem.status === 'done') return 'done'
            return 'todo'
          }
          const renderTaskChip = (id: string, label: string) => {
            const status = taskChipStatus(id)
            if (!onTask) {
              return (
                <span className={`group-mention group-mention-task${status ? ` is-${status}` : ''}`}>
                  <ListTodo
                    size={12}
                    strokeWidth={1.9}
                    className="group-mention-icon"
                    aria-hidden="true"
                  />
                  <span>{label}</span>
                </span>
              )
            }
            return (
              <button
                type="button"
                className={`group-mention group-mention-task is-clickable${status ? ` is-${status}` : ''}`}
                onClick={() => onTask(id)}
              >
                <ListTodo
                  size={12}
                  strokeWidth={1.9}
                  className="group-mention-icon"
                  aria-hidden="true"
                />
                <span>{label}</span>
              </button>
            )
          }
          const renderSystemContent = (text: string, taskId: string, receipt?: string) => {
            const taskTitle = workflow?.tasks.find((task) => task.id === taskId)?.title
            if (taskTitle && taskTitle !== taskId) {
              const bracketed = `「${taskTitle}」`
              if (text.includes(bracketed)) {
                const segments = text.split(bracketed)
                return segments.map((segment, index) => (
                  <Fragment key={index}>
                    {segment && <ChatText text={segment} receipt={receipt} />}
                    {index < segments.length - 1 && renderTaskChip(taskId, taskTitle)}
                  </Fragment>
                ))
              }
              if (text.includes(taskTitle)) {
                const segments = text.split(taskTitle)
                return segments.map((segment, index) => (
                  <Fragment key={index}>
                    {segment && <ChatText text={segment} receipt={receipt} />}
                    {index < segments.length - 1 && renderTaskChip(taskId, taskTitle)}
                  </Fragment>
                ))
              }
            }
            return <ChatText text={text} receipt={receipt} />
          }
          const snippetOf = (text: string, max = 56) => {
            const single = text.replace(/\s+/g, ' ').trim()
            return single.length > max ? single.slice(0, max) + '…' : single
          }
          const jumpToMessage = (id: string) => {
            const container = log.current
            if (!container) return
            const targetEl = container.querySelector<HTMLElement>(
              `[data-message-anchor="${CSS.escape(id)}"]`,
            )
            if (!targetEl) return
            targetEl.scrollIntoView({ behavior: 'smooth', block: 'center' })
            targetEl.classList.remove('is-quote-highlighted')
            void targetEl.offsetWidth
            targetEl.classList.add('is-quote-highlighted')
            window.setTimeout(() => targetEl.classList.remove('is-quote-highlighted'), 1600)
          }
          return timeline.map((item) => {
            if (item.kind !== 'run') {
              const msg = item.message
              const msgAgent = members.find((entry) => entry.id === msg.agent_id)
              const currentTask = workflow?.tasks.find((task) => task.id === msg.task_id)
              const matchedStart =
                msg.kind !== 'started'
                  ? ((msg.run_id
                      ? startedByTaskRun.get(`${msg.task_id}:${msg.run_id}`)
                      : undefined) ?? startedByTask.get(msg.task_id))
                  : undefined
              if (msg.kind === 'started') {
                if (msg.run_id) startedByTaskRun.set(`${msg.task_id}:${msg.run_id}`, msg)
                startedByTask.set(msg.task_id, msg)
              }
              const isNoteRunning =
                msg.kind === 'started' &&
                currentTask?.status === 'running' &&
                (!msg.run_id || msg.run_id === currentTask.last_run_id)
              const noteStateTitle =
                msg.kind === 'completed'
                  ? '已完成'
                  : msg.kind === 'stopped'
                    ? '已停止'
                    : msg.kind === 'dispatch_failed'
                      ? '启动失败'
                      : isNoteRunning
                        ? '执行中'
                        : undefined
              const canRetry =
                currentTask?.status === 'todo' &&
                !currentTask.superseded &&
                (currentTask.error || (currentTask.paused && currentTask.attempt > 0)) &&
                (msg.kind === 'dispatch_failed' ||
                  (msg.run_id === currentTask.last_run_id &&
                    ['stopped', 'completed'].includes(msg.kind)))
              const resolvedRunId = msg.run_id ?? currentTask?.run_id ?? currentTask?.last_run_id
              return (
                <Fragment key={msg.id}>
                  <article
                    className="message agent-message"
                    data-message-anchor={msg.id}
                    data-task-message={msg.kind}
                    data-task-running={isNoteRunning ? 'true' : undefined}
                    data-task-state={taskChipStatus(msg.task_id)}
                    aria-label={
                      noteStateTitle
                        ? `${noteStateTitle}的${msg.kind === 'started' ? '任务状态' : '任务结果'}消息`
                        : undefined
                    }
                  >
                    <AgentAvatarConfig
                      agent={msgAgent}
                      runId={resolvedRunId}
                      runtime
                      active={isNoteRunning}
                      sourceLabel="任务会话"
                    />
                    <div className="message-content">
                      <div className="message-author">
                        <strong>{msgAgent?.name || msg.agent_id}</strong>
                        <time dateTime={new Date(msg.created_at).toISOString()}>
                          {formatChatTime(msg.created_at)}
                        </time>
                        {isNoteRunning && (
                          <span className="task-note-running" title="执行中">
                            <StatusDot status="running" />
                          </span>
                        )}
                      </div>
                      {matchedStart && (
                        <button
                          type="button"
                          className="group-reply-quote"
                          onClick={() => jumpToMessage(matchedStart.id)}
                          title="跳转到引用消息"
                        >
                          <CornerUpLeft
                            size={12}
                            className="group-reply-quote-icon"
                            aria-hidden="true"
                          />
                          <span className="group-reply-quote-author">
                            {members.find((entry) => entry.id === matchedStart.agent_id)?.name ||
                              matchedStart.agent_id}
                          </span>
                          <span className="group-reply-quote-text">
                            {snippetOf(matchedStart.content)}
                          </span>
                        </button>
                      )}
                      <Paper elevation={0} className="message-bubble">
                        <span>
                          {renderSystemContent(item.content, msg.task_id, taskMentionKey(msg.id))}
                        </span>
                      </Paper>
                      {item.preview && (
                        <div className="message-handoff-row">
                          <TaskArtifactSummary {...item.preview} runId={resolvedRunId} />
                        </div>
                      )}
                      {(onTask || (isNoteRunning && currentTask) || canRetry) && (
                        <div className="hub-message-footer">
                          <div className="hub-message-actions">
                            {onTask && (
                              <Action
                                label={msg.kind === 'waiting' ? '查看任务交互' : '打开任务'}
                                onClick={() => onTask(msg.task_id)}
                              >
                                <ListTodo size={14} />
                              </Action>
                            )}
                            {isNoteRunning && currentTask && (
                              <Action
                                label="停止任务"
                                onClick={() =>
                                  void workflowService
                                    .taskAction(currentTask.id, 'stop')
                                    .then(() => reinService.refreshWorkflow())
                                    .catch((failure) => setError(String(failure)))
                                }
                              >
                                <Square size={12} />
                              </Action>
                            )}
                            {canRetry && (
                              <Action
                                label="重试任务"
                                onClick={() =>
                                  void workflowService
                                    .taskAction(msg.task_id, 'retry')
                                    .then(() => reinService.refreshWorkflow())
                                    .catch((failure) => setError(String(failure)))
                                }
                              >
                                <RotateCcw size={14} />
                              </Action>
                            )}
                          </div>
                        </div>
                      )}
                      {msg.update_error && (
                        <Button
                          onClick={() =>
                            void workflowService
                              .retryTaskUpdate(msg.id)
                              .then(() => reinService.refreshWorkflow())
                              .catch((failure) => setError(String(failure)))
                          }
                        >
                          重试文档同步
                        </Button>
                      )}
                    </div>
                  </article>
                  {msg.kind === 'update_waiting' &&
                    msg.run_id &&
                    sessionMessages.findLast(
                      (message) =>
                        message.kind === 'update_waiting' && message.run_id === msg.run_id,
                    )?.id === msg.id && <RunInteraction id={msg.run_id} />}
                </Fragment>
              )
            }
            const currentModel = runModelId(item.record.run)
            const previousModel = lastModelByAgent.get(item.record.run.agentId)
            const modelChanged = !!currentModel && !!previousModel && previousModel !== currentModel
            if (currentModel) lastModelByAgent.set(item.record.run.agentId, currentModel)
            return (
              <RunMessages
                key={item.record.run.id}
                modelChanged={modelChanged}
                record={
                  contextId && !item.record.run.specTurn
                    ? {
                        ...item.record,
                        prompt: visiblePrompt(item.record.prompt),
                      }
                    : item.record
                }
                agent={
                  item.record.run.agentId === agent.id
                    ? agent
                    : (members.find(({ id }) => id === item.record.run.agentId) ?? {
                        ...agent,
                        id: item.record.run.agentId,
                        name: item.record.run.agentId,
                      })
                }
                userName={userName}
                sideChat={forks.find((entry) => entry.source_run_id === item.record.run.id)}
                sideChatSelected={openedFork?.source_run_id === item.record.run.id}
                createSideChat={
                  onForkVisibilityChange && item.record.run.canFork && !readOnly
                    ? (button) => openFork(item.record, button)
                    : undefined
                }
              />
            )
          })
        })()}
        {inbox.steerMessages.map((msg) => (
            <article key={msg.id} className="message message-user message-steer">
              <div className="message-content">
                <div className="message-author">
                  <strong>你 · 指导（Steer）</strong>
                  <span className="muted">
                    {msg.state === 'accepted' || msg.state === 'delivered'
                      ? 'Agent 已接收'
                      : msg.state === 'delivering'
                        ? '正在发送…'
                        : msg.state}
                  </span>
                </div>
                <Paper elevation={0} className="message-bubble">
                  <ChatText text={msg.body} />
                </Paper>
              </div>
            </article>
          ))}
        {!fork && !visible.length && !sessionMessages.length && (
          <div className="empty-message">
            <Icon name="chat" />
            <p>{loading ? '正在读取执行记录…' : `与 ${agent.name} 开始对话`}</p>
            {spec && !spec.document_run_id && !sessions.length && !readOnly ? (
              <Button
                variant="contained"
                disabled={loading || starting || !agent.online}
                onClick={() => void begin()}
              >
                {starting ? '正在开始…' : spec.error ? '重试开始对话' : '开始 Spec 对话'}
              </Button>
            ) : null}
          </div>
        )}
      </div>
      <div className="composer-dock hub-composer-dock" hidden={historyOpen}>
        {active && (
          <div className="hub-run-status" role="status">
            <span>
              {runStatus(active.run)}
              {active.run.cancelRequested ? ' · 已请求取消，等待执行停止' : ''}
            </span>
            <Button
              size="small"
              color="error"
              disabled={cancelling === active.run.id || active.run.cancelRequested}
              onClick={() => {
                void cancel(active.run)
              }}
            >
              停止执行
            </Button>
          </div>
        )}
        {direct.pending && !sending && <RequestNotice text={direct.pending.body} busy={sending} act={action=>void send(false,action)} />}
          <SessionInboxPanel key={inboxSessionId}
            pendingMessages={inbox.pendingMessages}
            notifications={inbox.notifications}
            sessionState={inbox.sessionState}
            stopping={inbox.stopping}
            onStopBackground={inbox.stopBackground}
            onReadNotification={inbox.readNotification}
            paused={inbox.paused}
            pauseReason={inbox.pauseReason}
            busyId={inbox.busyId}
            resuming={inbox.resuming}
            inboxError={inbox.inboxError}
            pendingIntent={inbox.pendingIntent}
            intentNotice={inbox.intentNotice}
            checking={inbox.checking}
            onDiscardPending={inbox.discardPending}
            onEdit={inbox.editMessage}
            onWithdraw={inbox.withdrawMessage}
            withdrawn={inbox.withdrawn}
            onDismiss={inbox.dismissWithdrawal}
            onResolve={inbox.resolveUncertain}
            onResume={inbox.resume}
          />
        {readOnly ? (
          <p className="hub-chat-context">
            {contextId ? '此主 Agent 的历史会话仅供查看' : '请在所属需求或 Spec 中继续此会话'}
          </p>
        ) : (
          <Paper
            component="form"
            variant="outlined"
            className="composer"
            onSubmit={(event) => {
              event.preventDefault()
              void send()
            }}
          >
            <InputBase
              autoFocus={!!fork}
              inputRef={input}
              multiline
              minRows={2}
              maxRows={5}
              fullWidth
              disabled={switching}
              value={draft}
              onChange={(event) => {
                if (!fork && !contextId && !session && !freshSession.current) {
                  freshSession.current = true
                  persistSession(agent.id, '')
                }
                setDraft(event.target.value)
              }}
              placeholder={fork ? '发送给侧边对话…' : `发送给 ${agent.name}…`}
              inputProps={{ 'aria-label': fork ? '发送侧边对话消息' : '发送消息' }}
              onKeyDown={(event) => {
                if (handleHistoryKeyDown(event)) return
                const action = chatEnter(event, !!active, sendMode)
                if (action) void send(action === 'steer')
              }}
            />
            {active && (
              <div className="composer-active-hint">
                {canGuide
                  ? `Enter 排队 · ${steerShortcut} 立即指导`
                  : inbox.steerUnsupported
                    ? '当前 Agent 不支持运行中指导，请使用排队发送'
                    : 'Enter 排队，结束后发送'}
              </div>
            )}
            <div className="composer-actions">
              <ComposerPlusMenu disabled={loading || switching || sending} />
              <ComposerConfig
                agent={agent.id}
                session={persistedSession}
                active={!!active}
                draft={draftConfig}
                onDraft={setDraftConfig}
              />
              <div className="composer-actions-right">
                <SessionUsageBadge
                  sessionId={
                    active?.run.sessionId || persistedSession || undefined
                  }
                  tick={`${visible.length}:${visible[visible.length - 1]?.run.state || ''}:${visible[visible.length - 1]?.events.length || 0}`}
                />
                {active && !readOnly && (
                  <Button
                    size="small"
                    title={
                      canGuide
                        ? `${steerShortcut} 立即指导（Steer）`
                        : '当前连接不支持运行中 Steer（需要已验证的 ACP v2），请使用排队发送（Queue）'
                    }
                    disabled={!canGuide || loading || sending || !agent.online || !draft.trim()}
                    onClick={() => void send(true)}
                  >
                    发送指导
                  </Button>
                )}
                <ChatSendButton
                  label={active ? '排队发送' : '发送消息按钮'}
                  sendMode={sendMode}
                  active={!!active}
                  canGuide={canGuide}
                  disabled={
                    loading ||
                    switching ||
                    sending ||
                    !agent.online ||
                    !draft.trim()
                  }
                  className="send-button"
                />
              </div>
            </div>
          </Paper>
        )}
      </div>
    </section>
  )
  if (fork || !onForkVisibilityChange) return panel
  return (
    <div
      className={`chat-panel chat-panes${showChatSwitch ? ' has-chat-switch' : ''}`}
      ref={panes}
      style={
        hasSideChat && canSplitChat
          ? {
              gridTemplateColumns: `clamp(${minimumPaneWidth}px, ${mainPaneWidth ?? `calc(100% - ${minimumPaneWidth + 1}px)`}, calc(100% - ${minimumPaneWidth + 1}px)) 1px minmax(${minimumPaneWidth}px, 1fr)`,
            }
          : undefined
      }
    >
      {showChatSwitch && (
        <div className="chat-view-switch" role="group" aria-label="切换聊天栏">
          <Button
            size="small"
            aria-pressed={!showSideChat}
            variant={showSideChat ? 'text' : 'contained'}
            onClick={() => setShowSideChat(false)}
          >
            主 Chat
          </Button>
          <Button
            size="small"
            aria-pressed={showSideChat}
            variant={showSideChat ? 'contained' : 'text'}
            onClick={() => setShowSideChat(true)}
          >
            侧边对话
          </Button>
        </div>
      )}
      {panel}
      {openedFork && (
        <>
          {canSplitChat && (
            <div
              className="split-divider"
              role="separator"
              tabIndex={0}
              aria-label="调整主栏与侧边对话宽度"
              aria-orientation="vertical"
              title="双击等分主栏与侧边对话"
              onDoubleClick={centerChatPanes}
              onKeyDown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault()
                  centerChatPanes()
                }
                if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
                  e.preventDefault()
                  resizeChatPanes(
                    e.currentTarget.getBoundingClientRect().left +
                      (e.key === 'ArrowRight' ? 24 : -24),
                  )
                }
              }}
              onPointerDown={(e) => {
                e.preventDefault()
                e.currentTarget.setPointerCapture(e.pointerId)
              }}
              onPointerMove={(e) => {
                if (e.currentTarget.hasPointerCapture(e.pointerId)) resizeChatPanes(e.clientX)
              }}
            >
              <span className="split-handle">
                <Icon name="drag" size={14} />
              </span>
            </div>
          )}
          <AgentChat
            key={openedFork.source_run_id}
            agent={agent}
            userName={userName}
            sendMode={sendMode}
            fork={openedFork}
            hidden={showChatSwitch && !showSideChat}
            onForkActivity={setForkActivity}
            onForkSubmitted={(created) => {
              forkRequest.current?.abort()
              setForks((previous) => [
                ...previous.filter((entry) => entry.id !== created.id),
                created,
              ])
              setSelectedFork((previous) =>
                previous?.source_run_id === created.source_run_id ? created : previous,
              )
            }}
            onCloseFork={closeFork}
            onDeleteFork={() => {
              forkRequest.current?.abort()
              setForks((previous) => previous.filter((item) => item.id !== openedFork.id))
              closeFork()
            }}
            onForkSource={() => focusForkSource(openedFork.source_run_id)}
          />
        </>
      )}
    </div>
  )
}

function sessionText(prompt: string) {
  const text = visiblePrompt(prompt).trim()
  if (text.startsWith('REIN TASK RUNTIME\n')) {
    return {
      title: text.match(/^TITLE: (.+)$/m)?.[1] || '任务执行',
      preview: text.match(/^DESCRIPTION: (.+)$/m)?.[1] || '',
    }
  }
  if (text.startsWith('REIN SPEC TASK UPDATE\n')) {
    const payload = text.split('\nTASK_UPDATE_JSON: ').at(-1) ?? ''
    let preview = ''
    try {
      const update = decodeJson<{ report?: string }>(payload)
      if (typeof update?.report === 'string') preview = update.report.trim()
    } catch {
      // Older records may lack a structured report.
    }
    return { title: '同步 Spec 任务状态', preview }
  }
  const [title, ...rest] = text.split('\n')
  return { title: title.trim() || '未命名会话', preview: rest.join(' ').trim() }
}

function contextLabel(context?: ChatContext | null) {
  return context
    ? [context.project_name, context.requirement_title, context.spec_title]
        .filter(Boolean)
        .join(' / ')
    : ''
}

function SessionHistory({
  sessions,
  session,
  loading,
  scopeSession,
  canDeleteRemote,
  selecting,
  onBack,
  onSelect,
  onDelete,
}: {
  sessions: SessionSummary[]
  session: string
  loading: boolean
  scopeSession?: string
  canDeleteRemote: (entry: SessionSummary) => boolean
  selecting: boolean
  onBack: () => void
  onSelect: (entry: SessionSummary) => void
  onDelete: (id: string, deleteRemote: boolean) => Promise<void>
}) {
  const heading = useRef<HTMLHeadingElement>(null)
  const search = useRef<HTMLInputElement>(null)
  const trigger = useRef<HTMLButtonElement>(null)
  const [query, setQuery] = useState('')
  const [today] = useState(() => new Date())
  const [confirmId, setConfirmId] = useState<string>()
  const [deleteRemote, setDeleteRemote] = useState(false)
  const [deleting, setDeleting] = useState(false)
  const [deleteError, setDeleteError] = useState('')
  const term = query.trim().toLowerCase()
  const entries = useMemo(
    () => sessions.map((item) => ({ ...item, ...sessionText(item.prompt) })),
    [sessions],
  ).filter(({ title, preview, context, agent_id }) =>
    `${title} ${preview} ${contextLabel(context)} ${agent_id ?? ''}`.toLowerCase().includes(term),
  )
  const yesterday = new Date(today)
  yesterday.setDate(today.getDate() - 1)

  useLayoutEffect(() => heading.current?.focus(), [])

  function cancelDelete() {
    if (deleting) return
    setConfirmId(undefined)
    setDeleteError('')
    requestAnimationFrame(() => trigger.current?.focus())
  }

  async function remove(entry: SessionSummary) {
    const { id } = entry
    if (id === session || id === scopeSession || selecting || deleting) return
    setDeleting(true)
    setDeleteError('')
    try {
      await onDelete(id, canDeleteRemote(entry) && deleteRemote)
      setConfirmId(undefined)
      search.current?.focus()
    } catch (failure) {
      setDeleteError(failure instanceof Error ? failure.message : '删除会话失败')
    } finally {
      setDeleting(false)
    }
  }

  return (
    <section className="hub-session-history" aria-label="会话历史" aria-busy={loading}>
      <div className="hub-session-history-content">
        <Button color="inherit" startIcon={<Icon name={ChevronLeft} />} onClick={onBack}>
          返回对话
        </Button>
        <h2 ref={heading} tabIndex={-1}>
          会话历史
        </h2>
        <TextField
          inputRef={search}
          type="search"
          fullWidth
          disabled={deleting}
          value={query}
          placeholder="搜索会话"
          onChange={(event) => {
            setQuery(event.target.value)
            if (!deleting) setConfirmId(undefined)
          }}
          slotProps={{
            htmlInput: { 'aria-label': '搜索会话' },
            input: {
              startAdornment: (
                <InputAdornment position="start">
                  <Icon name={Search} size={17} />
                </InputAdornment>
              ),
            },
          }}
        />
        {!confirmId && deleteError && (
          <Alert severity="error" sx={{ mt: 1 }} onClose={() => setDeleteError('')}>
            {deleteError}
          </Alert>
        )}
        {entries.length ? (
          <ul>
            {entries.map((entry) => {
              const {
                id,
                title,
                preview,
                created_at,
                project_session: projectSession,
                context,
              } = entry
              const path = contextLabel(context)
              const date = created_at ? new Date(created_at) : null
              const current = id === (scopeSession ?? session)
              const canDelete = id !== session && !current && (!!scopeSession || !projectSession)
              const confirming = canDelete && confirmId === id
              return (
                <li
                  key={id}
                  onKeyDown={(event) => {
                    if (confirming && event.key === 'Escape') cancelDelete()
                  }}
                >
                  <button
                    type="button"
                    className="hub-session-history-row"
                    aria-current={id === session || undefined}
                    disabled={deleting || selecting}
                    onClick={() => {
                      if (!confirming) onSelect(entry)
                    }}
                  >
                    <span className="hub-session-history-label">
                      <span>
                        <strong title={title}>{title}</strong>
                        {current ? (
                          <small>当前会话</small>
                        ) : (
                          id === session && <small>正在查看</small>
                        )}
                        {projectSession && !context && id !== session && <small>项目会话</small>}
                      </span>
                      {path && (
                        <span className="hub-session-history-preview" title={path}>
                          {path}
                        </span>
                      )}
                      {preview && <span className="hub-session-history-preview">{preview}</span>}
                    </span>
                    {date && Number.isFinite(date.getTime()) && (
                      <time dateTime={created_at}>
                        {date.toDateString() === today.toDateString()
                          ? '今天'
                          : date.toDateString() === yesterday.toDateString()
                            ? '昨天'
                            : date.toLocaleDateString('zh-CN', {
                                month: 'short',
                                day: 'numeric',
                                year:
                                  date.getFullYear() === today.getFullYear()
                                    ? undefined
                                    : 'numeric',
                              })}
                      </time>
                    )}
                  </button>
                  {canDelete && (
                    <div className="hub-session-history-actions" hidden={confirming}>
                      <IconButton
                        size="small"
                        aria-label={`删除会话 ${title}`}
                        disabled={deleting || selecting}
                        onClick={(event) => {
                          trigger.current = event.currentTarget
                          setConfirmId(id)
                          setDeleteRemote(false)
                          setDeleteError('')
                        }}
                      >
                        <Trash2 size={17} aria-hidden="true" />
                      </IconButton>
                    </div>
                  )}
                  {confirming && (
                    <ClickAwayListener
                      onClickAway={() => {
                        if (deleting) return
                        setConfirmId((current) => (current === id ? undefined : current))
                        setDeleteError('')
                      }}
                    >
                      <div
                        className="hub-session-delete-confirm"
                        role="group"
                        aria-label="确认删除会话"
                      >
                        <div className="hub-session-delete-details">
                          <strong>删除这段会话？</strong>
                          {canDeleteRemote(entry) && (
                            <div className="hub-session-delete-option">
                              <FormControlLabel
                                label="同时删除 OpenViking 会话"
                                control={
                                  <Checkbox
                                    size="small"
                                    checked={deleteRemote}
                                    disabled={deleting}
                                    onChange={(_, checked) => setDeleteRemote(checked)}
                                  />
                                }
                              />
                              <Tooltip
                                title="清除远程消息和归档，已提取的长期记忆仍保留。"
                                describeChild
                                disableInteractive
                              >
                                <IconButton size="small" aria-label="OpenViking 删除说明">
                                  <Info size={14} aria-hidden="true" />
                                </IconButton>
                              </Tooltip>
                            </div>
                          )}
                          {deleteError && <small role="alert">{deleteError}</small>}
                        </div>
                        <div className="hub-session-delete-actions">
                          <Button
                            size="small"
                            color="inherit"
                            autoFocus
                            disabled={deleting}
                            onClick={cancelDelete}
                          >
                            取消
                          </Button>
                          <Button
                            size="small"
                            color="error"
                            disabled={deleting}
                            onClick={() => void remove(entry)}
                          >
                            {deleting ? '正在删除…' : '删除'}
                          </Button>
                        </div>
                      </div>
                    </ClickAwayListener>
                  )}
                </li>
              )
            })}
          </ul>
        ) : (
          <p className="hub-session-history-empty" role="status">
            {loading ? '正在读取会话历史…' : term ? '没有找到匹配的会话' : '还没有会话'}
          </p>
        )}
      </div>
    </section>
  )
}

export function RunMessages({
  record,
  agent,
  userName,
  directory = agent.directory ?? undefined,
  hidePrompt = false,
  sideChat,
  sideChatSelected,
  createSideChat,
  onStop,
  extraActions,
  modelChanged = false,
  replyHeader,
  anchorId,
}: {
  record: LoadedRun
  agent: Agent
  userName: string
  directory?: string
  hidePrompt?: boolean
  sideChat?: ChatFork
  sideChatSelected?: boolean
  createSideChat?: (button: HTMLElement) => void
  onStop?: () => void
  extraActions?: ReactNode
  modelChanged?: boolean
  replyHeader?: ReactNode
  anchorId?: string
}) {
  const modelSummary = runModelSummary(record.run)
  const changeRecords = useMemo(() => [record], [record])
  const [now, setNow] = useState(Date.now)
  const [infoAnchor, setInfoAnchor] = useState<HTMLElement | null>(null)
  const [copyStatus, setCopyStatus] = useState('')
  const done = terminalRun(record.run)
  useEffect(() => {
    if (done) return
    const timer = window.setInterval(() => setNow(Date.now()), 1000)
    return () => window.clearInterval(timer)
  }, [done])
  const items = new Map<
    string,
    | { kind: 'text'; text: string; reasoning: boolean; itemId: string }
    | { kind: 'tool'; tool: NonNullable<AgentEvent['tool']> }
  >()
  const errors: string[] = []
  const legacySegments = new Map<string, string[]>()
  let activeLegacyText: string | undefined
  for (const event of record.events) {
    if (event.text) {
      const item = event.text
      const baseKey = `${item.reasoning ? 'reasoning' : 'text'}:${item.itemId}`
      let key = baseKey
      let text = item.text
      // Older runtimes aggregated anonymous ACP chunks by kind for the entire
      // turn. Recover their original ordering from the saved streaming deltas.
      if (/^[0-9a-f-]{36}:(answer|thought)$/.test(item.itemId)) {
        const segments = legacySegments.get(baseKey) ?? []
        if (item.complete && segments.length > 0) {
          key = segments[segments.length - 1]
          const prefix = segments.slice(0, -1).map((id) => {
            const segment = items.get(id)
            return segment?.kind === 'text' ? segment.text : ''
          }).join('')
          if (text.startsWith(prefix)) {
            text = text.slice(prefix.length)
          } else {
            // Keep the authoritative snapshot when some historical deltas are missing.
            for (const id of segments.slice(0, -1)) items.delete(id)
          }
          if (activeLegacyText === baseKey) activeLegacyText = undefined
        } else if (!item.complete) {
          if (activeLegacyText !== baseKey) {
            key = segments.length ? `${baseKey}:${event.sequence}` : baseKey
            segments.push(key)
            legacySegments.set(baseKey, segments)
          } else {
            key = segments[segments.length - 1]
          }
          activeLegacyText = baseKey
        }
      } else if (!item.complete) {
        activeLegacyText = undefined
      }
      const previous = items.get(key)
      items.set(key, {
        kind: 'text',
        text: item.complete
          ? text
          : (previous?.kind === 'text' ? previous.text : '') + text,
        reasoning: item.reasoning,
        itemId: item.itemId,
      })
    }
    if (event.tool) {
      activeLegacyText = undefined
      const key = `tool:${event.tool.callId}`
      const previous = items.get(key)
      const tool = previous?.kind === 'tool' ? previous.tool : undefined
      items.set(key, {
        kind: 'tool',
        tool: {
          ...tool,
          ...event.tool,
          name: event.tool.name || tool?.name || '',
          inputJson: event.tool.inputJson || tool?.inputJson || '',
          outputJson: event.tool.outputJson || tool?.outputJson || '',
        },
      })
    }
    if (event.interaction) {
      activeLegacyText = undefined
    }
    if (event.error) {
      const message = event.error.message
      if (!errors.includes(message)) errors.push(message)
    }
  }
  const waiting = ['RUN_STATE_WAITING_APPROVAL', 'RUN_STATE_WAITING_INPUT'].includes(
    record.run.state,
  )
  const pendingInteractions = waiting ? unresolvedInteractions(record) : []
  const when = formatChatTime(record.created_at)
  // A single reply can arrive as several consecutive ACP message items.
  const orderedItems = Array.from(items.values())
  const answerStart = done
    ? orderedItems.findLastIndex((item) => item.kind === 'tool' || item.reasoning) + 1
    : orderedItems.length
  const answer = orderedItems
    .slice(answerStart)
    .map((item) => (item.kind === 'text' ? item.text : ''))
    .join('\n\n')
  const elapsed = record.run.finishedAt
    ? record.run.finishedAt - Date.parse(record.created_at)
    : done
      ? null
      : now - Date.parse(record.created_at)
  const seconds = elapsed === null ? null : Math.max(0, Math.floor(elapsed / 1000))
  const duration =
    seconds === null
      ? '未记录'
      : `${seconds >= 3600 ? `${Math.floor(seconds / 3600)}小时 ` : ''}${
          seconds >= 60 ? `${Math.floor(seconds / 60) % 60}分 ` : ''
        }${seconds % 60}秒`
  const durationLabel =
    seconds === null
      ? '用时未记录'
      : `${done ? '用时' : runStatus(record.run)} ${duration}`
  const renderedItems = Array.from(items, ([id, item]) => {
    if (item.kind === 'tool') {
      const tool = item.tool
      const parameters = tool.inputJson
        ? decodeJson<Record<string, unknown>>(tool.inputJson)
        : null
      const command =
        parameters && typeof parameters.command === 'string'
          ? parameters.command
          : parameters && typeof parameters.CommandLine === 'string'
            ? parameters.CommandLine
            : undefined
      const cwd = parameters && typeof parameters.cwd === 'string' ? parameters.cwd : undefined
      const preview =
        command ??
        (parameters && Object.values(parameters).find((value) => typeof value === 'string'))
      const output = tool.outputJson ? decodeJson<Record<string, unknown>>(tool.outputJson) : null
      const terminalOutput =
        output && typeof output.terminal_output === 'string'
          ? output.terminal_output
          : output &&
              typeof output.output === 'string' &&
              (command !== undefined || typeof output.exit_code === 'number')
            ? output.output
            : undefined
      const exitCode =
        output && typeof output.exit_code === 'number' ? output.exit_code : undefined
      const signal =
        output && output.signal != null && String(output.signal) !== ''
          ? String(output.signal)
          : undefined
      const isShell = command !== undefined || terminalOutput !== undefined || exitCode !== undefined
      const formatPrettyText = (raw: string) => {
        const trimmed = raw.trim()
        if ((trimmed.startsWith('{') && trimmed.endsWith('}')) || (trimmed.startsWith('[') && trimmed.endsWith(']'))) {
          try {
            return JSON.stringify(JSON.parse(trimmed), null, 2)
          } catch {
            return raw
          }
        }
        return raw
      }
      const trimmedTerminal = terminalOutput !== undefined ? terminalOutput.replace(/\n+$/, '') : undefined
      const isTerminalStub =
        Array.isArray(output) &&
        output.length > 0 &&
        output.every((item) => item && typeof item === 'object' && (item as { type?: unknown }).type === 'terminal')
      const displayOutput =
        trimmedTerminal !== undefined
          ? trimmedTerminal
            ? formatPrettyText(trimmedTerminal)
            : ''
          : output === null
            ? 'Agent 未上报结果'
            : isTerminalStub || Object.keys(output).every((k) => k === 'exit_code' || k === 'signal')
              ? ''
              : JSON.stringify(output, null, 2)
      const extraParams =
        parameters && command !== undefined
          ? Object.fromEntries(
              Object.entries(parameters).filter(
                ([k]) => k !== 'command' && k !== 'CommandLine' && k !== 'cwd',
              ),
            )
          : parameters
      const hasExtraParams = extraParams !== null && Object.keys(extraParams).length > 0

      return (
        <details className={`hub-tool${tool.isError ? ' hub-tool-error' : ''}`} key={id}>
          <summary className="hub-activity-summary">
            <Icon name="code" size={14} />
            <span className="hub-activity-label">
              {tool.complete ? (tool.isError ? '执行失败' : '已运行') : '正在运行'}
              {tool.name ? ` ${tool.name}` : ''}
            </span>
            {preview && preview !== tool.name && (
              <span className="hub-activity-preview">{preview}</span>
            )}
            {exitCode !== undefined && exitCode !== 0 && (
              <span className="hub-tool-exit is-err">exit {exitCode}</span>
            )}
            <span className="hub-activity-chevron">
              <Icon name="down" size={12} />
            </span>
          </summary>
          <div className="hub-activity-content">
            {isShell ? (
              <div className="hub-terminal">
                {command !== undefined && (
                  <div className="hub-terminal-cmd">
                    <span className="hub-terminal-prompt" aria-hidden="true">$</span>
                    <code>{command}</code>
                    {cwd && (
                      <span className="hub-terminal-cwd" title={cwd}>
                        {cwd.split('/').filter(Boolean).slice(-2).join('/')}
                      </span>
                    )}
                  </div>
                )}
                {hasExtraParams && (
                  <pre className="hub-terminal-params">{JSON.stringify(extraParams, null, 2)}</pre>
                )}
                {displayOutput && <pre className="hub-terminal-out">{displayOutput}</pre>}
                {(exitCode !== undefined || signal !== undefined) && (
                  <div className="hub-terminal-meta">
                    {exitCode !== undefined && (
                      <span className={exitCode === 0 ? 'is-ok' : 'is-err'}>
                        退出码：{exitCode}
                      </span>
                    )}
                    {signal !== undefined && <span>信号：{signal}</span>}
                  </div>
                )}
              </div>
            ) : (
              <div className="hub-tool-card">
                {hasExtraParams && (
                  <div className="hub-tool-section">
                    <span className="hub-tool-section-label">参数</span>
                    <pre>{JSON.stringify(extraParams, null, 2)}</pre>
                  </div>
                )}
                <div className="hub-tool-section">
                  <span className="hub-tool-section-label">结果</span>
                  <pre>{displayOutput || '无输出'}</pre>
                </div>
              </div>
            )}
          </div>
        </details>
      )
    }
    return item.reasoning ? (
      <details className="hub-reasoning" key={id}>
        <summary className="hub-activity-summary">
          <Icon name="clock" size={14} />
          <span className="hub-activity-label">思考摘要</span>
          <span className="hub-activity-preview">
            <ChatText text={item.text} />
          </span>
          <span className="hub-activity-chevron">
            <Icon name="down" size={12} />
          </span>
        </summary>
        <div className="hub-activity-content">
          <p>
            <ChatText text={item.text} />
          </p>
        </div>
      </details>
    ) : (
      <div key={id} className="hub-message-text">
        <ChatMarkdown
          text={item.text}
          run={record.run}
          receipt={runMentionKey(record.run.id, item.itemId)}
        />
      </div>
    )
  })
  const progress = renderedItems.slice(0, answerStart)
  async function copyAnswer() {
    try {
      await navigator.clipboard.writeText(answer)
      setCopyStatus('copied')
    } catch {
      setCopyStatus('error')
    }
  }
  return (
    <>
      {!hidePrompt && !record.prompt.startsWith('REIN SPEC TASK UPDATE\n') && (
        <article className="message own" data-run-anchor={`${record.run.id}-user`}>
          <AgentAvatar />
          <div className="message-content">
            <div className="message-author">
              <strong>{userName}</strong>
              {record.run.specTurn?.initial && (
                <span>工作类型：{record.run.specTurn.kind === 'bugfix' ? '修复 bug' : '构建新东西'}</span>
              )}
              <time dateTime={record.created_at}>{when}</time>
            </div>
            <div className="message-bubble-row">
              <Paper elevation={0} className="message-bubble">
                <span>
                  <ChatText text={record.prompt} />
                </span>
              </Paper>
            </div>
          </div>
        </article>
      )}
      {record.command_acks
        ?.filter((ack) => ack.instruction)
        .map((ack) => (
          <article className="message own" key={ack.commandId}>
            <AgentAvatar />
            <div className="message-content">
              <div className="message-author">
                <span>
                  你 · 运行中指导 ·{' '}
                  {ack.state === 'COMMAND_ACK_STATE_APPLIED'
                    ? 'Agent 已接收'
                    : ack.state === 'COMMAND_ACK_STATE_RECEIVED'
                      ? '已排队，本轮结束后执行'
                      : ack.state === 'COMMAND_ACK_STATE_REJECTED'
                        ? '发送失败'
                        : '接收状态待确认'}
                </span>
              </div>
              <div className="message-bubble-row">
                <Paper elevation={0} className="message-bubble">
                  <span>
                    <ChatText text={ack.instruction ?? ''} />
                  </span>
                </Paper>
              </div>
            </div>
          </article>
        ))}
      <article
        className="message agent-message"
        data-run-anchor={`${record.run.id}-agent`}
        data-message-anchor={anchorId}
        tabIndex={createSideChat ? -1 : undefined}
      >
        <AgentAvatarConfig agent={agent} run={record.run} active={!done} />
        <div className="message-content">
          <div className="message-author">
            <strong>{agent.name}</strong>
            {modelChanged && modelSummary && (
              <small className="hub-model-change" title="模型已变更">
                {modelSummary}
              </small>
            )}
            {record.run.finishedAt ? (
              <time
                dateTime={new Date(record.run.finishedAt).toISOString()}
                title="本轮回答结束时间"
              >
                {formatChatTime(record.run.finishedAt)}
              </time>
            ) : done ? (
              <span className="hub-state-label">结束时间未记录</span>
            ) : onStop ? (
              <Tooltip title={`停止 ${agent.name} 本次回复（不影响群聊与其他 Agent）`}>
                <button
                  type="button"
                  className="run-inline-stop-btn"
                  aria-label={`停止 ${agent.name} 回复`}
                  disabled={record.run.cancelRequested}
                  onClick={onStop}
                >
                  <Square size={9} fill="currentColor" aria-hidden="true" />
                  <span>{record.run.cancelRequested ? '正在停止…' : '停止'}</span>
                </button>
              </Tooltip>
            ) : null}
          </div>
          {replyHeader}
          {progress.length > 0 ? (
            <details className="hub-progress">
              <summary className="hub-activity-summary">
                <span>{durationLabel}</span>
                <span className="hub-activity-chevron">
                  <Icon name="down" size={12} />
                </span>
              </summary>
              <div className="hub-progress-content">{progress}</div>
            </details>
          ) : (
            <span className="hub-duration">{durationLabel}</span>
          )}
          {answer && <div className="hub-final-answer">{renderedItems.slice(answerStart)}</div>}
          <RunChanges records={changeRecords} directory={directory} />
          {!items.size && !errors.length && !waiting && (
            <span className="hub-placeholder">
              {terminalRun(record.run) ? runStatus(record.run) : '等待 Agent 输出…'}
            </span>
          )}
          {errors.map((error, index) => (
            <Alert severity="error" key={index} className="hub-run-error">
              {error}
            </Alert>
          ))}
          <div className="hub-message-footer">
            <div className={`hub-message-actions${infoAnchor ? ' is-open' : ''}`}>
              {answer && (
                <Action
                  label={copyStatus === 'copied' ? '已复制' : '复制回答'}
                  onClick={() => {
                    void copyAnswer()
                  }}
                >
                  {copyStatus === 'copied' ? <Check size={14} /> : <Copy size={14} />}
                </Action>
              )}
              <Action
                label="执行信息"
                icon="info"
                onClick={(event) => setInfoAnchor(event.currentTarget)}
              />
              {extraActions}
            </div>
            {answer && createSideChat && (
              <Tooltip
                title={sideChat ? `打开侧边对话，${sideChat.message_count} 条消息` : '创建侧边对话'}
              >
                <span className={sideChat ? 'side-chat-marker' : 'hub-message-actions'}>
                  <IconButton
                    aria-label={
                      sideChat ? `打开侧边对话，${sideChat.message_count} 条消息` : '创建侧边对话'
                    }
                    aria-pressed={sideChat ? !!sideChatSelected : undefined}
                    onClick={(event) => createSideChat(event.currentTarget)}
                  >
                    <GitFork size={15} />
                    {sideChat && <span>{sideChat.message_count}</span>}
                  </IconButton>
                </span>
              </Tooltip>
            )}
          </div>
          {copyStatus === 'error' && (
            <Alert severity="error">复制失败，请检查浏览器剪贴板权限后重试。</Alert>
          )}
          <Popover
            open={!!infoAnchor}
            anchorEl={infoAnchor}
            onClose={() => setInfoAnchor(null)}
            anchorOrigin={{ vertical: 'bottom', horizontal: 'left' }}
          >
            <section className="hub-run-reference" aria-label="执行信息">
              <h3>执行信息</h3>
              <dl>
                <dt>状态</dt>
                <dd>{runStatus(record.run)}</dd>
                <dt>用时</dt>
                <dd>{duration}</dd>
                <dt>Run</dt>
                <dd>{record.run.id}</dd>
                <dt>Attempt</dt>
                <dd>{record.run.attemptId || '待领取'}</dd>
                <dt>Session</dt>
                <dd>{record.run.sessionId}</dd>
              </dl>
            </section>
          </Popover>
        </div>
      </article>
      {waiting &&
        pendingInteractions.map((item) => (
          <InteractionForm
            key={`${record.run.attemptId}:${item.interactionId}`}
            run={record.run}
            interaction={item}
            events={record.events}
            acknowledgments={record.command_acks || []}
          />
        ))}
    </>
  )
}

export function RunInteraction({ id }: { id: string }) {
  const [record, setRecord] = useState<RunUpdate>()
  const [error, setError] = useState('')
  useEffect(() => {
    let disposed = false
    let timer: number | undefined
    const controller = new AbortController()
    async function load() {
      try {
        const next = toUpdate(
          await request<Parameters<typeof toUpdate>[0]>(`/api/runs/${id}`, {
            signal: controller.signal,
          }),
        )
        if (disposed) return
        setRecord(next)
        setError('')
        if (!terminalRun(next.run)) timer = window.setTimeout(() => void load(), 1000)
      } catch (failure) {
        if (!disposed) {
          setError(String(failure))
          timer = window.setTimeout(() => void load(), 2000)
        }
      }
    }
    void load()
    return () => {
      disposed = true
      controller.abort()
      window.clearTimeout(timer)
    }
  }, [id])
  const pendingInteractions =
    record &&
    ['RUN_STATE_WAITING_INPUT', 'RUN_STATE_WAITING_APPROVAL'].includes(record.run.state)
      ? unresolvedInteractions(record)
      : []
  return (
    <>
      {error && <Alert severity="error">{error}</Alert>}
      {record &&
        pendingInteractions.map((item) => (
          <InteractionForm
            key={`${record.run.attemptId}:${item.interactionId}`}
            run={record.run}
            interaction={item}
            events={record.events}
            acknowledgments={record.command_acks || []}
          />
        ))}
    </>
  )
}

function interactionToolCallId(interaction: Interaction): string | undefined {
  try {
    const parsed = JSON.parse(interaction.parametersJson || '{}') as {
      toolCall?: { toolCallId?: unknown }
    }
    return typeof parsed.toolCall?.toolCallId === 'string'
      ? parsed.toolCall.toolCallId
      : undefined
  } catch {
    return undefined
  }
}

function unresolvedInteractions(record: RunUpdate): Interaction[] {
  if (record.run.cancelRequested) return []
  const answered = new Set(record.command_acks?.map((ack) => ack.interactionId))
  const events = record.events
  const completedCalls = new Set<string>()
  let currentRound: Interaction[] = []
  for (const event of events) {
    if (event.tool?.complete && event.tool.callId) completedCalls.add(event.tool.callId)
    if (event.state?.state === 'running') {
      currentRound = []
    }
    if (event.interaction) currentRound.push(event.interaction)
  }
  const pending = currentRound.filter((item) => {
    const callId = interactionToolCallId(item)
    return !callId || !completedCalls.has(callId)
  })
  return (pending.length ? pending : currentRound.slice(-1)).filter(item => !answered.has(item.interactionId))
}

type QuestionOption = { label: string; description?: string }

function QuestionInput({
  title,
  options = [],
  onAnswer,
  disabled,
  secret = false,
}: {
  title: string
  options?: QuestionOption[]
  onAnswer: (answer: string) => void
  disabled: boolean
  secret?: boolean
}) {
  const [choice, setChoice] = useState(options.length ? '' : 'custom')
  const [custom, setCustom] = useState('')
  return (
    <fieldset className="hub-question" disabled={disabled}>
      <legend>{title}</legend>
      {options.length > 0 && (
        <RadioGroup
          aria-label="回答选项"
          value={choice}
          onChange={(_, value) => {
            setChoice(value)
            onAnswer(value === 'custom' ? custom : options[Number(value)].label)
          }}
        >
          {options.map((option, index) => (
            <FormControlLabel
              key={index}
              value={String(index)}
              disabled={disabled}
              control={<Radio size="small" />}
              label={
                <span className="hub-question-option">
                  <strong>{option.label}</strong>
                  {option.description && <span>{option.description}</span>}
                </span>
              }
            />
          ))}
          <FormControlLabel
            value="custom"
            disabled={disabled}
            control={<Radio size="small" />}
            label="自定义回复"
          />
        </RadioGroup>
      )}
      <TextField
        fullWidth
        size="small"
        multiline={!secret}
        type={secret ? 'password' : 'text'}
        required={choice === 'custom'}
        disabled={disabled || choice !== 'custom'}
        label={options.length ? '自定义内容' : '回复内容'}
        value={custom}
        onChange={(event) => {
          setCustom(event.target.value)
          onAnswer(event.target.value)
        }}
      />
    </fieldset>
  )
}

function InteractionForm({
  run,
  interaction,
  events,
  acknowledgments,
}: {
  run: AgentRun
  interaction: Interaction
  events: AgentEvent[]
  acknowledgments: NonNullable<RunRecord['command_acks']>
}) {
  const params = decodeJson<{
    method?: string
    title?: string
    message?: string
    reason?: string
    command?: string
    CommandLine?: string
    cwd?: string
    itemId?: string
    options?: string[]
    toolCall?: { toolCallId?: string; title?: string; rawInput?: unknown }
    questions?: {
      id: string
      question: string
      header?: string
      options?: QuestionOption[]
      isSecret?: boolean
    }[]
  }>(interaction.parametersJson)
  const permissionRequest = interaction.method === 'session/request_permission'
  const permissionOptions = permissionRequest ? (params.options as unknown as { optionId: string; name: string; kind: string }[]) ?? [] : []
  const tool = events.findLast((event) => event.tool?.callId === (params.toolCall?.toolCallId ?? params.itemId))?.tool
  const details = { ...decodeJson(tool?.inputJson || ''), ...(params.toolCall?.rawInput as Record<string, unknown> ?? {}), ...params }
  const [value, setValue] = useState('')
  const [answers, setAnswers] = useState<Record<string, string>>({})
  const [error, setError] = useState('')
  const [sending, setSending] = useState(false)
  const [submitted, setSubmitted] = useState<string>()
  const request = useRef<{ body: string; id: string } | null>(null)
  const rejected = acknowledgments.find(
    (ack) => ack.commandId === submitted && ack.state === 'COMMAND_ACK_STATE_REJECTED',
  )
  async function reply(response: unknown) {
    const body = JSON.stringify(response)
    if (request.current?.body !== body || rejected)
      request.current = { body, id: crypto.randomUUID() }
    setSending(true)
    setError('')
    try {
      await localService.reply(run, interaction.interactionId, response, request.current!.id)
      setSubmitted(request.current!.id)
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : '回复失败，请重试。')
    } finally {
      setSending(false)
    }
  }
  const uncertain = acknowledgments.some(
    (ack) => ack.commandId === submitted && ack.errorCode === 'delivery_unknown',
  )
  const disabled = sending || (!!submitted && !rejected)
  const confirm = interaction.method === 'extension_ui_request' && params.method === 'confirm'
  const questions =
    interaction.method === 'item/tool/requestUserInput' ? params.questions : undefined
  return (
    <Paper variant="outlined" className="hub-interaction" aria-label="Agent 交互请求">
      <h3>{interaction.approvalRequired ? 'Agent 请求审批' : params.title || 'Agent 等待回复'}</h3>
      {params.message && <p>{params.message}</p>}
      {interaction.approvalRequired && (
        <div className="hub-interaction-details">
          {(params.toolCall?.title ?? params.title) && <p>{params.toolCall?.title ?? params.title}</p>}
          {params.reason && <p>{params.reason}</p>}
          {(typeof details.command === 'string' || typeof details.CommandLine === 'string') && (
            <pre>{typeof details.command === 'string' ? details.command : String(details.CommandLine)}</pre>
          )}
          {params.cwd && (
            <p>
              工作目录：<code>{params.cwd}</code>
            </p>
          )}
          <details>
            <summary>请求详情</summary>
            <pre>{JSON.stringify({ method: interaction.method, ...details }, null, 2)}</pre>
          </details>
        </div>
      )}
      {(error || rejected) && (
        <Alert severity="error">{error || 'Agent 拒绝了该回复。请检查内容后重试。'}</Alert>
      )}
      {submitted && !rejected && (
        <p role="status">
          {uncertain
            ? '回复的投递结果未知，请等待状态更新或停止执行，勿重复提交。'
            : '回复已提交，等待 Agent 继续执行。'}
        </p>
      )}
      {permissionRequest ? (
        <div className="hub-interaction-actions">
          {[...permissionOptions]
            .sort((a, b) => {
              const rank = (kind: string) =>
                kind.startsWith('reject') ? 0 : kind === 'allow_always' ? 1 : 2
              return rank(a.kind) - rank(b.kind)
            })
            .map((option) => (
              <Button
                key={option.optionId}
                variant={option.kind.startsWith('allow') ? 'contained' : 'outlined'}
                disabled={disabled}
                onClick={() => void reply({ option_id: option.optionId })}
              >
                {option.name}
              </Button>
            ))}
        </div>
      ) : interaction.approvalRequired || confirm ? (
        <div className="hub-interaction-actions">
          <Button
            variant="outlined"
            disabled={disabled}
            onClick={() => {
              void reply(confirm ? { confirmed: false } : { decision: 'decline' })
            }}
          >
            {confirm ? '取消' : '拒绝'}
          </Button>
          <Button
            variant="contained"
            disabled={disabled}
            onClick={() => {
              void reply(confirm ? { confirmed: true } : { decision: 'accept' })
            }}
          >
            {confirm ? '确认' : '批准'}
          </Button>
        </div>
      ) : (
        <form
          onSubmit={(event) => {
            event.preventDefault()
            if (questions) {
              if (
                questions.some(
                  (question) =>
                    typeof answers[question.id] !== 'string' || !answers[question.id].trim(),
                )
              ) {
                setError('请为每个问题选择选项或填写自定义回复。')
                return
              }
              void reply({
                answers: Object.fromEntries(
                  questions.map((question) => [
                    question.id,
                    { answers: [answers[question.id] || ''] },
                  ]),
                ),
              })
            } else if (params.method === 'select' && !value.trim()) {
              setError('请选择一个选项或填写自定义回复。')
            } else if (interaction.method === 'extension_ui_request') {
              void reply({ value })
            } else {
              try {
                void reply(JSON.parse(value))
              } catch {
                setError('请输入有效的 JSON 对象。')
              }
            }
          }}
        >
          {questions ? (
            questions.map((question) => (
              <QuestionInput
                key={question.id}
                title={
                  question.header
                    ? `${question.header}：${question.question}`
                    : question.question || question.id
                }
                options={question.options ?? []}
                secret={question.isSecret}
                disabled={disabled}
                onAnswer={(answer) =>
                  setAnswers((previous) => ({ ...previous, [question.id]: answer }))
                }
              />
            ))
          ) : params.method === 'select' && params.options ? (
            <QuestionInput
              title="回复选项"
              options={params.options.map((label) => ({ label }))}
              disabled={disabled}
              onAnswer={setValue}
            />
          ) : (
            <TextField
              required
              fullWidth
              multiline
              size="small"
              label={interaction.method === 'extension_ui_request' ? '回复内容' : '回复 JSON'}
              value={value}
              onChange={(event) => setValue(event.target.value)}
            />
          )}
          <Button type="submit" variant="contained" disabled={disabled}>
            发送回复
          </Button>
        </form>
      )}
    </Paper>
  )
}
