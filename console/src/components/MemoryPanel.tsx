import { useEffect, useMemo, useRef, useState } from 'react'
import { Button, Tab, Tabs } from '@mui/material'
import { RefreshCw, Search, X } from 'lucide-react'
import type { Agent, AppData } from '../types'
import {
  localService,
  type MemoryContent,
  type MemoryFileChange,
  type MemorySearchHit,
  type MemorySearchResult,
  type OpenVikingMemory,
  type ProjectMemory,
} from '../services/localService'
import { reinService } from '../services/reinService'
import { MemoryActivity } from './MemoryActivity'
import { MemoryFileActions } from './MemoryFileActions'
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
      branch = {
        id,
        label: directFile ? '记忆' : parts[0],
        path: directFile ? undefined : parts[0],
        textColor: '#202632',
        items: [],
      }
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

const emptyEntries: OpenVikingMemory['entries'] = []
const memoryCategories = new Map([
  ['entities', '实体'],
  ['events', '事件'],
  ['experiences', '经验'],
  ['preferences', '偏好'],
])

function hitTitle({ text, path }: MemorySearchHit) {
  const heading = text?.trim().match(/^#{1,6}\s+([^\r\n]+)/)?.[1]
  return heading || path.split('/').at(-1) || '记忆目录'
}

function isMarkdownFile(path: string) {
  return /^[^.].*\.md$/i.test(path.split('/').at(-1) ?? '')
}

function errorMessage(error: unknown, fallback: string) {
  return error instanceof Error ? error.message : fallback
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
  const [query, setQuery] = useState('')
  const [submitted, setSubmitted] = useState<{ query: string }>()
  const [search, setSearch] = useState<MemorySearchResult>()
  const [searchError, setSearchError] = useState('')
  const [selected, setSelected] = useState<{ hit: MemorySearchHit; path: string }>()
  const [preview, setPreview] = useState<MemoryContent>()
  const [previewError, setPreviewError] = useState('')
  const [fileNotice, setFileNotice] = useState('')
  const previewRequest = useRef<AbortController>(undefined)
  const searchInput = useRef<HTMLInputElement>(null)
  const selectedRow = useRef<HTMLLIElement>(null)
  const openViking = agent.memory?.provider === 'openviking' ? agent.memory : undefined
  const syncedAt = openViking?.last_synced_at
  const entries = memory?.provider === 'openviking' ? memory.entries : emptyEntries
  const matches = useMemo(() => {
    if (!search?.hits.length) return
    const paths = new Set(entries.map(({ path }) => path))
    if (syncedAt) paths.add('')
    return new Set(search.hits.map(({ path }) => path).filter((path) => paths.has(path)))
  }, [entries, search, syncedAt])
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

  useEffect(() => {
    if (!submitted) return
    const controller = new AbortController()
    void localService.searchMemory(agent.id, submitted.query, controller.signal).then(
      (result) => {
        if (!controller.signal.aborted) setSearch(result)
      },
      (error) => {
        if (!controller.signal.aborted) setSearchError(errorMessage(error, '搜索记忆失败。'))
      },
    )
    return () => controller.abort()
  }, [agent.id, submitted])

  useEffect(() => {
    if (!selected) return
    const controller = new AbortController()
    previewRequest.current = controller
    void localService.readMemory(agent.id, selected.hit.uri, controller.signal).then(
      (value) => {
        if (!controller.signal.aborted) setPreview(value)
      },
      (error) => {
        if (!controller.signal.aborted) setPreviewError(errorMessage(error, '读取记忆失败。'))
      },
    )
    return () => {
      controller.abort()
      previewRequest.current = undefined
    }
  }, [agent.id, selected])

  useEffect(() => {
    if (tab === 'memory') selectedRow.current?.scrollIntoView({ block: 'nearest' })
  }, [selected, tab, preview])

  function chooseHit(hit: MemorySearchHit) {
    previewRequest.current?.abort()
    setFileNotice('')
    setPreview(undefined)
    setPreviewError('')
    setSelected({ hit, path: hit.path })
  }

  function resetResults(next?: string) {
    previewRequest.current?.abort()
    setFileNotice('')
    setSubmitted(next ? { query: next } : undefined)
    setSearch(undefined)
    setSearchError('')
    setSelected(undefined)
    setPreview(undefined)
    setPreviewError('')
  }

  function selectBranch(id?: string) {
    setFileNotice('')
    setBranchId((value) => (value === id ? undefined : id))
    setItemId(undefined)
  }

  function applyFileChange({ path, content, removed, warning }: MemoryFileChange) {
    setFileNotice(warning ?? (removed ? '记忆文件已删除。' : '记忆已提交。'))
    setMemory((value) => {
      if (value?.provider !== 'openviking') return value
      return {
        ...value,
        entries: removed
          ? value.entries.filter((entry) => entry.path !== path)
          : value.entries.map((entry) =>
              entry.path === path && content !== null ? { ...entry, content } : entry,
            ),
      }
    })
    setSearch(
      (value) =>
        value && {
          ...value,
          hits: removed
            ? value.hits.filter((hit) => hit.path !== path)
            : value.hits.map((hit) =>
                hit.path === path && content !== null
                  ? { ...hit, text: content.slice(0, 1600) }
                  : hit,
              ),
        },
    )
    if (removed && itemId === path) setItemId(undefined)
    if (selected?.path === path) {
      if (removed) {
        previewRequest.current?.abort()
        setSelected(undefined)
      } else if (content !== null) {
        previewRequest.current?.abort()
        setPreviewError('')
        setPreview({ content, editable: true, summary: false })
      }
    }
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
        {openViking && (
          <form
            className="memory-search"
            role="search"
            aria-label="OpenViking 记忆"
            onSubmit={(event) => {
              event.preventDefault()
              const value = query.trim()
              if (value) resetResults(value)
            }}
          >
            <div className="memory-search-input">
              <Search size={16} aria-hidden />
              <input
                ref={searchInput}
                type="search"
                aria-label="搜索记忆"
                autoComplete="off"
                maxLength={500}
                placeholder="搜索记忆…"
                value={query}
                onChange={(event) => setQuery(event.target.value)}
              />
              {(query || submitted) && (
                <Action
                  label="清除搜索"
                  onClick={() => {
                    resetResults()
                    setQuery('')
                    searchInput.current?.focus()
                  }}
                >
                  <X size={15} />
                </Action>
              )}
            </div>
            <Button size="small" variant="contained" type="submit" disabled={!query.trim()}>
              搜索
            </Button>
          </form>
        )}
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
        {openViking && !submitted && !load.pending && !load.error && !entries.length && (
          <p className="memory-status" role="status">
            {syncedAt ? 'OpenViking 记忆目录为空。' : '请在 Agent 设置中同步 OpenViking 记忆。'}
          </p>
        )}
        {openViking && fileNotice && (
          <p className="memory-status memory-file-notice" role="status">
            {fileNotice}
          </p>
        )}
        <MemoryGraph
          agent={agent.name}
          branches={branches}
          ready={!load.pending && Boolean(openViking || data.workflow || data.workflowError)}
          matches={matches}
          focus={selected && matches?.has(selected.path) ? selected : undefined}
          onMatch={(path) => {
            if (selected?.path === path) {
              chooseHit(selected.hit)
              return
            }
            const hit = search?.hits.find((hit) => hit.path === path)
            if (hit) chooseHit(hit)
          }}
          onBranch={selectBranch}
          onItem={(category, id) => {
            setFileNotice('')
            setBranchId(category)
            setItemId(id)
          }}
        />
        {submitted && (
          <section className="memory-search-results" aria-labelledby="memory-search-results-title">
            <header className="memory-records-header">
              <h3 id="memory-search-results-title">搜索结果</h3>
              {!!search?.hits.length && (
                <span role="status">
                  {search.hits.length} 条{matches?.size ? ` · 图谱命中 ${matches.size} 个节点` : ''}
                </span>
              )}
            </header>
            {searchError ? (
              <p className="memory-status" role="alert">
                {searchError}
              </p>
            ) : !search ? (
              <p className="memory-status" role="status">
                正在搜索记忆…
              </p>
            ) : !search.hits.length ? (
              <p className="memory-status" role="status">
                未找到与「{submitted.query}」相关的记忆。
              </p>
            ) : (
              <>
                {search.partial && (
                  <p className="memory-status" role="status">
                    部分检索失败，结果可能不完整。
                  </p>
                )}
                <ul aria-label="记忆搜索结果">
                  {search.hits.map((hit) => {
                    const active = selected?.hit.uri === hit.uri
                    const canManage =
                      isMarkdownFile(hit.uri) &&
                      contentById.get(hit.path) !== null &&
                      (!active || preview?.editable !== false)
                    const title = hitTitle(hit)
                    const excerpt =
                      hit.text === hit.uri
                        ? undefined
                        : hit.text
                            ?.trim()
                            .replace(/^#{1,6}\s+[^\r\n]+[\r\n]*/, '')
                            .trim()
                    const category = hit.category && memoryCategories.get(hit.category)
                    return (
                      <li key={hit.uri} ref={active ? selectedRow : undefined}>
                        <div className={`memory-hit-row${active ? ' memory-hit-active' : ''}`}>
                          <div className="memory-file-title">
                            <button
                              className="memory-hit"
                              type="button"
                              aria-expanded={active}
                              title={hit.path || hit.uri}
                              onClick={() => chooseHit(hit)}
                            >
                              <strong>{title}</strong>
                            </button>
                            {canManage && (
                              <MemoryFileActions
                                agent={agent.id}
                                path={hit.path}
                                uri={hit.uri}
                                onChange={applyFileChange}
                              />
                            )}
                          </div>
                          <span className="memory-hit-meta">
                            {category && <span>{category}</span>}
                            {!matches?.has(hit.path) && <span>未同步到图谱</span>}
                          </span>
                          {!active && excerpt && (
                            <span className="memory-hit-excerpt">{excerpt}</span>
                          )}
                        </div>
                        {active && (
                          <section className="memory-hit-preview" aria-label={`${title}的内容`}>
                            {preview ? (
                              <>
                                <h4>{preview.summary ? '目录摘要' : '记忆正文'}</h4>
                                <pre className="memory-record-content" tabIndex={0}>
                                  {preview.content || '此记忆为空。'}
                                </pre>
                              </>
                            ) : previewError ? (
                              <p className="memory-status" role="alert">
                                {previewError}
                              </p>
                            ) : (
                              <p className="memory-status" role="status">
                                正在读取记忆…
                              </p>
                            )}
                          </section>
                        )}
                      </li>
                    )
                  })}
                </ul>
              </>
            )}
          </section>
        )}
        <div className="memory-branches" role="group" aria-label="记忆分类" hidden={!!submitted}>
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
        {branch && !submitted && (
          <section className="memory-records" aria-label={`${branch.label}节点`}>
            <div className="memory-records-header">
              <h3>{branch.label}</h3>
              <Action label="收起分类" onClick={() => selectBranch()}>
                <X size={16} />
              </Action>
            </div>
            {branch.items?.length ? (
              <ul>
                {branch.items.map(({ id, title }) => {
                  const active = itemId === id
                  const isFile = typeof contentById.get(id) === 'string'
                  return (
                    <li
                      key={id}
                      id={`memory-item-${branch.id}-${id}`}
                      className={`${isFile ? 'memory-file-title' : ''}${active ? ' memory-record-selected' : ''}`}
                    >
                      {isFile ? (
                        <button
                          className="memory-record-button"
                          type="button"
                          aria-expanded={active}
                          onClick={() => {
                            setFileNotice('')
                            setItemId(active ? undefined : id)
                          }}
                        >
                          {title}
                        </button>
                      ) : (
                        title
                      )}
                      {openViking && isFile && isMarkdownFile(id) && (
                        <MemoryFileActions agent={agent.id} path={id} onChange={applyFileChange} />
                      )}
                    </li>
                  )
                })}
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
