import type { ConfigOverrides } from './acpConfig'
import { request, toUpdate } from './localService'
import type { ChatContext, RunUpdate } from './localService'

export type QueueRole = 'coding' | 'review'
export type SpecKind = 'feature' | 'bugfix'
export interface WorkflowSettings {
  main_agent: string | null
  coding_agents: string[]
  review_agents: string[]
  automatic: boolean
  max_repair_rounds?: number
  max_discussion_members?: number
}
export interface PlanCriterion {
  id: string
  text: string
}
export interface PlanTask {
  id: string
  title: string
  description: string
  acceptance_ids: string[]
}
export interface Spec {
  id: string
  project_id: string
  requirement_id: string
  title: string
  description: string
  kind: SpecKind
  directory: string
  phase:
    | 'requirements'
    | 'design'
    | 'tasks'
    | 'building'
    | 'ready_verification'
    | 'verifying'
    | 'repairing'
    | 'ready_complete'
    | 'complete'
  paused: boolean
  round: number
  session_id: string
  document_run_id?: string | null
  pending_plan_changes?: boolean
  ready_for_next_phase?: boolean
  agent_id: string | null
  plan: { criteria: PlanCriterion[]; tasks: PlanTask[] }
  error: string | null
}
export interface Handoff {
  kind: string
  file: string
  agent_id: string
  run_id: string | null
}
export interface QueueTask {
  id: string
  requirement_id: string
  spec_id: string | null
  title: string
  description: string
  role: QueueRole
  status: 'todo' | 'running' | 'done'
  superseded?: boolean
  plan_id: string | null
  criterion_id: string | null
  round: number
  paused: boolean
  manual: boolean
  agent_id: string | null
  preferred_agent?: string | null
  config?: ConfigOverrides
  request_id: string | null
  run_id: string | null
  last_run_id?: string | null
  execution_state?: string | null
  attempt: number
  error: string | null
  result: {
    outcome: 'passed' | 'failed'
    summary: string
    evidence: string
    responsible_task_id: string | null
  } | null
  handoffs: Handoff[]
  directory: string
  started_at?: number | null
  completed_at?: number | null
  duration_ms?: number | null
}
export type SpecNode = Pick<
  Spec,
  | 'id'
  | 'requirement_id'
  | 'project_id'
  | 'title'
  | 'phase'
  | 'round'
  | 'paused'
  | 'document_run_id'
  | 'error'
> & { ready_for_next_phase: boolean; pending_plan_changes: boolean; revision: string }
export type TaskNode = Pick<
  QueueTask,
  | 'id'
  | 'requirement_id'
  | 'spec_id'
  | 'status'
  | 'paused'
  | 'round'
  | 'attempt'
  | 'error'
  | 'execution_state'
  | 'run_id'
  | 'request_id'
> & {
  revision: string
  result: Pick<NonNullable<QueueTask['result']>, 'outcome' | 'summary'> | null
}
export function taskExecution(
  queue: Pick<
    QueueTask,
    'status' | 'run_id' | 'request_id' | 'paused' | 'error' | 'execution_state'
  >,
) {
  if (
    queue.status === 'running' &&
    !['completed', 'failed', 'cancelled'].includes(queue.execution_state ?? '') &&
    (queue.run_id || queue.request_id || (!queue.paused && !queue.error))
  ) {
    return ['waiting_input', 'waiting_approval'].includes(queue.execution_state ?? '')
      ? 'waiting'
      : 'executing'
  }
  return queue.status === 'done' ? 'completed' : 'queued'
}

export interface WorkflowState {
  spec_index?: SpecNode[]
  task_index?: TaskNode[]
  message_revisions?: Record<string, string>
  waiting_messages?: Record<string, string>
  mention_requirements?: Record<string, string>
  task_mentions?: { key: string; requirement_id: string; spec_id?: string; names: string[] }[]

  chat_mentions?: Record<string, { run_id: string; item_id: string; names: string[] }[]>
  read_chat_mentions?: string[]
  execution_runs?: Record<string, { id: string; state: string; interaction_id?: string | null }[]>
  settings: WorkflowSettings
  specs: Spec[]
  tasks: QueueTask[]
  conversations: Conversation[]
  messages?: TaskMessage[]
}
export interface SpecPlanChange {
  token: string
  documents: string[]
  tasks: {
    id: string
    title: string
    kind: 'added' | 'updated' | 'removed'
    status: QueueTask['status'] | null
    followup: boolean
    before: PlanTask | null
    after: PlanTask | null
  }[]
  running: string[]
  order_changed: boolean
  criteria: { id: string; before: string | null; after: string | null }[]
}
export interface TaskMessage {
  id: string
  requirement_id: string
  spec_id: string | null
  task_id: string
  run_id?: string | null
  agent_id: string
  kind: string
  content: string
  handoff?: string | null
  created_at: number
  update_error: string | null
}

export function taskMessagePreview(message: TaskMessage, workflow?: WorkflowState) {
  const task =
    message.kind === 'completed' && message.handoff
      ? workflow?.tasks.find((task) => task.id === message.task_id)
      : undefined
  const file = task?.handoffs.find(
    (handoff) =>
      handoff.file === message.handoff &&
      (!message.run_id || !handoff.run_id || handoff.run_id === message.run_id),
  )?.file
  if (!task || !file) return { content: message.content }
  const summary = Array.from(message.content.split('\n', 1)[0])
  const content = summary.length > 180 ? summary.slice(0, 180).join('') + '…' : summary.join('')
  return {
    content,
    preview: { task, file, report: content !== message.content ? message.content : undefined },
  }
}
export interface Conversation {
  id: string
  requirement_id: string
  agent_id: string
  session_id: string
}
export const planningConfirmations: Record<string, string> = {
  approve_requirements: '确认需求，继续设计',
  approve_design: '确认设计，拆分任务',
  build: '确认任务，开始构建',
}
export type GroupPart =
  | { type: 'all' }
  | { type: 'text'; text: string }
  | { type: 'mention'; agent_id: string; label?: string }
  | { type: 'reference'; kind: 'task' | 'spec'; id: string; label: string }
export type GroupTarget =
  { type: 'coordinator' } | { type: 'discussion' } | { type: 'agent'; agent_id: string }
export type GroupTaskTarget = {
  task_id: string
  run_id: string
  session_id: string
  agent_id: string
  title: string
  status: QueueTask['status']
}
export type GroupConversation = { id: string; author: string; snippet: string; agent_id?: string }

export type GroupMessage = {
  id: string
  sequence: number
  kind: 'user' | 'assistant' | 'system' | 'notice'
  agent_id?: string
  content: string
  parts?: GroupPart[]
  created_at: number
  record?: RunUpdate
  recipients?: string[]
  route?: GroupRoute | null
  reply_to?: string | null
  quote_text?: string | null
  quote_author?: string | null
  target_agent_id?: string | null
  target_task_id?: string | null
  target_session_id?: string | null
  coordinator?: boolean
}

export type GroupExecution = {
  id: string
  agent_id: string
  record?: RunUpdate
  target_task_id?: string | null
  target_session_id?: string | null
}

export type GroupRoute = {
  message_id: string
  status: string
  fallback?: boolean
  recipients?: string[]
  action?: { kind: string; title?: string; agent_id?: string; task_id?: string } | null
}
export type GroupDiscussion = {
  id: string
  state: string
  members: string[]
  turns: number
  budget: number
}
type GroupPage = {
  context: ChatContext
  messages: GroupMessage[]
  executions: GroupExecution[]
  next_cursor: number | null
  main_agent?: string | null
  task_targets?: GroupTaskTarget[]
  routes?: GroupRoute[]
  discussion?: GroupDiscussion | null
  decision_enabled?: boolean
}

export const workflowService = {
  async groupHistory(id: string, query: { before?: number; after?: number }, signal?: AbortSignal) {
    type RawRecord = Parameters<typeof toUpdate>[0]
    type Raw<T> = Omit<T, 'record'> & { record?: RawRecord | null }
    const params = new URLSearchParams()
    if (query.before !== undefined) params.set('before', String(query.before))
    if (query.after !== undefined) params.set('after', String(query.after))
    const page = await request<
      Omit<GroupPage, 'messages' | 'executions'> & {
        messages: Raw<GroupMessage>[]
        executions: Raw<GroupExecution>[]
      }
    >(`/api/requirements/${encodeURIComponent(id)}/chat?${params}`, { signal })
    return {
      ...page,
      messages: page.messages.map(({ record, ...item }) => ({
        ...item,
        record: record ? toUpdate(record) : undefined,
      })),
      executions: page.executions.map(({ record, ...item }) => ({
        ...item,
        record: record ? toUpdate(record) : undefined,
      })),
    }
  },
  postGroupMessage: (
    id: string,
    parts: GroupPart[],
    request_id: string,
    config?: ConfigOverrides,
    target?: GroupTarget,
    reply_to_message_id?: string,
  ) =>
    request<{ message_id: string }>(`/api/requirements/${encodeURIComponent(id)}/chat`, {
      method: 'POST',
      body: JSON.stringify({
        parts,
        request_id,
        config,
        target,
        reply_to_message_id,
        routing: target ? undefined : 'auto',
      }),
    }),
  controlGroupRoute: (id: string, message: string, command: string) =>
    request(
      `/api/requirements/${encodeURIComponent(id)}/chat/routes/${encodeURIComponent(message)}`,
      { method: 'POST', body: JSON.stringify({ command }) },
    ),
  controlGroupDiscussion: (id: string, discussion: string, command: string) =>
    request(
      `/api/requirements/${encodeURIComponent(id)}/chat/discussions/${encodeURIComponent(discussion)}`,
      { method: 'POST', body: JSON.stringify({ command }) },
    ),
  specs: (query: string) => request<{ specs: Spec[] }>(`/api/specs?${query}`),
  tasks: (query: string) =>
    request<Pick<WorkflowState, 'tasks' | 'messages' | 'conversations'>>(`/api/tasks?${query}`),
  task: (id: string, signal?: AbortSignal) =>
    request<{ task: QueueTask }>(`/api/tasks/${encodeURIComponent(id)}`, { signal }),
  readChatMentions: (id: string, keys: string[]) =>
    request<{ keys: string[] }>(`/api/requirements/${encodeURIComponent(id)}/chat/mentions/read`, {
      method: 'POST',
      body: JSON.stringify(keys),
    }),
  roles: () => request<{ settings: WorkflowSettings }>('/api/agents/roles'),
  settings: (settings: WorkflowSettings) =>
    request<{ settings: WorkflowSettings }>('/api/agents/roles', {
      method: 'POST',
      body: JSON.stringify(settings),
    }),
  createSpec: (requirement_id: string, title: string, description: string, kind: SpecKind) =>
    request<{ spec: Spec }>('/api/specs', {
      method: 'POST',
      body: JSON.stringify({ requirement_id, title, description, kind, start: true }),
    }),
  updateSpec: (id: string, title: string, description?: string) =>
    request<{ spec: Spec }>(`/api/specs/${encodeURIComponent(id)}`, {
      method: 'PATCH',
      body: JSON.stringify(description === undefined ? { title } : { title, description }),
    }),
  beginSpec: (id: string) => request(`/api/specs/${id}/start`, { method: 'POST' }),
  specAction: (id: string, action: string) =>
    request<{ ok: boolean }>(`/api/specs/${id}/action`, {
      method: 'POST',
      body: JSON.stringify({ action }),
    }),
  plan: (id: string, signal?: AbortSignal) =>
    request<Spec['plan']>(`/api/specs/${id}/plan`, { signal }),
  planChanges: (id: string) => request<SpecPlanChange | null>(`/api/specs/${id}/plan-changes`),
  applyPlanChanges: (id: string, token: string, stop_running: boolean) =>
    request<{ ok: boolean }>(`/api/specs/${id}/plan-changes`, {
      method: 'POST',
      body: JSON.stringify({ token, stop_running }),
    }),
  submitTask: (id: string, plan_id: string) =>
    request(`/api/specs/${id}/tasks`, { method: 'POST', body: JSON.stringify({ plan_id }) }),
  retryTaskUpdate: (id: string) => request(`/api/task-messages/${id}/retry`, { method: 'POST' }),
  file: (id: string, name: string, signal?: AbortSignal) =>
    request<{ content: string; confirmed: boolean }>(
      `/api/artifacts/${id}/${encodeURIComponent(name)}`,
      { signal },
    ),
  saveFile: (id: string, name: string, content: string, previous?: string) =>
    request(`/api/artifacts/${id}/${encodeURIComponent(name)}`, {
      method: 'POST',
      body: JSON.stringify({ content, previous }),
    }),
  createTask: (
    requirement_id: string,
    title: string,
    description = '',
    role: QueueRole = 'coding',
    agent?: string,
  ) =>
    request<{ task: QueueTask }>('/api/tasks', {
      method: 'POST',
      body: JSON.stringify({ requirement_id, title, description, role, agent }),
    }),
  deleteTask: (id: string) => request<{ ok: boolean }>(`/api/tasks/${id}`, { method: 'DELETE' }),
  configureTask: (id: string, agent: string | null, config: ConfigOverrides) =>
    request(`/api/tasks/${id}/config`, { method: 'PUT', body: JSON.stringify({ agent, config }) }),
  taskAction: (
    id: string,
    action: string,
    patch: { description?: string; agent_id?: string } = {},
  ) =>
    request<{ ok: boolean }>(`/api/tasks/${id}/action`, {
      method: 'POST',
      body: JSON.stringify({ action, ...patch }),
    }),
  async chat(
    id: string,
    prompt: string,
    request_id: string,
    options?: {
      edited_document?: string
      next_document?: 'modify' | 'keep'
      session_config?: ConfigOverrides
      config?: ConfigOverrides
    },
    session_id?: string,
    revision?: string,
  ) {
    const response = await request<{ run: Parameters<typeof toUpdate>[0]['run'] }>(
      `/api/specs/${id}/chat`,
      { method: 'POST', body: JSON.stringify({ prompt, request_id, options, session_id, revision }) },
    )
    return {
      run: toUpdate({
        run: response.run,
        agent_id: '',
        version: '0',
        prompt,
        created_at: '',
        events: [],
        command_acks: [],
      }).run,
    } as Pick<RunUpdate, 'run'>
  },
}
export const phaseLabels: Record<Spec['phase'], string> = {
  requirements: '需求',
  design: '设计',
  tasks: '任务',
  building: '构建中',
  ready_verification: '可提交验证',
  verifying: '验证中',
  repairing: '返修中',
  ready_complete: '验收可完成',
  complete: '已完成',
}
