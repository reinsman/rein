import type {
  Agent,
  AgentConfiguration,
  AppData,
  ChatScope,
  Project,
  Requirement,
  Task,
  TaskStatus,
} from '../types'
import type {
  AgentConfig,
  AgentMemoryConfig,
  Project as StoredProject,
  Task as StoredTask,
} from '../localTypes'
import { localService, request, toAgent } from './localService'
import { sseHub } from './sseHub'
import { workflowService, taskExecution, type QueueRole, type WorkflowState } from './workflow'

let data: AppData = {
  projects: [],
  requirements: [],
  agents: [],
  tasks: [],
  messages: [],
  sessions: [],
  agentLoading: true,
}
let projects: StoredProject[] = []
let managedWorkspaceRoot = ''
let refresh: Promise<void> | undefined
let projectRefresh: Promise<void> | undefined
let unsubscribeEvents: (() => void) | undefined
const subscribers = new Set<(data: AppData) => void>()
const clone = () => structuredClone(data)
function publish() {
  for (const subscriber of subscribers) subscriber(clone())
}
function subscribeEvents() {
  const cleanups: (() => void)[] = []
  cleanups.push(
    sseHub.subscribeGlobal('agents', (raw) => {
      const update = JSON.parse(raw) as { agents?: AgentConfig[]; error?: string }
      data.agentError = update.error
      data.agents = update.agents
        ? update.agents.map(toAgent)
        : data.agents.map((agent) => ({ ...agent, online: false }))
      data.agentLoading = false
      applyProjects(projects)
      publish()
    }),
  )
  cleanups.push(
    sseHub.subscribeGlobal('projects', (raw) => {
      const update = JSON.parse(raw) as {
        projects?: StoredProject[]
        managed_workspace_root?: string
        error?: string
      }
      data.projectError = update.error
      if (update.managed_workspace_root) managedWorkspaceRoot = update.managed_workspace_root
      if (update.projects) applyProjects(update.projects)
      publish()
    }),
  )
  for (const name of ['roles', 'spec-index', 'task-index', 'chat-mentions'] as const) {
    cleanups.push(
      sseHub.subscribeGlobal(name, (raw) => {
        const update = JSON.parse(raw) as Partial<WorkflowState> & { error?: string }
        if (update.error) {
          reportError(name, update.error)
          publish()
          return
        }
        reportError(name)
        const kind = name === 'spec-index' ? 'specs' : name === 'task-index' ? 'tasks' : undefined
        const previous = kind && resourceVersion(kind)
        Object.assign(state, update)
        data.workflow = state
        if (kind && query && previous !== resourceVersion(kind)) void loadResource(kind)
        if (name === 'roles') {
          reportError('connection')
          applyProjects(projects)
        }
        publish()
      }),
    )
  }
  cleanups.push(
    sseHub.subscribeConnection({
      onError: () => {
        data.agentError = '实时连接已断开，正在重连…'
        reportError('connection', data.agentError)
        data.agentLoading = false
        data.agents = data.agents.map((agent) => ({ ...agent, online: false }))
        applyProjects(projects)
        publish()
      },
    }),
  )
  unsubscribeEvents = () => {
    for (const cleanup of cleanups) cleanup()
  }
}
function applyProjects(values: StoredProject[]) {
  projects = values
  data.projects = values.map((p) => ({
    id: p.id,
    name: p.name,
    description: p.description,
    custom_instructions: p.custom_instructions,
    directories: p.directories ?? [],
    preferred_directory: p.preferred_directory ?? p.directories?.[0] ?? null,
    requirementIds: p.requirements.map((r) => r.id),
  }))
  data.requirements = values.flatMap((p) =>
    p.requirements.map((r) => ({
      id: r.id,
      projectId: p.id,
      title: r.title,
      description: r.description,
    })),
  )
  data.tasks = []
  for (const queue of data.workflow?.tasks ?? []) {
    const roleAgents =
      (queue.role === 'coding'
        ? data.workflow?.settings.coding_agents
        : data.workflow?.settings.review_agents) ?? []
    const waiting =
      roleAgents.length === 0
        ? `未配置 ${queue.role === 'coding' ? 'Coding' : 'Review'} Agent`
        : !roleAgents.some((id) => data.agents.some((agent) => agent.id === id && agent.online))
          ? '等待对应 Agent 上线'
          : !data.workflow?.settings.automatic && !queue.manual
            ? '等待手动开始'
            : '待领取'
    data.tasks.push({
      id: queue.id,
      title: queue.title,
      status: queue.status,
      description: queue.description,
      agent_id: queue.agent_id ?? '',
      agentId: queue.agent_id ?? '',
      requirementId: queue.requirement_id,
      dependsOn: [],
      displayId: `T-${queue.id.slice(0, 6)}`,
      execution: taskExecution(queue),
      statusText: queue.error
        ? '执行需处理'
        : queue.paused || ['failed', 'cancelled'].includes(queue.execution_state ?? '')
          ? '已暂停'
          : queue.status === 'running'
            ? queue.execution_state === 'waiting_approval'
              ? '等待审批'
              : queue.execution_state === 'waiting_input'
                ? '等待输入'
                : '执行中'
            : queue.status === 'done'
              ? queue.result?.outcome === 'failed'
                ? '验收未通过'
                : '已完成'
              : waiting,
      queue,
    })
  }
}
// The sidebar consumes summaries. Only the open scope owns detailed records.
const state: WorkflowState = {
  settings: { main_agent: null, coding_agents: [], review_agents: [], automatic: false },
  specs: [],
  tasks: [],
  conversations: [],
}
let query = ''
let requirementId: string | undefined
type Resource = 'specs' | 'tasks'
const sequence = { specs: 0, tasks: 0 }
const pending: Partial<Record<Resource, Promise<void>>> = {}
const errors = new Map<string, string>()
function reportError(source: string, message?: string) {
  if (message) errors.set(source, message)
  else errors.delete(source)
  data.workflowError = errors.values().next().value
}
function resourceVersion(kind: Resource) {
  const rows = kind === 'specs' ? state.spec_index : state.task_index
  if (!rows) return undefined
  const relevant = rows.filter((row) => !requirementId || row.requirement_id === requirementId)
  return JSON.stringify([
    relevant,
    kind === 'tasks'
      ? requirementId
        ? state.message_revisions?.[requirementId]
        : state.message_revisions
      : null,
  ])
}
function loadResource(kind: Resource): Promise<void> {
  const current = fetchResource(kind)
  pending[kind] = current
  return current
}
async function fetchResource(kind: Resource): Promise<void> {
  const token = ++sequence[kind]
  if (!query) return
  try {
    if (kind === 'specs') {
      const { specs } = await workflowService.specs(query)
      if (token !== sequence[kind]) return pending[kind]
      state.specs = specs
    } else {
      const result = await workflowService.tasks(query)
      if (token !== sequence[kind]) return pending[kind]
      Object.assign(state, result)
    }
    data.workflow = state
    reportError(kind)
    applyProjects(projects)
  } catch (error) {
    if (token !== sequence[kind]) return pending[kind]
    reportError(kind, error instanceof Error ? error.message : '无法读取 Spec 和 Todo')
  }
  publish()
}
async function openScope(scope: ChatScope) {
  const next = scope.agentId
    ? 'agent_id=' + encodeURIComponent(scope.agentId)
    : scope.requirementId
      ? 'requirement_id=' + encodeURIComponent(scope.requirementId)
      : ''
  if (query === next) {
    await Promise.all(Object.values(pending))
    return
  }
  query = next
  reportError('specs')
  reportError('tasks')
  requirementId = scope.agentId ? undefined : scope.requirementId
  Object.assign(state, { tasks: [], specs: [], messages: [], conversations: [] })
  applyProjects(projects)
  publish()
  await refreshWorkflow()
}
async function refreshWorkflow() {
  await Promise.all([loadResource('specs'), loadResource('tasks')])
}
async function refreshRoles() {
  try {
    Object.assign(state, await workflowService.roles())
    data.workflow = state
    reportError('roles')
    applyProjects(projects)
  } catch (error) {
    reportError('roles', error instanceof Error ? error.message : '无法读取 Agent 角色')
  }
  publish()
}
async function refreshAgents() {
  if (refresh) return refresh
  refresh = (async () => {
    try {
      data.agents = await localService.agents()
      data.agentError = undefined
    } catch (error) {
      data.agentError = error instanceof Error ? error.message : '无法连接 reind'
      data.agents = data.agents.map((agent) => ({ ...agent, online: false }))
    } finally {
      data.agentLoading = false
      applyProjects(projects)
      publish()
    }
  })()
  try {
    await refresh
  } finally {
    refresh = undefined
  }
}
async function refreshProjects() {
  if (projectRefresh) return projectRefresh
  projectRefresh = (async () => {
    try {
      const response = await localService.projects()
      if (response.managed_workspace_root) {
        managedWorkspaceRoot = response.managed_workspace_root
      }
      applyProjects(response.projects)
      data.projectError = undefined
    } catch (error) {
      data.projectError = error instanceof Error ? error.message : '无法读取项目'
    } finally {
      publish()
    }
  })()
  try {
    await projectRefresh
  } finally {
    projectRefresh = undefined
  }
}
async function saveProjectFile(next: StoredProject, previous: StoredProject | null) {
  const saved = await localService.saveProject(next, previous)
  applyProjects([...projects.filter((p) => p.id !== saved.id), saved])
  publish()
  return saved
}
export function taskHasActiveAgent(task: Task) {
  return task.execution === 'executing' || task.execution === 'waiting'
}
export const reinService = {
  managedProjectWorkspace(projectId?: string) {
    const base = managedWorkspaceRoot || '<REIND_HOME>/workspaces/projects'
    const normalized = base.replace(/\/+$/, '')
    return `${normalized}/${projectId || '<项目 ID>'}`
  },
  refreshWorkflow,
  openScope,
  refreshRoles,
  refreshAgents,
  refreshProjects,
  async getData(scope: ChatScope) {
    await Promise.all([refreshProjects(), refreshRoles()])
    if (scope.agentId || data.requirements.some((r) => r.id === scope.requirementId))
      await openScope(scope)
    return clone()
  },
  subscribe(fn: (value: AppData) => void) {
    subscribers.add(fn)
    fn(clone())
    if (!unsubscribeEvents) subscribeEvents()
    return () => {
      subscribers.delete(fn)
      if (!subscribers.size) {
        unsubscribeEvents?.()
        unsubscribeEvents = undefined
      }
    }
  },
  async updateTask(id: string, patch: Partial<Pick<Task, 'status' | 'execution' | 'statusText'>>) {
    const task = data.tasks.find((t) => t.id === id)
    if (!task) throw new Error('任务不存在。')
    await this.moveTask(id, patch.status ?? task.status)
  },
  async saveTask(id: string, patch: Partial<StoredTask>, _action?: string) {
    const task = data.tasks.find((value) => value.id === id)
    if (!task?.queue) throw new Error('任务不存在。')
    if (patch.status === 'done')
      throw new Error('任务完成由 Agent 结果与 handoff 确认，不能手动跳过执行。')
    await workflowService.taskAction(
      id,
      patch.status === 'running' ? 'start' : patch.status === 'todo' ? 'stop' : 'save',
      { description: patch.description, agent_id: patch.agent_id },
    )
    await loadResource('tasks')
    return structuredClone(data.tasks.find((task) => task.id === id)!)
  },
  async deleteTask(id: string) {
    const task = data.tasks.find((task) => task.id === id)
    if (!task?.queue) throw new Error('仅支持删除 Todo 队列任务。')
    if (taskHasActiveAgent(task)) throw new Error('请先停止任务，等待执行结束后再删除。')
    await workflowService.deleteTask(id)
    await loadResource('tasks')
  },
  async moveTask(id: string, status: TaskStatus, beforeId?: string) {
    if (id === beforeId) return
    return this.saveTask(
      id,
      { status },
      { todo: '移至待开始', running: '开始任务', done: '确认完成任务' }[status],
    )
  },
  async deleteProject(id: string) {
    await localService.deleteProject(id)
    if (projectRefresh) await projectRefresh
    await refreshProjects()
  },
  async deleteRequirement(id: string) {
    await localService.deleteRequirement(id)
    if (projectRefresh) await projectRefresh
    await refreshProjects()
  },
  async updateSpec(id: string, title: string, description?: string) {
    const { spec } = await workflowService.updateSpec(id, title, description)
    await loadResource('specs')
    return spec
  },
  async deleteSpec(id: string) {
    await localService.deleteSpec(id)
    await loadResource('specs')
    await loadResource('tasks')
  },
  async setAgentAvailability(name: string, enabled: boolean) {
    await localService.setAgentAvailability(name, enabled)
    if (refresh) await refresh
    await refreshAgents()
  },
  async removeAgent(name: string) {
    await localService.removeAgent(name)
    if (refresh) await refresh
    await refreshAgents()
  },
  async createTask(requirementId: string, title: string, role: QueueRole = 'coding') {
    const previous = projects.find((p) => p.requirements.some((r) => r.id === requirementId))
    if (!previous) throw new Error('请先选择或创建需求。')
    if (!title.trim()) throw new Error('请输入任务名称。')
    await workflowService.createTask(requirementId, title, '', role)
    await loadResource('tasks')
  },
  async saveProject(input: {
    id?: string
    name: string
    description: string
    custom_instructions: string
    directories: string[]
    preferred_directory: string | null
  }): Promise<Project> {
    const previous = input.id ? projects.find((p) => p.id === input.id) : null
    if (input.id && !previous) throw new Error('项目不存在，请重新选择。')
    const next = {
      ...previous,
      id: input.id ?? crypto.randomUUID(),
      name: input.name.trim(),
      description: input.description.trim(),
      custom_instructions: input.custom_instructions,
      directories: input.directories.map((directory) => directory.trim()),
      preferred_directory: input.preferred_directory?.trim() ?? null,
      requirements: previous?.requirements ?? [],
    }
    await saveProjectFile(next, previous ?? null)
    if (projectRefresh) await projectRefresh
    await refreshProjects()
    return structuredClone(data.projects.find((p) => p.id === next.id)!)
  },
  async saveRequirement(
    projectId: string,
    input: { original?: Requirement; name: string; description: string },
  ): Promise<Requirement> {
    const project = projects.find((p) => p.id === projectId)
    if (!project) throw new Error('请选择所属项目。')
    const { original } = input
    const title = input.name.trim()
    if (!title) throw new Error('请输入需求名称。')
    const existing = project.requirements.find((r) => r.id === original?.id)
    if (original && !existing) throw new Error('需求不存在，请重新选择。')
    const changes = {
      ...(input.name !== original?.title && { title }),
      ...(input.description !== original?.description && { description: input.description.trim() }),
    }
    if (existing && !Object.keys(changes).length) return { ...existing, projectId }
    const { requirement } = original
      ? await localService.updateRequirement(original.id, changes)
      : await localService.createRequirement(projectId, title, input.description.trim())
    // Merge into the latest tree, including any SSE updates received while saving.
    applyProjects(
      projects.map((p) => {
        if (p.id !== projectId) return p
        const requirements = p.requirements.some((r) => r.id === requirement.id)
          ? p.requirements.map((r) => (r.id === requirement.id ? requirement : r))
          : [...p.requirements, requirement]
        return { ...p, requirements }
      }),
    )
    publish()
    return { ...requirement, projectId }
  },
  async saveAgent(value: AgentConfiguration, id?: string): Promise<Agent> {
    const { agent } = await request<{ agent: AgentConfig }>(
      id ? `/api/agents/${encodeURIComponent(id)}` : '/api/agents',
      {
        method: id ? 'PUT' : 'POST',
        body: JSON.stringify(value),
      },
    )
    if (agent?.name !== value.name) throw new Error('无法确认 Agent 配置已保存，请重试。')
    if (value.personalization !== undefined && agent.personalization !== value.personalization)
      throw new Error('无法确认个性化设置已写入配置，请重试。')
    if (refresh) await refresh
    await refreshAgents()
    const saved = data.agents.find((a) => a.name === value.name)
    if (!saved) throw new Error('Agent 已保存，但列表刷新失败，请重试。')
    return structuredClone(saved)
  },
  async syncAgentMemory(id: string) {
    const { memory } = await request<{ memory: AgentMemoryConfig }>(
      `/api/agents/${encodeURIComponent(id)}/memory/sync`,
      { method: 'POST', signal: AbortSignal.timeout(140000) },
    )
    if (refresh) await refresh
    await refreshAgents()
    return memory
  },
  async exportData() {
    return JSON.stringify({ mode: 'local', ...data }, null, 2)
  },
  maintenanceInfo: () => localService.maintenanceInfo(),
  pruneHistory: (days: number) => localService.pruneHistory(days),
}
export const defaultScope: ChatScope = { id: 'overview', title: '选择需求或 Agent', label: '项目' }
export function tasksInScope(data: AppData, scope: ChatScope) {
  return data.tasks.filter(
    (t) =>
      (!scope.requirementId || t.requirementId === scope.requirementId) &&
      (!scope.projectId ||
        data.requirements.find((r) => r.id === t.requirementId)?.projectId === scope.projectId) &&
      (!scope.status || t.status === scope.status),
  )
}
