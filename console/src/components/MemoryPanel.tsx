import { useEffect, useState } from 'react'
import { Tab, Tabs } from '@mui/material'
import { RefreshCw, X } from 'lucide-react'
import type { Agent, AppData } from '../types'
import { localService, type OpenVikingMemory, type ProjectMemory } from '../services/localService'
import { reinService } from '../services/reinService'
import { MemoryActivity } from './MemoryActivity'
import { MemoryGraph, type MemoryBranch } from './MemoryGraph'
import { Action, Icon } from './shared'

function memoryBranches(agentId: string, data: AppData, memory?: ProjectMemory): MemoryBranch[] {
  const workflow = data.workflow
  const sessionIds = new Set(memory?.sessions.map((session) => session.id))
  const workedTasks = new Set(
    workflow?.messages
      ?.filter((message) => message.agent_id === agentId)
      .map((message) => message.task_id),
  )
  const tasks = data.tasks.filter((task) => task.agentId === agentId || workedTasks.has(task.id))
  const taskSpecs = new Set(tasks.map((task) => task.queue?.spec_id))
  const specs = (workflow?.specs ?? []).filter(
    (spec) =>
      spec.agent_id === agentId || sessionIds.has(spec.session_id) || taskSpecs.has(spec.id),
  )
  const conversations = (workflow?.conversations ?? []).filter(
    (conversation) => conversation.agent_id === agentId,
  )
  const requirementIds = new Set([
    ...tasks.map((task) => task.requirementId),
    ...specs.map((spec) => spec.requirement_id),
    ...conversations.map((conversation) => conversation.requirement_id),
  ])
  const requirements = data.requirements.filter((requirement) => requirementIds.has(requirement.id))
  const projectIds = new Set([
    ...requirements.map((requirement) => requirement.projectId),
    ...specs.map((spec) => spec.project_id),
  ])
  const specsBySession = new Map(specs.map((spec) => [spec.session_id, spec]))
  const requirementsBySession = new Map(
    conversations.map((value) => [value.session_id, value.requirement_id]),
  )
  const requirementTitles = new Map(requirements.map(({ id, title }) => [id, title]))
  const tasksById = new Map(tasks.map((task) => [task.id, task]))
  const tasksByRun = new Map<string, (typeof tasks)[number]>()
  for (const task of tasks) {
    for (const runId of [task.queue?.run_id, task.queue?.last_run_id]) {
      if (runId) tasksByRun.set(runId, task)
    }
  }
  for (const message of workflow?.messages ?? []) {
    const task = tasksById.get(message.task_id)
    if (task && message.run_id) tasksByRun.set(message.run_id, task)
  }

  return [
    {
      id: 'projects',
      label: '项目',
      items: data.projects
        .filter((project) => projectIds.has(project.id))
        .map(({ id, name }) => ({ id, title: name })),
    },
    {
      id: 'sessions',
      label: '会话',
      items: memory?.sessions.map(({ id, run_id, title, source_session_id }) => {
        const spec = specsBySession.get(id)
        const requirementId = requirementsBySession.get(id)
        const task = tasksByRun.get(run_id)
        const related: [string, string][] = []
        if (spec) related.push(['specs', spec.id])
        if (task) related.push(['tasks', task.id])
        if (requirementId) related.push(['requirements', requirementId])
        if (source_session_id) related.push(['sessions', source_session_id])
        const scope = spec?.title ?? task?.title ?? requirementTitles.get(requirementId ?? '')
        return { id, title: scope ? `${scope} · 会话` : title.trim() || '未命名会话', related }
      }),
    },
    {
      id: 'knowledge',
      label: '知识',
      items: memory?.knowledge.map(({ id, title, session_ids }) => ({
        id,
        title,
        related: session_ids?.map((sessionId) => ['sessions', sessionId]),
      })),
    },
    {
      id: 'requirements',
      label: '需求',
      items: requirements.map(({ id, title, projectId }) => ({
        id,
        title,
        related: [['projects', projectId]],
      })),
    },
    {
      id: 'tasks',
      label: '任务',
      items: tasks.map(({ id, title, requirementId, queue }) => ({
        id,
        title,
        related: queue?.spec_id
          ? [
              ['specs', queue.spec_id],
              ['requirements', requirementId],
            ]
          : [['requirements', requirementId]],
      })),
    },
    {
      id: 'specs',
      label: 'Spec',
      items: specs.map(({ id, title, requirement_id }) => ({
        id,
        title,
        related: [['requirements', requirement_id]],
      })),
    },
  ]
}

function openVikingBranches(entries: OpenVikingMemory['entries']): MemoryBranch[] {
  const branches = new Map<string, MemoryBranch & { items: NonNullable<MemoryBranch['items']> }>()
  const directories = new Set(
    entries.filter(({ content }) => content === null).map(({ path }) => path),
  )
  for (const { path, content } of entries) {
    const parts = path.split('/')
    const directFile = parts.length === 1 && content !== null
    const id = directFile ? 'files' : `directory:${parts[0]}`
    let branch = branches.get(id)
    if (!branch) {
      branch = { id, label: directFile ? '记忆' : parts[0], textColor: '#202632', items: [] }
      branches.set(id, branch)
    }
    if (parts.length > 1 || directFile) {
      const parent = parts.slice(0, -1).join('/')
      branch.items.push({
        id: path,
        title: parts.at(-1)!,
        parentId: parts.length > 2 && directories.has(parent) ? parent : undefined,
      })
    }
  }
  return [...branches.values()]
}

export function MemoryPanel({
  agent,
  data,
  onTask,
}: {
  agent: Agent
  data: AppData
  onTask: (id: string) => void
}) {
  const [tab, setTab] = useState<'memory' | 'activity'>('memory')
  const [memory, setMemory] = useState<ProjectMemory | OpenVikingMemory>()
  const [load, setLoad] = useState({ pending: true, error: false })
  const [reload, setReload] = useState(0)
  const [branchId, setBranchId] = useState<string>()
  const [itemId, setItemId] = useState<string>()
  const openViking = agent.memory?.provider === 'openviking' ? agent.memory : undefined
  const syncedAt = openViking?.last_synced_at
  const entries = memory?.provider === 'openviking' ? memory.entries : []
  const contentById = new Map(entries.map(({ path, content }) => [path, content]))
  const branches = openViking
    ? openVikingBranches(entries)
    : memoryBranches(agent.id, data, memory?.provider === 'disabled' ? memory : undefined)
  const branch = branches.find(({ id }) => id === branchId)
  const selectedContent =
    itemId && branch?.items?.some(({ id }) => id === itemId) ? contentById.get(itemId) : undefined

  useEffect(() => {
    const controller = new AbortController()
    void localService.memory(agent.id, controller.signal).then(
      (result) => {
        if (controller.signal.aborted) return
        setMemory(result)
        setLoad({ pending: false, error: false })
      },
      () => {
        if (!controller.signal.aborted) setLoad({ pending: false, error: true })
      },
    )
    return () => controller.abort()
  }, [agent.id, reload, syncedAt])

  function selectBranch(id?: string) {
    setBranchId((value) => (value === id ? undefined : id))
    setItemId(undefined)
  }

  useEffect(() => {
    if (branchId && itemId)
      document
        .getElementById(`memory-item-${branchId}-${itemId}`)
        ?.scrollIntoView({ block: 'nearest' })
  }, [branchId, itemId])

  return (
    <section className="memory-panel" aria-label="Memory 栏">
      <header className="panel-header">
        <Icon name="flow" size={20} />
        <h2>Memory</h2>
        <span className="spacer" />
        <Action
          label={tab === 'memory' ? '刷新记忆图谱' : '刷新活动'}
          onClick={() => {
            if (tab === 'activity') {
              void reinService.refreshWorkflow()
              return
            }
            setLoad({ pending: true, error: false })
            setReload((value) => value + 1)
          }}
        >
          <RefreshCw size={16} />
        </Action>
      </header>
      <Tabs
        className="memory-tabs"
        aria-label="Agent 信息页签"
        value={tab}
        onChange={(_, value: typeof tab) => setTab(value)}
      >
        <Tab id="agent-memory-tab" value="memory" label="记忆" aria-controls="agent-memory-panel" />
        <Tab
          id="agent-activity-tab"
          value="activity"
          label="活动"
          aria-controls="agent-activity-panel"
        />
      </Tabs>
      <div
        id="agent-memory-panel"
        className="memory-tab-panel"
        role="tabpanel"
        aria-labelledby="agent-memory-tab"
        hidden={tab !== 'memory'}
      >
        {load.error && (
          <p className="memory-status" role="status">
            {openViking ? 'OpenViking 记忆加载失败，请重试。' : '会话与知识加载失败，请重试。'}
          </p>
        )}
        {!openViking && (data.projectError || data.workflowError) && (
          <p className="memory-status" role="status">
            项目或工作流连接异常，部分关系可能未更新。
          </p>
        )}
        {openViking && !load.pending && !load.error && !entries.length && (
          <p className="memory-status" role="status">
            {syncedAt ? 'OpenViking 记忆目录为空。' : '请在 Agent 设置中同步 OpenViking 记忆。'}
          </p>
        )}
        <MemoryGraph
          agent={agent.name}
          branches={branches}
          ready={!load.pending && Boolean(openViking || data.workflow || data.workflowError)}
          onBranch={selectBranch}
          onItem={(category, id) => {
            setBranchId(category)
            setItemId(id)
          }}
        />
        <div className="memory-branches" role="group" aria-label="记忆分类">
          {branches.map(({ id, label, items }) => (
            <button
              key={id}
              type="button"
              aria-pressed={branchId === id}
              onClick={() => selectBranch(id)}
            >
              {label}
              {items && <span>{items.length}</span>}
            </button>
          ))}
        </div>
        {branch && (
          <section className="memory-records" aria-label={`${branch.label}节点`}>
            <div className="memory-records-header">
              <h3>{branch.label}</h3>
              <Action label="收起分类" onClick={() => selectBranch()}>
                <X size={16} />
              </Action>
            </div>
            {branch.items?.length ? (
              <ul>
                {branch.items.map(({ id, title }) => (
                  <li
                    key={id}
                    id={`memory-item-${branch.id}-${id}`}
                    className={itemId === id ? 'memory-record-selected' : undefined}
                  >
                    {typeof contentById.get(id) === 'string' ? (
                      <button
                        className="memory-record-button"
                        type="button"
                        aria-expanded={itemId === id}
                        onClick={() => setItemId(itemId === id ? undefined : id)}
                      >
                        {title}
                      </button>
                    ) : (
                      title
                    )}
                  </li>
                ))}
              </ul>
            ) : (
              <p role="status">
                {branch.items
                  ? `暂无关联${branch.label}。`
                  : load.pending
                    ? '正在读取…'
                    : '未能读取记录。'}
              </p>
            )}
            {typeof selectedContent === 'string' && (
              <pre className="memory-record-content">{selectedContent || '此记忆为空。'}</pre>
            )}
          </section>
        )}
      </div>
      <div
        id="agent-activity-panel"
        className="memory-tab-panel memory-activity-panel"
        role="tabpanel"
        aria-labelledby="agent-activity-tab"
        hidden={tab !== 'activity'}
        tabIndex={0}
      >
        {tab === 'activity' && <MemoryActivity agentId={agent.id} data={data} onTask={onTask} />}
      </div>
    </section>
  )
}
