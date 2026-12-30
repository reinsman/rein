import type { Agent } from '../types'
import type { ConfigOverrides, ConfigOption } from './acpConfig'
import type { AgentConfig, AgentSkills, Project, Requirement } from '../localTypes'
export type { Agent } from '../types'

export type ProjectMemory = {
  provider: 'disabled'
  sessions: { id: string; run_id: string; title: string; source_session_id?: string | null }[]
}
export type OpenVikingMemory = {
  provider: 'openviking'
  entries: { path: string; content: string | null }[]
}
export type MemorySearchHit = {
  uri: string
  path: string
  category: string | null
  text: string | null
  score?: number
  content: string | null
  editable: boolean
}
export type MemorySearchResult = { hits: MemorySearchHit[]; partial: boolean }
export type MemoryContent = { content: string; summary: boolean; editable: boolean }
export type MemoryTarget = { uri: string } | { path: string }
export type MemoryFile = { uri: string; content: string; revision: string }
export type MemoryFileChange = {
  path: string
  content: string | null
  removed: boolean
  warning: string | null
}

export type RunUsage = {
  model?: string
  input_tokens: number
  output_tokens: number
  cache_read_tokens?: number
  cache_write_tokens?: number
}
export type SessionRuntimeState = {
  instance_id: string
  session_id: string
  agent_id: string
  protocol_version: number | null
  foreground_state: string
  stop_reason: string | null
  background_state: string
  background_snapshot: unknown[] | null
  replaying: boolean
  auto_dispatch_paused: boolean
  pause_reason: string | null
  active_turn_id: string | null
  updated_at: string | null
  capabilities: { steer: boolean | null; queue: boolean; notify: boolean }
  available_actions: { steer: { enabled: boolean; reason: string }; stop_background: { enabled: boolean }; resume_dispatch: { enabled: boolean } }
  live_worker: {
    protocol_version: number | null
    active: boolean
    background_busy: boolean
    spawn_count: number
  } | null
}
export type InboxSubmission = {
  delivery_mode: 'queue' | 'steer' | 'notify'
  body: string
  config_snapshot?: Record<string, unknown>
  task_id?: string
  attempt_id?: string
}
export type InboxMessageRecord = {
  revision: number
  id: string
  session_id: string
  seq: number
  idempotency_key: string | null
  sender_kind: string
  sender_id: string
  delivery_mode: 'queue' | 'steer' | 'notify'
  body: string
  config_snapshot: Record<string, unknown>
  task_id: string | null
  attempt_id: string | null
  reply_to_message_id: string | null
  state: string
  protocol_message_id: string | null
  turn_id: string | null
  error: string | null
  created_at: string
  updated_at: string
  delivered_at: string | null
}
export type MessageDeliveryRecord = {
  id: string
  message_id: string
  session_id: string
  run_id: string | null
  attempt_id: string | null
  turn_id: string | null
  delivery_mode: string
  protocol_version: number
  protocol_message_id: string | null
  state: string
  error: string | null
  created_at: string
  acked_at: string | null
}
export type SessionInboxSnapshot = {
  session_id: string
  session_state: SessionRuntimeState
  messages: InboxMessageRecord[]
  deliveries: MessageDeliveryRecord[]
}
export type QuotaMeterRecord = {
  meterId: string
  label?: string | null
  usedPercent?: number | null
  used?: number | null
  limit?: number | null
  remaining?: number | null
  unit?: string | null
  window?: string | null
  resetsAt?: string | null
  status?: string | null
}
export type QuotaPoolRecord = {
  poolId: string
  label?: string | null
  description?: string | null
  state?: string | null
  meters: QuotaMeterRecord[]
}
export type AgentQuotaSnapshot = {
  agent_id: string
  auth_scope: string
  status: string
  pools: QuotaPoolRecord[]
  last_error: string | null
  updated_at: string | null
  stale: boolean
}
export type TurnUsageRecord = {
  turn_id: string
  session_id: string
  run_id: string | null
  attempt_id: string | null
  task_id: string | null
  model: string | null
  protocol_version: number | null
  source: string
  input_tokens: number | null
  output_tokens: number | null
  total_tokens: number | null
  thought_tokens: number | null
  cached_read_tokens: number | null
  cached_write_tokens: number | null
  cost_delta: number | null
  cost_currency: string | null
  cost_source: string | null
  recorded_at: string
}
export type UsageTotals = {
  input_tokens: number | null
  output_tokens: number | null
  total_tokens: number | null
  thought_tokens: number | null
  cached_read_tokens: number | null
  cached_write_tokens: number | null
}
export type SessionUsageSummary = {
  session_id: string
  context: { used: number | null; size: number | null; updated_at: string } | null
  session_cost: { amount: number; currency: string; source: string } | null
  totals: UsageTotals
  incomplete: boolean
  turn_count: number
  reported_turn_count: number
  cost_by_currency: Record<string, number>
  turns: TurnUsageRecord[]
}
export type TaskUsageSummary = {
  task_id: string
  totals: UsageTotals
  incomplete: boolean
  turn_count: number
  reported_turn_count: number
  cost_by_currency: Record<string, number>
  turns: TurnUsageRecord[]
}
export type AgentRun = {
  specTurn?: { initial: boolean; kind: string }
  id: string
  attemptId: string
  waitReason?: string
  lastSequence?: number
  sessionId: string
  agentId: string
  workingDirectory?: string
  canPreviewFiles?: boolean
  canFork?: boolean
  fork?: boolean
  state: string
  cancelRequested: boolean
  finishedAt?: number | null
  usage?: RunUsage
  requestedConfig?: ConfigOverrides
  effectiveConfig?: ConfigOption[]
}
export type FileChange = { path: string; kind: string; format: string; destination?: string | null; text: string; lines: { text: string; old?: number; next?: number; kind?: "add" | "delete" | "hunk" }[] }
export type AgentEvent = {
  turnStarted?: boolean
  attempt: { runId: string; attemptId: string }
  sequence: string
  state?: { state: string }
  text?: { itemId: string; text: string; complete: boolean; reasoning: boolean }
  tool?: {
    callId: string
    name: string
    inputJson: string
    outputJson: string
    fileChanges?: FileChange[]
    complete: boolean
    isError: boolean
  }
  interaction?: {
    interactionId: string
    approvalRequired: boolean
    method: string
    parametersJson: string
  }
  error?: { code: string; message: string }
  result?: { state: string; executionStopped: boolean }
}
export type RunRecord = {
  version: string
  run: AgentRun
  prompt: string
  created_at: string
  command_acks?: {
    commandId: string
    interactionId?: string
    state: string
    errorCode: string
    instruction?: string
    createdAt?: number
  }[]
}
export type RunUpdate = RunRecord & { events: AgentEvent[] }
export type ChatContext = {
  project_id: string
  project_name: string
  requirement_id: string
  requirement_title: string
  spec_id: string | null
  spec_title: string | null
}
export type HistoryPage = {
  runs: RunUpdate[]
  sessions: {
    id: string
    prompt: string
    created_at?: string
    project_session?: boolean
    agent_id?: string
    context?: ChatContext | null
  }[]
  session_id: string
  next_cursor: string
  context?: ChatContext | null
  stream_cursor: string
}
export type ChatFork = {
  id: string
  source_session_id: string
  source_run_id: string
  title: string | null
  message_count: number
}

interface LocalRun {
  spec_turn?: AgentRun['specTurn']
  run_id: string
  attempt_id: string
  session_id: string
  state: string
  working_directory?: string
  native?: boolean
  fork?: boolean
  acp_session_id?: string | null
  cancel_requested: boolean
  wait_reason?: string
  last_sequence: number
  finished_at?: number | null
  error?: string
  requested_config?: ConfigOverrides
  effective_config?: ConfigOption[]
  usage?: RunUsage
}
interface LocalRecord {
  run: LocalRun
  agent_id: string
  prompt: string
  created_at: string
  version: string
  events: { sequence: number; event: Record<string, unknown> }[]
  command_acks: RunRecord['command_acks']
  error_code?: string | null
}
const stateName = (state: string) => `RUN_STATE_${state.toUpperCase()}`
function toRun(run: LocalRun, agentId: string): AgentRun {
  return {
    id: run.run_id,
    specTurn: run.spec_turn,
    attemptId: run.attempt_id,
    lastSequence: run.last_sequence,
    waitReason: run.wait_reason,
    sessionId: run.session_id,
    agentId,
    workingDirectory: run.working_directory,
    canPreviewFiles: !!run.working_directory,
    canFork:
      run.state === 'completed' && !!run.acp_session_id && !run.fork,
    fork: run.fork,
    state: stateName(run.state),
    cancelRequested: run.cancel_requested,
    finishedAt: run.finished_at,
    usage: run.usage,
    requestedConfig:
      run.requested_config && !Array.isArray(run.requested_config)
        ? run.requested_config
        : undefined,
    effectiveConfig: run.effective_config,
  }
}
const encode = (value: unknown) =>
  value == null
    ? ''
    : btoa(
        Array.from(new TextEncoder().encode(JSON.stringify(value)), (c) =>
          String.fromCharCode(c),
        ).join(''),
      )
export function toUpdate(record: LocalRecord): RunUpdate {
  const run = toRun(record.run, record.agent_id)
  const events = record.events.map(({ sequence, event: item }) => {
    const event: AgentEvent = {
      attempt: { runId: run.id, attemptId: run.attemptId },
      sequence: String(sequence),
    }
    switch (item.type) {
      case 'turn_started':
        event.turnStarted = true
        break
      case 'text':
        event.text = {
          itemId: String(item.item_id),
          text: String(item.text),
          complete: !!item.complete,
          reasoning: !!item.reasoning,
        }
        break
      case 'tool':
        event.tool = {
          callId: String(item.call_id),
          name: typeof item.name === 'string' ? item.name : '',
          inputJson: encode(item.input),
          outputJson: encode(item.output),
          fileChanges: item.file_changes as FileChange[] | undefined,
          complete: !!item.complete,
          isError: !!item.is_error,
        }
        break
      case 'interaction':
        event.interaction = {
          interactionId: String(item.interaction_id),
          method: String(item.method),
          approvalRequired: !!item.approval_required,
          parametersJson: encode(item.parameters),
        }
        break
      case 'state':
        event.state = { state: String(item.state) }
        break
      case 'error':
        event.error = { code: String(item.code), message: String(item.message) }
        break
    }
    return event
  })
  if (record.run.error && !events.some((e) => e.error?.message === record.run.error))
    events.push({
      attempt: { runId: run.id, attemptId: run.attemptId },
      sequence: '0',
      error: { code: record.error_code ?? 'execution', message: record.run.error },
    })
  return { ...record, run, events }
}
const PERMISSION_LABELS: Record<string, string> = {
  workspace_write: '请求审批',
  approve_for_me: '自动审批',
  full_access: '允许全部',
  read_only: '仅只读',
}

export function formatConfigOptions(
  options: ConfigOption[] | undefined,
  includeMode: boolean,
  fallbackPermission?: string | null,
) {
  const list = options ?? []
  const categories = includeMode ? ['model', 'thought_level', 'mode'] : ['model', 'thought_level']
  const modeLabel = (val: string) => {
    const low = val.toLowerCase()
    if (['agent-full-access', 'full-access', 'bypasspermissions', 'auto'].includes(low))
      return '允许全部'
    if (['agent', 'accept-edits'].includes(low)) return '自动审批'
    if (['workspace-write', 'default'].includes(low)) return '请求审批'
    if (['read-only', 'readonly', 'plan'].includes(low)) return '仅只读'
    return val
  }
  const hasMode = list.some(
    (option) =>
      option.category === 'mode' && option.currentValue !== undefined && option.currentValue !== '',
  )
  const parts = categories
    .map((category) => {
      const val = list.find((option) => option.category === category)?.currentValue
      if (val === undefined || val === '') return ''
      const str = String(val)
      return category === 'mode' ? modeLabel(str) : str
    })
    .filter(Boolean)
  if (includeMode && !hasMode && parts.length > 0 && fallbackPermission) {
    const label = PERMISSION_LABELS[fallbackPermission]
    if (label) parts.push(label)
  }
  return parts.join(' · ')
}

export function runModelSummary(run: AgentRun) {
  return formatConfigOptions(run.effectiveConfig, false)
}

export function runConfigSummary(run: AgentRun, agent?: Agent) {
  const fallbackPerm = run.requestedConfig?.permissions ?? agent?.permissions ?? 'full_access'
  return formatConfigOptions(run.effectiveConfig, true, fallbackPerm)
}

export function runModelId(run: AgentRun) {
  const value = run.effectiveConfig?.find((option) => option.category === 'model')?.currentValue
  return value !== undefined && value !== '' ? String(value) : undefined
}

const cachedRuns = new Map<string, Promise<RunUpdate>>()

export function fetchRunCached(runId: string, signal?: AbortSignal): Promise<RunUpdate> {
  let pending = cachedRuns.get(runId)
  if (!pending) {
    pending = request<LocalRecord>(`/api/runs/${encodeURIComponent(runId)}`, { signal }).then(
      (raw) => {
        const update = toUpdate(raw)
        if (!terminalRun(update.run) || !update.run.effectiveConfig?.length) {
          cachedRuns.delete(runId)
        }
        return update
      },
      (err) => {
        cachedRuns.delete(runId)
        throw err
      },
    )
    cachedRuns.set(runId, pending)
  }
  return pending
}

export class HttpError extends Error {
  readonly status: number
  constructor(message: string, status: number) {
    super(message)
    this.status = status
  }
}

export async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const response = await fetch(path, {
    ...init,
    signal: init?.signal ?? AbortSignal.timeout(30000),
    headers: { ...(init?.body ? { 'Content-Type': 'application/json' } : {}), ...init?.headers },
  })
  const body = await response.json().catch(() => ({ error: 'reind 返回了无效响应。' }))
  if (!response.ok) throw new HttpError(body.error || `请求失败 (${response.status})`, response.status)
  return body as T
}
export function toAgent(a: AgentConfig): Agent {
  return {
    ...a,
    role: '',
    color: '#0866ff',
    hubManaged: true,
    id: a.name,
    online: a.enabled,
    disabled: !a.enabled,
    cli: a.provider || a.command,
  }
}
export const localService = {
  memory: (name: string, signal: AbortSignal) =>
    request<ProjectMemory | OpenVikingMemory>(`/api/agents/${encodeURIComponent(name)}/memory`, {
      signal,
    }),
  searchMemory: (name: string, query: string, signal: AbortSignal) =>
    request<MemorySearchResult>(`/api/agents/${encodeURIComponent(name)}/memory/search`, {
      method: 'POST',
      body: JSON.stringify({ query }),
      signal,
    }),
  readMemory: (name: string, target: MemoryTarget, signal: AbortSignal) =>
    request<MemoryContent>(`/api/agents/${encodeURIComponent(name)}/memory/read`, {
      method: 'POST',
      body: JSON.stringify(target),
      signal,
    }),
  readMemoryFile: (name: string, target: MemoryTarget, signal: AbortSignal) =>
    request<MemoryFile>(
      `/api/agents/${encodeURIComponent(name)}/memory/file?${new URLSearchParams(target)}`,
      { cache: 'no-store', signal },
    ),
  submitMemory: (name: string, draft: MemoryFile) =>
    request<MemoryFileChange>(`/api/agents/${encodeURIComponent(name)}/memory/file`, {
      method: 'PUT',
      body: JSON.stringify(draft),
      signal: AbortSignal.timeout(120000),
    }),
  deleteMemory: (name: string, target: MemoryTarget) =>
    request<MemoryFileChange>(`/api/agents/${encodeURIComponent(name)}/memory/file`, {
      method: 'DELETE',
      body: JSON.stringify(target),
      signal: AbortSignal.timeout(120000),
    }),
  skills: (name: string) => request<AgentSkills>(`/api/agents/${encodeURIComponent(name)}/skills`),
  installReinSpec: (name: string) =>
    request<AgentSkills>(`/api/agents/${encodeURIComponent(name)}/skills`, {
      method: 'POST',
      body: JSON.stringify({ confirmed: true }),
    }),
  async agents(): Promise<Agent[]> {
    const { agents } = await request<{ agents: AgentConfig[] }>('/api/agents')
    return agents.map(toAgent)
  },
  async history(
    agent: string,
    session: string,
    before: string,
    signal: AbortSignal,
    path = `/api/agents/${encodeURIComponent(agent)}/history`,
  ): Promise<HistoryPage> {
    const query = new URLSearchParams({ session_id: session, before })
    const page = await request<Omit<HistoryPage, 'runs'> & { runs: LocalRecord[] }>(
      `${path}?${query}`,
      { signal },
    )
    return { ...page, runs: page.runs.map(toUpdate) }
  },
  stream(agent: string, _cursor: string) {
    return new EventSource(`/api/agents/${encodeURIComponent(agent)}/events`)
  },
  deleteSession(
    agent: string,
    session: string,
    current: string,
    deleteRemote: boolean,
    path = `/api/agents/${encodeURIComponent(agent)}/sessions`,
  ) {
    return request(`${path}/${encodeURIComponent(session)}`, {
      method: 'DELETE',
      body: JSON.stringify({ current_session_id: current, delete_remote: deleteRemote }),
      signal: AbortSignal.timeout(120000),
    })
  },
  chatForks: (session: string, signal?: AbortSignal) =>
    request<ChatFork[]>(`/api/sessions/${encodeURIComponent(session)}/forks`, { signal }),
  async submitFork(agent: string, source: string, prompt: string, request_id: string, session_config?: ConfigOverrides) {
    const { fork, run } = await request<{ fork: ChatFork; run: LocalRun }>(
      `/api/runs/${encodeURIComponent(source)}/fork`,
      { method: 'POST', body: JSON.stringify({ prompt, request_id, session_config }) },
    )
    return { fork, run: toRun(run, agent) }
  },
  async forkContext(source: string, before: number | null, signal: AbortSignal) {
    const page = await request<{ runs: LocalRecord[]; next: number | null }>(
      `/api/runs/${encodeURIComponent(source)}/fork-context${before === null ? '' : `?before=${before}`}`,
      { signal },
    )
    return { runs: page.runs.map(toUpdate), next: page.next }
  },
  deleteFork: (id: string) =>
    request(`/api/chat-forks/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  async runSnapshot(id: string, signal: AbortSignal) {
    return toUpdate(await request<LocalRecord>(`/api/runs/${encodeURIComponent(id)}`, { signal }))
  },
  async create(agent_id: string, session_id: string, prompt: string, request_id: string, session_config?: ConfigOverrides, config?: ConfigOverrides) {
    const { run } = await request<{ run: LocalRun }>('/api/runs', {
      method: 'POST',
      body: JSON.stringify({ agent_id, session_id, prompt, request_id, session_config, config }),
    })
    return { run: toRun(run, agent_id) }
  },
  cancel(run: AgentRun, command_id: string) {
    return request(`/api/runs/${run.id}/cancel`, {
      method: 'POST',
      body: JSON.stringify({ attempt_id: run.attemptId, command_id }),
    })
  },
  reply(run: AgentRun, interaction_id: string, response: unknown, command_id: string) {
    return request(`/api/runs/${run.id}/reply`, {
      method: 'POST',
      body: JSON.stringify({ attempt_id: run.attemptId, command_id, interaction_id, response }),
    })
  },
  sessionState(sessionId: string, signal?: AbortSignal) {
    return request<SessionRuntimeState>(
      `/api/sessions/${encodeURIComponent(sessionId)}/state`,
      { signal },
    )
  },
  sessionInbox(sessionId: string, signal?: AbortSignal) {
    return request<SessionInboxSnapshot>(
      `/api/sessions/${encodeURIComponent(sessionId)}/inbox`,
      { signal },
    )
  },
  inboxIntent(sessionId: string, id: string, signal?: AbortSignal) {
    return request<{ message: InboxMessageRecord | null }>(
      `/api/sessions/${encodeURIComponent(sessionId)}/inbox/intent/${encodeURIComponent(id)}`,
      { signal },
    )
  },
  discardInboxIntent(sessionId: string, id: string) {
    return request<{ message: InboxMessageRecord | null }>(
      `/api/sessions/${encodeURIComponent(sessionId)}/inbox/intent/${encodeURIComponent(id)}`,
      { method: 'DELETE' },
    )
  },
  sendInbox(sessionId: string, payload: InboxSubmission & { idempotency_key: string }) {
    return request<{ message: InboxMessageRecord; created: boolean }>(
      `/api/sessions/${encodeURIComponent(sessionId)}/inbox`,
      { method: 'POST', body: JSON.stringify(payload) },
    )
  },
  editInbox(sessionId: string, messageId: string, revision: number, body: string) {
    return request<{ message: InboxMessageRecord }>(
      `/api/sessions/${encodeURIComponent(sessionId)}/inbox/${encodeURIComponent(messageId)}`,
      { method: 'PATCH', body: JSON.stringify({ body, revision }) },
    )
  },
  withdrawInbox(sessionId: string, messageId: string, revision: number) {
    return request<{ message: InboxMessageRecord }>(
      `/api/sessions/${encodeURIComponent(sessionId)}/inbox/${encodeURIComponent(messageId)}?revision=${revision}`,
      { method: 'DELETE' },
    )
  },
  resolveInbox(sessionId: string, messageId: string, action: 'confirmed' | 'discard') {
    return request<{ message: InboxMessageRecord }>(
      `/api/sessions/${encodeURIComponent(sessionId)}/inbox/${encodeURIComponent(messageId)}/resolve`,
      { method: 'POST', body: JSON.stringify({ action }) },
    )
  },
  readInbox(sessionId: string, messageId: string) {
    return request<{ message: InboxMessageRecord }>(
      `/api/sessions/${encodeURIComponent(sessionId)}/inbox/${encodeURIComponent(messageId)}/read`,
      { method: 'POST' },
    )
  },
  resumeInbox(sessionId: string) {
    return request<SessionRuntimeState>(
      `/api/sessions/${encodeURIComponent(sessionId)}/inbox/resume`,
      { method: 'POST' },
    )
  },
  stopSession(sessionId: string) {
    return request<{
      session_id: string
      stopped_run_id: string | null
      auto_dispatch_paused: boolean
      preserved_queued: number
      session_state: SessionRuntimeState
    }>(`/api/sessions/${encodeURIComponent(sessionId)}/stop`, { method: 'POST' })
  },
  agentQuota(name: string, signal?: AbortSignal) {
    return request<AgentQuotaSnapshot>(`/api/agents/${encodeURIComponent(name)}/quota`, { signal })
  },
  refreshAgentQuota(name: string) {
    return request<AgentQuotaSnapshot>(`/api/agents/${encodeURIComponent(name)}/quota/refresh`, {
      method: 'POST',
    })
  },
  sessionUsage(sessionId: string, signal?: AbortSignal) {
    return request<SessionUsageSummary>(
      `/api/sessions/${encodeURIComponent(sessionId)}/usage`,
      { signal },
    )
  },
  taskUsage(taskId: string, signal?: AbortSignal) {
    return request<TaskUsageSummary>(`/api/tasks/${encodeURIComponent(taskId)}/usage`, { signal })
  },
  async projects() {
    return request<{ projects: Project[]; managed_workspace_root?: string }>('/api/projects')
  },
  createRequirement: (project_id: string, title: string, description: string) =>
    request<{ project_id: string; requirement: Requirement }>('/api/requirements', {
      method: 'POST',
      body: JSON.stringify({ project_id, title, description }),
    }),
  updateRequirement: (id: string, changes: Partial<Pick<Requirement, 'title' | 'description'>>) =>
    request<{ project_id: string; requirement: Requirement }>(
      `/api/requirements/${encodeURIComponent(id)}`,
      {
        method: 'PATCH',
        body: JSON.stringify(changes),
      },
    ),
  async saveProject(project: Project, previous: Project | null) {
    return (
      await request<{ project: Project }>('/api/projects', {
        method: 'POST',
        body: JSON.stringify({
          project: { ...project, requirements: undefined },
          previous: previous && { ...previous, requirements: undefined },
        }),
      })
    ).project
  },
  deleteProject: (id: string) =>
    request<{ deleted: string }>(`/api/projects/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    }),
  deleteRequirement: (id: string) =>
    request<{ deleted: string }>(`/api/requirements/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    }),
  deleteSpec: (id: string) =>
    request<{ deleted: string }>(`/api/specs/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    }),
  setAgentAvailability: (name: string, enabled: boolean) =>
    request<{ agent: AgentConfig }>(`/api/agents/${encodeURIComponent(name)}/availability`, {
      method: 'POST',
      body: JSON.stringify({ enabled }),
    }),
  removeAgent: (name: string) =>
    request<{ removed: string }>(`/api/agents/${encodeURIComponent(name)}`, {
      method: 'DELETE',
    }),
  maintenanceInfo: () =>
    request<{ data_dir: string; db_size_bytes: number; log_size_bytes: number }>(
      '/api/maintenance/info',
    ),
  pruneHistory: (days: number) =>
    request<{ days: number; deleted_runs: number; deleted_events: number; deleted_audit: number }>(
      '/api/maintenance/prune',
      {
        method: 'POST',
        body: JSON.stringify({ days }),
      },
    ),
}
export function decodeJson<T = Record<string, unknown>>(value: string): T {
  if (!value) return {} as T
  return JSON.parse(
    new TextDecoder().decode(Uint8Array.from(atob(value), (c) => c.charCodeAt(0))),
  ) as T
}
export const terminalRun = (run: AgentRun) =>
  ['RUN_STATE_COMPLETED', 'RUN_STATE_FAILED', 'RUN_STATE_CANCELLED'].includes(run.state)
export function runStatus(run: AgentRun) {
  if (run.state === 'RUN_STATE_QUEUED') {
    if (run.waitReason === 'DIRECTORY_BUSY') return '等待目录释放'
    if (run.waitReason === 'CAPACITY_REACHED') return '等待执行容量'
  }
  return runStateLabel[run.state] || run.state
}

export const runStateLabel: Record<string, string> = {
  RUN_STATE_QUEUED: '排队中',
  RUN_STATE_DISPATCHED: '准备执行',
  RUN_STATE_RUNNING: '执行中',
  RUN_STATE_WAITING_INPUT: '等待回复',
  RUN_STATE_WAITING_APPROVAL: '等待审批',
  RUN_STATE_COMPLETED: '已完成',
  RUN_STATE_FAILED: '执行失败',
  RUN_STATE_CANCELLED: '已取消',
}
