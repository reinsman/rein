import { useEffect, useMemo, useRef, useState } from 'react'
import { Button, CircularProgress, IconButton, Tab, Tabs, Tooltip } from '@mui/material'
import { RefreshCw, Search, X } from 'lucide-react'
import type { Agent, AppData } from '../types'
import {
  localService,
  type MemoryFileChange,
  type MemorySearchResult,
  type OpenVikingMemory,
  type ProjectMemory,
} from '../services/localService'
import { reinService } from '../services/reinService'
import { MemoryActivity } from './MemoryActivity'
import { MemoryBubbles, type BubbleSelection, type MemoryBubble } from './MemoryBubbles'
import { MemoryGraph, type MemoryBranch as GraphBranch, type MemoryLink } from './MemoryGraph'
import { memoryFragments } from './memoryFragments'
import { MemoryFileActions, MemoryFileDialog, type MemoryFileRequest } from './MemoryFileActions'
import { Action, Icon } from './shared'

type MemoryCard = Pick<MemoryBubble, 'id' | 'category' | 'tone' | 'title'> & {
  excerpt?: string
  markdown?: string | null
  score?: number
  related?: MemoryLink[]
  file?: Omit<MemoryFileRequest, 'action'>
  unsynced?: boolean
}

type MemoryBranch = {
  id: string
  label: string
  tone: string
  items?: MemoryCard[]
}

const categories = new Map([
  ['entities', { label: '实体', tone: 'green' }],
  ['events', { label: '事件', tone: 'violet' }],
  ['experiences', { label: '经验', tone: 'gold' }],
  ['preferences', { label: '偏好', tone: 'blue' }],
])

function projectBranch(
  id: string,
  label: string,
  tone: string,
  items?: GraphBranch['items'],
): MemoryBranch {
  return {
    id,
    label,
    tone,
    items: items?.map((item) => ({
      id: `${id}:${item.id}`,
      title: item.title,
      category: label,
      tone,
      related: item.related?.map(([branch, id]) => [branch, `${branch}:${id}`]),
    })),
  }
}

function projectBranches(agentId: string, data: AppData, memory?: ProjectMemory) {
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
  const conversations =
    workflow?.conversations.filter((conversation) => conversation.agent_id === agentId) ?? []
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
  const sessions = memory?.sessions.map(({ id, run_id, title, source_session_id }) => {
    const spec = specsBySession.get(id)
    const task = tasksByRun.get(run_id)
    const requirement = requirementsBySession.get(id)
    const related: MemoryLink[] = []
    if (spec) related.push(['specs', spec.id])
    if (task) related.push(['tasks', task.id])
    if (requirement) related.push(['requirements', requirement])
    if (source_session_id) related.push(['sessions', source_session_id])
    const scope = spec?.title ?? task?.title ?? requirementTitles.get(requirement ?? '')
    return { id, title: scope ? `${scope} · 会话` : title.trim() || '未命名会话', related }
  })

  return [
    projectBranch(
      'projects',
      '项目',
      'green',
      data.projects
        .filter((project) => projectIds.has(project.id))
        .map(({ id, name }) => ({ id, title: name })),
    ),
    projectBranch('sessions', '会话', 'violet', sessions),
    projectBranch(
      'requirements',
      '需求',
      'gold',
      requirements.map(({ id, title, projectId }) => ({
        id,
        title,
        related: [['projects', projectId]],
      })),
    ),
    projectBranch(
      'tasks',
      '任务',
      'violet',
      tasks.map(({ id, title, requirementId, queue }) => ({
        id,
        title,
        related: queue?.spec_id
          ? [
              ['specs', queue.spec_id],
              ['requirements', requirementId],
            ]
          : [['requirements', requirementId]],
      })),
    ),
    projectBranch(
      'specs',
      'Spec',
      'blue',
      specs.map(({ id, title, requirement_id }) => ({
        id,
        title,
        related: [['requirements', requirement_id]],
      })),
    ),
  ]
}

function excerpt(text?: string | null) {
  return text
    ?.trim()
    .replace(/^#{1,6}\s+[^\r\n]+(?:\r?\n|$)/, '')
    .trim()
}

function fileName(path: string) {
  return path.split('/').at(-1) || '记忆文件'
}

function isMarkdownFile(path: string) {
  return /^[^.].*\.md$/i.test(fileName(path))
}

function openVikingBranches(entries: OpenVikingMemory['entries']): MemoryBranch[] {
  const branches = new Map<string, MemoryBranch & { items: MemoryCard[] }>()
  for (const { path, content } of entries) {
    if (content === null || !isMarkdownFile(path)) continue
    const parts = path.split('/')
    const directFile = parts.length === 1
    const id = directFile ? 'files' : `directory:${parts[0]}`
    let branch = branches.get(id)
    if (!branch) {
      const category = directFile ? undefined : categories.get(parts[0])
      branch = {
        id,
        label: category?.label ?? (directFile ? '记忆' : parts[0]),
        tone: category?.tone ?? 'neutral',
        items: [],
      }
      branches.set(id, branch)
    }
    branch.items.push({
      id: path,
      category: branch.label,
      tone: branch.tone,
      title: fileName(path),
      excerpt: excerpt(content),
      markdown: content,
      file: { path, editable: true },
    })
  }
  return [...branches.values()]
}

function searchCards(search: MemorySearchResult | undefined, entries: OpenVikingMemory['entries']) {
  const snapshot = new Map(entries.map(({ path, content }) => [path, content]))
  return (search?.hits ?? []).flatMap(
    ({ uri, path, category, text, score, content, editable }): MemoryCard[] => {
      if (!isMarkdownFile(path) || !isMarkdownFile(uri) || snapshot.get(path) === null) return []
      const info = categories.get(category ?? '') ?? categories.get(path.split('/')[0])
      return [
        {
          id: uri,
          category: info?.label ?? category ?? '记忆',
          tone: info?.tone ?? 'neutral',
          title: fileName(path),
          excerpt: excerpt(text === uri ? content : (text ?? content)),
          markdown: content ?? snapshot.get(path),
          score,
          file: { path, uri, editable },
          unsynced: !snapshot.has(path),
        },
      ]
    },
  )
}

function documentBubbles(cards: MemoryCard[]): MemoryBubble[] {
  return cards.flatMap((card) =>
    memoryFragments(card.markdown).map(({ title, summary }, index) => ({
      id: JSON.stringify([card.id, index]),
      cardId: card.id,
      category: card.category,
      tone: card.tone,
      title,
      summary,
      source: card.title,
      score: card.score,
    })),
  )
}

function MemoryCards({
  items,
  label,
  selected,
  onSelect,
  onFile,
}: {
  items: MemoryCard[]
  label?: string
  selected?: string
  onSelect: (item: MemoryCard) => void
  onFile: (file: Omit<MemoryFileRequest, 'action'>, action: MemoryFileRequest['action']) => void
}) {
  return (
    <ul className="memory-card-grid" aria-label={label}>
      {items.map((item) => {
        const { file } = item
        return (
          <li
            className="memory-card"
            id={`memory-card-${item.id}`}
            key={item.id}
            data-tone={item.tone}
            data-selected={selected === item.id || undefined}
          >
            <div className="memory-card-meta">
              <span className="memory-category">
                <span className="memory-dot" />
                <span>{item.category}</span>
              </span>
              {item.unsynced && <span className="memory-card-status">未同步</span>}
              {item.score !== undefined && (
                <span className="memory-score">相关性 {item.score.toFixed(2)}</span>
              )}
            </div>
            {file ? (
              <button
                className="memory-card-title"
                type="button"
                aria-haspopup="dialog"
                title={file.path || file.uri}
                onClick={() => onFile(file, 'open')}
              >
                {item.title}
              </button>
            ) : (
              <span className="memory-card-title">{item.title}</span>
            )}
            {file && (
              <MemoryFileActions
                onOpen={() => onFile(file, 'open')}
                onDelete={file.editable ? () => onFile(file, 'delete') : undefined}
              />
            )}
            {item.excerpt && <span className="memory-card-excerpt">{item.excerpt}</span>}
            {file && (
              <button
                className="memory-card-select"
                type="button"
                aria-label={`选择记忆 ${item.title}`}
                aria-pressed={selected === item.id}
                onClick={() => onSelect(item)}
              />
            )}
          </li>
        )
      })}
    </ul>
  )
}

const emptyEntries: OpenVikingMemory['entries'] = []

export function MemoryPanel({
  agent,
  data,
  historyRevision,
  onTask,
}: {
  agent: Agent
  data: AppData
  historyRevision: number
  onTask: (id: string) => void
}) {
  const [tab, setTab] = useState<'memory' | 'activity'>('memory')
  const [memory, setMemory] = useState<ProjectMemory | OpenVikingMemory>()
  const [load, setLoad] = useState({ pending: true, error: false })
  const [syncing, setSyncing] = useState(false)
  const [syncError, setSyncError] = useState('')
  const [syncedHereAt, setSyncedHereAt] = useState(0)
  const [branchId, setBranchId] = useState<string>()
  const [selection, setSelection] = useState<BubbleSelection>()
  const [query, setQuery] = useState('')
  const [submitted, setSubmitted] = useState<{ query: string }>()
  const [search, setSearch] = useState<MemorySearchResult>()
  const [searchError, setSearchError] = useState('')
  const [fileRequest, setFileRequest] = useState<MemoryFileRequest>()
  const [fileNotice, setFileNotice] = useState('')
  const searchInput = useRef<HTMLInputElement>(null)
  const openViking = agent.memory?.provider === 'openviking' ? agent.memory : undefined
  const syncedAt = Math.max(openViking?.last_synced_at ?? 0, syncedHereAt)
  const lastSync = syncedAt ? new Date(syncedAt) : undefined
  const entries = memory?.provider === 'openviking' ? memory.entries : emptyEntries
  const usesOpenViking = Boolean(openViking)
  const openVikingIndex = useMemo(() => openVikingBranches(entries), [entries])
  const projectIndex = useMemo(
    () =>
      usesOpenViking
        ? []
        : projectBranches(agent.id, data, memory?.provider === 'disabled' ? memory : undefined),
    [agent.id, data, memory, usesOpenViking],
  )
  const branches = usesOpenViking ? openVikingIndex : projectIndex
  const branch = branches.find(({ id }) => id === branchId)
  const listed = useMemo(
    () => (branch ? (branch.items ?? []) : branches.flatMap(({ items }) => items ?? [])),
    [branch, branches],
  )
  const results = useMemo(() => searchCards(search, entries), [search, entries])
  const visible = submitted ? results : listed
  const bubbles = useMemo(
    () => (usesOpenViking ? documentBubbles(visible) : []),
    [visible, usesOpenViking],
  )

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
  }, [agent.id, historyRevision, syncedAt])

  useEffect(() => {
    if (!submitted) return
    const controller = new AbortController()
    void localService.searchMemory(agent.id, submitted.query, controller.signal).then(
      (result) => {
        if (!controller.signal.aborted) setSearch(result)
      },
      (error) => {
        if (!controller.signal.aborted)
          setSearchError(error instanceof Error ? error.message : '搜索记忆失败。')
      },
    )
    return () => controller.abort()
  }, [agent.id, submitted])

  useEffect(() => {
    if (selection && (!usesOpenViking || selection.fragmentId))
      document
        .getElementById(`memory-card-${selection.cardId}`)
        ?.scrollIntoView({ block: 'nearest' })
  }, [selection, branchId, usesOpenViking])

  function resetResults(next?: string) {
    setFileNotice('')
    setSubmitted(next ? { query: next } : undefined)
    setSearch(undefined)
    setSearchError('')
    setSelection(undefined)
  }

  async function syncMemory() {
    if (syncing) return
    setSyncing(true)
    setSyncError('')
    try {
      const memory = await reinService.syncAgentMemory(agent.id)
      if (memory.provider === 'openviking' && memory.last_synced_at)
        setSyncedHereAt(memory.last_synced_at)
    } catch (error) {
      setSyncError(error instanceof Error ? error.message : '同步记忆失败，请重试。')
    } finally {
      setSyncing(false)
    }
  }

  function selectBranch(id?: string) {
    setFileNotice('')
    setBranchId((value) => (value === id ? undefined : id))
    setSelection(undefined)
  }

  function openFile(file: Omit<MemoryFileRequest, 'action'>, action: MemoryFileRequest['action']) {
    setFileNotice('')
    setFileRequest({ ...file, action })
  }

  function selectBubble(bubble: MemoryBubble) {
    const card = visible.find(({ id }) => id === bubble.cardId)
    if (!card) return
    setSelection({ cardId: card.id, fragmentId: bubble.id })
  }

  function selectCard(card: MemoryCard) {
    setSelection((current) => (current?.cardId === card.id ? undefined : { cardId: card.id }))
  }

  function applyFileChange({ path, content, removed, warning }: MemoryFileChange) {
    setFileNotice(warning ?? (removed ? '记忆文件已删除。' : '记忆已提交。'))
    const affected = visible.find((card) => card.file?.path === path)
    if (affected && selection?.cardId === affected.id)
      setSelection(removed ? undefined : { cardId: affected.id })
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
                  ? { ...hit, content, text: content.slice(0, 1600) }
                  : hit,
              ),
        },
    )
  }

  return (
    <section className="memory-panel" aria-label="Memory 栏">
      <header className="panel-header">
        <Icon name="flow" size={20} />
        <h2>Memory</h2>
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
        {load.pending && (
          <p className="memory-status" role="status">
            正在加载记忆…
          </p>
        )}
        {load.error && (
          <p className="memory-status" role="status">
            {openViking ? 'OpenViking 记忆加载失败，请重试。' : '会话与知识加载失败，请重试。'}
          </p>
        )}
        {!openViking && (data.projectError || data.workflowError) && (
          <p className="memory-status" role="status">
            项目、Spec 或 Todo 连接异常，部分记忆可能未更新。
          </p>
        )}
        {openViking && !submitted && !load.pending && !load.error && !openVikingIndex.length && (
          <p className="memory-status" role="status">
            {syncedAt ? 'OpenViking 记忆目录为空。' : '同步后可在这里查看记忆碎片。'}
          </p>
        )}
        {openViking && syncError && (
          <p className="memory-status" role="alert">
            {syncError}
          </p>
        )}
        {openViking && fileNotice && (
          <p className="memory-status memory-file-notice" role="status">
            {fileNotice}
          </p>
        )}
        {usesOpenViking ? (
          <MemoryBubbles
            toolbar={
              <div className="memory-bubble-toolbar">
                <Tooltip
                  describeChild
                  title={
                    <>
                      <div>{syncing ? '正在同步…' : '同步记忆'}</div>
                      {lastSync ? (
                        <time dateTime={lastSync.toISOString()}>
                          最近同步 {lastSync.toLocaleString('zh-CN', { hour12: false })}
                        </time>
                      ) : (
                        '尚未同步'
                      )}
                    </>
                  }
                >
                  <IconButton
                    size="small"
                    aria-label="同步记忆"
                    aria-disabled={syncing}
                    aria-busy={syncing}
                    onClick={() => void syncMemory()}
                  >
                    {syncing ? (
                      <CircularProgress size={16} aria-hidden />
                    ) : (
                      <RefreshCw size={16} aria-hidden />
                    )}
                  </IconButton>
                </Tooltip>
              </div>
            }
            items={bubbles}
            selection={selection}
            suspended={tab !== 'memory' || fileRequest !== undefined}
            onSelect={selectBubble}
            onClear={() => setSelection(undefined)}
          />
        ) : (
          <MemoryGraph
            agent={agent.name}
            branches={projectIndex}
            ready={!load.pending && Boolean(data.workflow || data.workflowError)}
            onBranch={selectBranch}
            onItem={(branch, id) => {
              setBranchId(branch)
              setSelection({ cardId: id })
            }}
          />
        )}
        {submitted ? (
          <section className="memory-search-results" aria-labelledby="memory-search-results-title">
            <header className="memory-records-header">
              <h3 id="memory-search-results-title">搜索结果</h3>
              {!!results.length && <span role="status">{results.length} 条</span>}
            </header>
            {searchError ? (
              <p className="memory-status" role="alert">
                {searchError}
              </p>
            ) : !search ? (
              <p className="memory-status" role="status">
                正在搜索记忆…
              </p>
            ) : !results.length ? (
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
                <MemoryCards
                  items={results}
                  label="记忆搜索结果"
                  selected={selection?.cardId}
                  onSelect={selectCard}
                  onFile={openFile}
                />
              </>
            )}
          </section>
        ) : (
          <>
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
            {(branch || listed.length > 0) && (
              <section
                className="memory-records"
                aria-label={branch ? `${branch.label}节点` : '记忆条目'}
              >
                {branch && (
                  <div className="memory-records-header">
                    <h3>{branch.label}</h3>
                    <Action label="收起分类" onClick={() => selectBranch()}>
                      <X size={16} />
                    </Action>
                  </div>
                )}
                {listed.length ? (
                  <MemoryCards
                    items={listed}
                    selected={selection?.cardId}
                    onSelect={selectCard}
                    onFile={openFile}
                  />
                ) : (
                  <p className="memory-status" role="status">
                    {load.pending
                      ? '正在读取…'
                      : branch?.items
                        ? `暂无关联${branch.label}。`
                        : '未能读取记录。'}
                  </p>
                )}
              </section>
            )}
          </>
        )}
        {fileRequest && (
          <MemoryFileDialog
            agent={agent.id}
            request={fileRequest}
            onClose={() => setFileRequest(undefined)}
            onChange={applyFileChange}
          />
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
