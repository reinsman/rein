import { memo, useCallback, useEffect, useId, useMemo, useRef, useState } from 'react'
import {
  Button,
  Chip,
  Dialog,
  IconButton,
  InputBase,
  List,
  ListItemButton,
  Tab,
  Tabs,
  Typography,
} from '@mui/material'
import {
  ArrowLeft,
  Blocks,
  Bot,
  ChevronRight,
  FolderPlus,
  MessageSquare,
  MessageSquarePlus,
  Plus,
  Search,
  Waypoints,
  X,
} from 'lucide-react'
import { primary, type Bindings } from '../shortcuts'
import type { AppData, ChatScope } from '../types'
import './QuickSearch.css'

const icons = {
  快捷操作: Plus,
  项目: Blocks,
  需求: MessageSquare,
  Spec: Waypoints,
  'Agent 对象': Bot,
}
const actionIcons = {
  project: FolderPlus,
  requirement: MessageSquarePlus,
  agent: Bot,
}
const kindOrder = ['快捷操作', '项目', '需求', 'Spec', 'Agent 对象'] as const
const PAGE_SIZE = 60
const SIZE_KEY = 'rein.quickSearch.size'

function loadSavedSize(): { width: number; height: number } | null {
  try {
    const raw = localStorage.getItem(SIZE_KEY)
    if (!raw) return null
    const parsed = JSON.parse(raw) as { width?: unknown; height?: unknown }
    if (typeof parsed.width !== 'number' || typeof parsed.height !== 'number') return null
    const maxW = Math.max(340, window.innerWidth - 32)
    const maxH = Math.max(260, window.innerHeight - 32)
    return {
      width: Math.round(Math.min(maxW, Math.max(340, parsed.width))),
      height: Math.round(Math.min(maxH, Math.max(260, parsed.height))),
    }
  } catch {
    return null
  }
}

function saveSize(size: { width: number; height: number }) {
  try {
    localStorage.setItem(SIZE_KEY, JSON.stringify(size))
  } catch {
    // Ignore storage quota or private mode failures.
  }
}
type Kind = keyof typeof icons
type ActionKind = keyof typeof actionIcons
type Result = {
  key: string
  title: string
  context: string
  searchText: string
  shortcutKeys?: string[]
} & (
  | { kind: '快捷操作'; action: ActionKind }
  | { kind: '项目'; projectId: string }
  | { kind: '需求' | 'Spec' | 'Agent 对象'; scope: ChatScope }
)

type Group = {
  label: string
  items: { row: Result; index: number }[]
}

function formatShortcutKeys(value?: string) {
  if (!value) return undefined
  return value.split('+').map((k) => {
    if (k === 'Mod') return primary
    if (k === 'Shift') return '⇧'
    if (k === 'Alt' && primary === '⌘') return '⌥'
    return k
  })
}

function searchIndex(data: AppData, bindings: Bindings, scoped: boolean) {
  const projects = new Map(data.projects.map((p) => [p.id, p.name]))
  const requirements = new Map(data.requirements.map((r) => [r.id, r]))
  const rows: Result[] = []
  if (!scoped) {
    rows.push({
      key: 'action:project',
      kind: '快捷操作',
      action: 'project',
      title: '新建项目',
      context: '',
      searchText: '新建项目 快捷操作 create project',
    })
  }
  rows.push({
    key: 'action:requirement',
    kind: '快捷操作',
    action: 'requirement',
    title: '新建需求',
    context: '',
    shortcutKeys: formatShortcutKeys(bindings.requirement),
    searchText: '新建需求 快捷操作 create requirement',
  })
  if (!scoped) {
    rows.push({
      key: 'action:agent',
      kind: '快捷操作',
      action: 'agent',
      title: '新建 Agent 对象',
      context: '',
      searchText: '新建 agent 对象 快捷操作 create agent',
    })
  }
  for (const { id, name } of data.projects) {
    rows.push({
      key: `项目:${id}`,
      kind: '项目',
      projectId: id,
      title: name,
      context: '',
      searchText: name.toLowerCase(),
    })
  }
  for (const { id, title, projectId } of data.requirements) {
    const context = projects.get(projectId) ?? ''
    rows.push({
      key: `需求:${id}`,
      kind: '需求',
      title,
      context,
      searchText: `${title} ${context}`.toLowerCase(),
      scope: { id, title, projectId, requirementId: id, label: '当前需求' },
    })
  }
  for (const { id, title, requirement_id } of data.workflow?.spec_index ?? []) {
    const req = requirements.get(requirement_id)
    if (!req) continue
    const context = [projects.get(req.projectId), req.title].filter(Boolean).join(' / ')
    rows.push({
      key: `Spec:${id}`,
      kind: 'Spec',
      title,
      context,
      searchText: `${title} ${context}`.toLowerCase(),
      scope: {
        id,
        title: `${req.title} - ${title}`,
        projectId: req.projectId,
        requirementId: req.id,
        specId: id,
        label: 'Spec',
      },
    })
  }
  for (const { id, name, provider } of data.agents) {
    const context = provider === name ? '' : provider
    rows.push({
      key: `Agent 对象:${id}`,
      kind: 'Agent 对象',
      title: name,
      context,
      searchText: `${name} ${context}`.toLowerCase(),
      scope: { id: `agent-${id}`, title: name, agentId: id, label: 'Agent 对话' },
    })
  }
  return rows
}

function escapeRegExp(value: string) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
}

function Highlight({ text, pattern }: { text: string; pattern: RegExp | null }) {
  if (!pattern || !text) return text
  const parts = text.split(pattern)
  return parts.map((part, i) =>
    i % 2 === 1 ? (
      <mark key={i} className="quick-search-mark">
        {part}
      </mark>
    ) : (
      part
    ),
  )
}

const QuickSearchRow = memo(function QuickSearchRow({
  row,
  index,
  id,
  selected,
  pattern,
  pickingProject,
  onHover,
  onOpen,
}: {
  row: Result
  index: number
  id: string
  selected: boolean
  pattern: RegExp | null
  pickingProject: boolean
  onHover: (index: number) => void
  onOpen: (row: Result) => void
}) {
  const Glyph = row.kind === '快捷操作' ? actionIcons[row.action] : icons[row.kind]
  return (
    <ListItemButton
      role="option"
      disableRipple
      selected={selected}
      aria-selected={selected}
      id={id}
      className="quick-search-option"
      onMouseEnter={() => onHover(index)}
      onMouseDown={(e) => {
        if (e.button !== 0) return
        e.preventDefault()
        onOpen(row)
      }}
      onClick={(e) => {
        if (e.detail === 0) onOpen(row)
      }}
    >
      <Glyph size={16} className="quick-search-glyph" aria-hidden="true" />
      <span className="quick-search-title">
        <Highlight text={row.title} pattern={pattern} />
      </span>
      {row.context && (
        <span className="quick-search-context">
          <Highlight text={row.context} pattern={pattern} />
        </span>
      )}
      {row.kind === '快捷操作' ? (
        row.shortcutKeys?.length ? (
          <span className="quick-search-keys">
            {row.shortcutKeys.map((k) => (
              <span key={k} className="quick-search-key">
                {k}
              </span>
            ))}
          </span>
        ) : null
      ) : (
        !pickingProject && <span className="quick-search-kind">{row.kind}</span>
      )}
      {row.kind === '项目' && !pickingProject && (
        <ChevronRight size={14} className="quick-search-chevron" aria-hidden="true" />
      )}
    </ListItemButton>
  )
})

export function QuickSearch({
  data,
  recent,
  bindings,
  onOpen,
  onClose,
  onCreateProject,
  onCreate,
  onCreateAgent,
}: {
  data: AppData
  recent: string[]
  bindings: Bindings
  onOpen: (scope: ChatScope) => void
  onClose: () => void
  onCreateProject: () => void
  onCreate: (projectId: string) => void
  onCreateAgent: () => void
}) {
  const [query, setQuery] = useState('')
  const [kind, setKind] = useState<Kind | '全部'>('全部')
  const [projectId, setProjectId] = useState<string>()
  const [pickingProject, setPickingProject] = useState(false)
  const [index, setIndex] = useState(0)
  const [renderLimit, setRenderLimit] = useState(PAGE_SIZE)
  const [size, setSize] = useState<{ width: number; height: number } | null>(loadSavedSize)
  const keyboard = useRef(true)
  const input = useRef<HTMLInputElement>(null)
  const paperRef = useRef<HTMLDivElement>(null)
  const listRef = useRef<HTMLUListElement>(null)
  const listId = useId()
  const project = data.projects.find((p) => p.id === projectId)
  const rows = useMemo(
    () => searchIndex(data, bindings, Boolean(project)),
    [data, bindings, project],
  )
  const recentOrder = useMemo(() => new Map(recent.map((id, i) => [id, i])), [recent])
  const term = query.trim().toLowerCase()
  const words = useMemo(() => (term ? term.split(/\s+/).filter(Boolean) : []), [term])
  const highlightPattern = useMemo(
    () => (words.length ? new RegExp(`(${words.map(escapeRegExp).join('|')})`, 'gi') : null),
    [words],
  )

  const { groups, matches } = useMemo(() => {
    const filtered = rows.filter((row) => {
      if (pickingProject) {
        if (row.kind !== '项目') return false
        return !words.length || words.every((word) => row.searchText.includes(word))
      }
      if (project) {
        if (row.kind === '项目') return false
        if (row.kind === '快捷操作') {
          if (row.action !== 'requirement') return false
        } else if (row.scope.projectId !== project.id) {
          return false
        }
      }
      if (kind !== '全部' && row.kind !== kind) return false
      if (!words.length) return true
      return words.every((word) => row.searchText.includes(word))
    })

    const rank = (row: Result) => {
      if (term) {
        const title = row.title.toLowerCase()
        return title === term ? 0 : title.startsWith(term) ? 1 : title.includes(term) ? 2 : 3
      }
      if (row.kind === '快捷操作' || row.kind === '项目') return recent.length
      return recentOrder.get(row.scope.id) ?? recent.length
    }

    const sorted = filtered.sort((a, b) => rank(a) - rank(b))
    const builtGroups: Group[] = []
    const flat: Result[] = []
    const pushGroup = (label: string, items: Result[]) => {
      if (!items.length) return
      builtGroups.push({
        label,
        items: items.map((row) => {
          const idx = flat.length
          flat.push(row)
          return { row, index: idx }
        }),
      })
    }

    if (pickingProject) {
      pushGroup('选择项目', sorted)
    } else if (kind !== '全部') {
      pushGroup(kind, sorted)
    } else {
      if (!term && recentOrder.size > 0) {
        const recentItems = sorted.filter(
          (row) => row.kind !== '项目' && row.kind !== '快捷操作' && recentOrder.has(row.scope.id),
        )
        pushGroup('最近访问', recentItems)
      }
      for (const groupKind of kindOrder) {
        const items = sorted.filter((row) => row.kind === groupKind)
        pushGroup(groupKind, items)
      }
    }

    return { groups: builtGroups, matches: flat }
  }, [rows, term, words, project, pickingProject, kind, recent.length, recentOrder])

  const selected = matches.length ? Math.min(index, matches.length - 1) : -1
  const effectiveLimit = Math.max(renderLimit, selected + 20)

  const visibleGroups = useMemo(() => {
    if (matches.length <= effectiveLimit) return groups
    const sliced: Group[] = []
    let remaining = effectiveLimit
    for (const group of groups) {
      if (remaining <= 0) break
      if (group.items.length <= remaining) {
        sliced.push(group)
        remaining -= group.items.length
      } else {
        sliced.push({ label: group.label, items: group.items.slice(0, remaining) })
        remaining = 0
      }
    }
    return sliced
  }, [groups, matches.length, effectiveLimit])

  useEffect(() => {
    if (listRef.current) listRef.current.scrollTop = 0
  }, [kind, projectId, pickingProject, term])

  useEffect(() => {
    if (!keyboard.current || selected < 0) return
    document.getElementById(`${listId}-${selected}`)?.scrollIntoView({ block: 'nearest' })
  }, [selected, listId])

  const selectKind = useCallback((next: Kind | '全部') => {
    keyboard.current = true
    setKind(next)
    setIndex(0)
    setRenderLimit(PAGE_SIZE)
  }, [])

  const browse = useCallback((id?: string) => {
    keyboard.current = true
    setPickingProject(false)
    setProjectId(id)
    setKind('全部')
    setQuery('')
    setIndex(0)
    setRenderLimit(PAGE_SIZE)
    input.current?.focus()
  }, [])

  const exitPicker = useCallback(() => {
    keyboard.current = true
    setPickingProject(false)
    setQuery('')
    setIndex(0)
    setRenderLimit(PAGE_SIZE)
    input.current?.focus()
  }, [])

  const open = useCallback(
    (row: Result) => {
      if (pickingProject && row.kind === '项目') {
        onClose()
        onCreate(row.projectId)
        return
      }
      if (row.kind === '项目') return browse(row.projectId)
      if (row.kind === '快捷操作') {
        if (row.action === 'project') {
          onClose()
          onCreateProject()
        } else if (row.action === 'requirement') {
          if (project) {
            onClose()
            onCreate(project.id)
          } else {
            keyboard.current = true
            setPickingProject(true)
            setQuery('')
            setIndex(0)
            setRenderLimit(PAGE_SIZE)
            input.current?.focus()
          }
        } else if (row.action === 'agent') {
          onClose()
          onCreateAgent()
        }
        return
      }
      onClose()
      onOpen(row.scope)
    },
    [browse, onClose, onCreate, onCreateAgent, onCreateProject, onOpen, pickingProject, project],
  )

  const handleHover = useCallback((i: number) => {
    keyboard.current = false
    setIndex((prev) => (prev === i ? prev : i))
  }, [])

  const filters = project
    ? (['全部', '快捷操作', '需求', 'Spec'] as const)
    : (['全部', '快捷操作', '项目', '需求', 'Spec', 'Agent 对象'] as const)

  const startResize = useCallback((e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 || !paperRef.current) return
    e.preventDefault()
    e.stopPropagation()
    const paper = paperRef.current
    const rect = paper.getBoundingClientRect()
    const startX = e.clientX
    const startY = e.clientY
    const startW = rect.width
    const startH = rect.height
    let nextW = startW
    let nextH = startH
    const onMove = (ev: PointerEvent) => {
      const maxW = window.innerWidth - 32
      const maxH = window.innerHeight - 32
      nextW = Math.round(Math.min(maxW, Math.max(340, startW + (ev.clientX - startX) * 2)))
      nextH = Math.round(Math.min(maxH, Math.max(260, startH + (ev.clientY - startY) * 2)))
      paper.style.width = `${nextW}px`
      paper.style.height = `${nextH}px`
    }
    const onUp = () => {
      window.removeEventListener('pointermove', onMove)
      window.removeEventListener('pointerup', onUp)
      window.removeEventListener('pointercancel', onUp)
      const next = { width: nextW, height: nextH }
      setSize(next)
      saveSize(next)
    }
    window.addEventListener('pointermove', onMove)
    window.addEventListener('pointerup', onUp)
    window.addEventListener('pointercancel', onUp)
  }, [])

  return (
    <Dialog
      open
      onClose={onClose}
      className="quick-search"
      maxWidth={false}
      slotProps={{
        paper: {
          ref: paperRef,
          'aria-label': '快速搜索',
          style: size ? { width: size.width, height: size.height } : undefined,
        },
      }}
    >
      <div className="quick-search-input">
        {pickingProject ? (
          <IconButton
            aria-label="返回搜索"
            onMouseDown={(e) => {
              if (e.button !== 0) return
              e.preventDefault()
              exitPicker()
            }}
            onClick={(e) => {
              if (e.detail === 0) exitPicker()
            }}
          >
            <ArrowLeft size={16} />
          </IconButton>
        ) : project ? (
          <IconButton
            aria-label="返回全部项目"
            onMouseDown={(e) => {
              if (e.button !== 0) return
              e.preventDefault()
              browse()
            }}
            onClick={(e) => {
              if (e.detail === 0) browse()
            }}
          >
            <ArrowLeft size={16} />
          </IconButton>
        ) : (
          <Search size={18} className="quick-search-lead-icon" aria-hidden="true" />
        )}
        {pickingProject ? (
          <Chip
            size="small"
            label="新建需求"
            onMouseDown={(e) => e.preventDefault()}
            onDelete={exitPicker}
            className="quick-search-scope"
          />
        ) : (
          project && (
            <Chip
              size="small"
              label={project.name}
              onMouseDown={(e) => e.preventDefault()}
              onDelete={() => browse()}
              className="quick-search-scope"
            />
          )
        )}
        <InputBase
          inputRef={input}
          autoFocus
          fullWidth
          autoComplete="off"
          placeholder={
            pickingProject
              ? '选择要新建需求的项目'
              : project
                ? `在「${project.name}」中搜索`
                : '搜索项目、需求、Spec、Agent 对象'
          }
          value={query}
          inputProps={{
            'aria-label': '搜索项目和需求',
            'aria-controls': listId,
            'aria-activedescendant': selected >= 0 ? `${listId}-${selected}` : undefined,
          }}
          onChange={(e) => {
            keyboard.current = true
            setQuery(e.target.value)
            setIndex(0)
            setRenderLimit(PAGE_SIZE)
          }}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing || e.keyCode === 229) {
              e.stopPropagation()
              return
            }
            if (e.key === 'Backspace' && !query) {
              if (pickingProject) {
                exitPicker()
                return
              }
              if (project) {
                browse()
                return
              }
            }
            if (!matches.length) return
            if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
              e.preventDefault()
              keyboard.current = true
              setIndex(
                (selected + (e.key === 'ArrowDown' ? 1 : -1) + matches.length) % matches.length,
              )
            } else if (e.key === 'Enter' && selected >= 0) {
              e.preventDefault()
              open(matches[selected])
            }
          }}
        />
        {query && (
          <Button
            size="small"
            color="inherit"
            className="quick-search-clear"
            aria-label="清空搜索"
            onMouseDown={(e) => {
              if (e.button !== 0) return
              e.preventDefault()
              keyboard.current = true
              setQuery('')
              setIndex(0)
              setRenderLimit(PAGE_SIZE)
              input.current?.focus()
            }}
            onClick={(e) => {
              if (e.detail !== 0) return
              keyboard.current = true
              setQuery('')
              setIndex(0)
              setRenderLimit(PAGE_SIZE)
              input.current?.focus()
            }}
          >
            清空
          </Button>
        )}
        <IconButton
          aria-label="关闭搜索"
          onMouseDown={(e) => {
            if (e.button !== 0) return
            e.preventDefault()
            onClose()
          }}
          onClick={(e) => {
            if (e.detail === 0) onClose()
          }}
        >
          <X size={16} />
        </IconButton>
      </div>
      {!pickingProject && (
        <div className="quick-search-filters">
          <Tabs
            aria-label="搜索分类"
            value={kind}
            onChange={(_, next: Kind | '全部') => selectKind(next)}
          >
            {filters.map((filter) => (
              <Tab
                key={filter}
                value={filter}
                label={filter}
                disableRipple
                onMouseDown={(e) => {
                  if (e.button !== 0) return
                  e.preventDefault()
                  if (filter !== kind) selectKind(filter)
                }}
              />
            ))}
          </Tabs>
        </div>
      )}
      <span className="quick-search-sr" aria-live="polite">
        {term ? `找到 ${matches.length} 条结果` : ''}
      </span>
      <List
        ref={listRef}
        id={listId}
        role="listbox"
        aria-label="搜索结果"
        dense
        disablePadding
        className="quick-search-list"
        onScroll={(e) => {
          if (effectiveLimit >= matches.length) return
          const el = e.currentTarget
          if (el.scrollHeight - el.scrollTop - el.clientHeight < 180) {
            setRenderLimit((prev) => Math.max(prev, effectiveLimit) + PAGE_SIZE)
          }
        }}
      >
        {visibleGroups.map((group) => (
          <div key={group.label} className="quick-search-group">
            {(kind === '全部' || pickingProject) && (
              <div className="quick-search-group-header" role="presentation">
                {group.label}
              </div>
            )}
            {group.items.map(({ row, index: i }) => (
              <QuickSearchRow
                key={`${group.label}:${row.key}`}
                row={row}
                index={i}
                id={`${listId}-${i}`}
                selected={selected === i}
                pattern={highlightPattern}
                pickingProject={pickingProject}
                onHover={handleHover}
                onOpen={open}
              />
            ))}
          </div>
        ))}
      </List>
      {!matches.length && (
        <div className="quick-search-empty" role="status">
          <Search size={18} aria-hidden="true" />
          <Typography variant="body2" color="text.secondary">
            {pickingProject
              ? term
                ? '没有找到匹配项目'
                : '暂无项目，请先新建项目'
              : term
                ? '没有找到匹配结果'
                : project && kind === '全部'
                  ? '此项目暂无需求'
                  : '暂无结果'}
          </Typography>
          {pickingProject && !term && (
            <Button
              variant="contained"
              onMouseDown={(e) => {
                if (e.button !== 0) return
                e.preventDefault()
                onClose()
                onCreateProject()
              }}
              onClick={(e) => {
                if (e.detail !== 0) return
                onClose()
                onCreateProject()
              }}
            >
              新建项目
            </Button>
          )}
          {!pickingProject && term && kind !== '全部' && (
            <Button
              variant="outlined"
              onMouseDown={(e) => {
                if (e.button !== 0) return
                e.preventDefault()
                selectKind('全部')
              }}
              onClick={(e) => {
                if (e.detail === 0) selectKind('全部')
              }}
            >
              在全部中搜索
            </Button>
          )}
          {!pickingProject && !term && project && kind === '全部' && (
            <Button
              variant="contained"
              onMouseDown={(e) => {
                if (e.button !== 0) return
                e.preventDefault()
                onClose()
                onCreate(project.id)
              }}
              onClick={(e) => {
                if (e.detail !== 0) return
                onClose()
                onCreate(project.id)
              }}
            >
              新建需求
            </Button>
          )}
        </div>
      )}
      <div
        className="quick-search-resize"
        aria-hidden="true"
        onPointerDown={startResize}
      >
        <svg width="10" height="10" viewBox="0 0 10 10" fill="none">
          <path d="M9 1L1 9M9 5L5 9" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
        </svg>
      </div>
    </Dialog>
  )
}
