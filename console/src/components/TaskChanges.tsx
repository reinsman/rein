import { useEffect, useMemo, useRef, useState } from 'react'
import DiffContents from './DiffContents'
import { DiffControls } from './DiffControls'
import {
  ChevronRight,
  ChevronsDownUp,
  ChevronsUpDown,
  Folder,
  FolderTree,
  Search,
  Copy,
  Check,
} from 'lucide-react'
import { request } from '../services/localService'
import type { QueueTask } from '../services/workflow'
import { fileIcon } from './fileIcon'
import { taskDiff, type Edit, type TaskDiffFile } from './taskDiff'

function Counts({ file }: { file: TaskDiffFile }) {
  return file.partial ? (
    <span className="changes-partial">部分记录</span>
  ) : (
    <span className="changes-count">
      <span className="hub-count-add">+{file.added}</span>
      <span className="hub-count-delete">−{file.deleted}</span>
    </span>
  )
}

function Tree({
  files,
  select,
  current,
  depth = 0,
}: {
  files: TaskDiffFile[]
  select: (path: string) => void
  current: string
  depth?: number
}) {
  const folders = new Map<string, TaskDiffFile[]>()
  const leaves: TaskDiffFile[] = []
  for (const file of files) {
    const parts = file.path.split('/')
    if (parts.length <= depth + 1) leaves.push(file)
    else {
      const name = parts[depth] || '/'
      if (!folders.has(name)) folders.set(name, [])
      folders.get(name)!.push(file)
    }
  }
  return (
    <>
      {[...folders].map(([name, group]) => (
        <details open key={name}>
          <summary>
            <ChevronRight size={12} />
            <Folder size={14} />
            {name}
          </summary>
          <Tree depth={depth + 1} files={group} select={select} current={current} />
        </details>
      ))}
      {leaves.map((f) => {
        const Glyph = fileIcon(f.path)
        return (
          <button
            key={f.path}
            title={f.path}
            aria-current={current === f.path}
            onClick={() => select(f.path)}
          >
            <Glyph size={14} />
            <span>{f.path.split('/').at(-1)}</span>
          </button>
        )
      })}
    </>
  )
}

export default function TaskChanges({ task }: { task: QueueTask }) {
  const [edits, setEdits] = useState<Edit[]>()
  const [error, setError] = useState('')
  const [filter, setFilter] = useState('')
  const [tree, setTree] = useState<boolean>()
  const [split, setSplit] = useState(false)
  const [wrap, setWrap] = useState(false)
  const [current, setCurrent] = useState('')
  const [collapsed, setCollapsed] = useState(new Set<string>())
  const [copied, setCopied] = useState('')
  const list = useRef<HTMLDivElement>(null)
  const sections = useRef(new Map<string, HTMLElement>())
  useEffect(() => {
    const controller = new AbortController()
    let timer: number
    let revision = ''
    async function load() {
      try {
        const result = await request<{ changes?: Edit[]; revision?: string }>(
          `/api/tasks/${task.id}/changes${revision ? `?revision=${revision}` : ''}`,
          {
            signal: controller.signal,
          },
        )
        if (controller.signal.aborted) return
        if (result.changes) setEdits(result.changes)
        revision = result.revision ?? ''
        setError('')
      } catch (e) {
        if (!controller.signal.aborted) setError(String(e))
      }
      if (!controller.signal.aborted)
        timer = window.setTimeout(load, task.status === 'running' ? 1500 : 5000)
    }
    void load()
    return () => {
      controller.abort()
      window.clearTimeout(timer)
    }
  }, [task.id, task.status, task.run_id, task.last_run_id])
  const files = useMemo(() => taskDiff(edits ?? [], task.directory), [edits, task.directory])
  const visible = files.filter((f) => f.path.toLowerCase().includes(filter.trim().toLowerCase()))
  const allClosed = files.every((f) => collapsed.has(f.path))
  function select(path: string) {
    setCollapsed((old) => {
      const next = new Set(old)
      next.delete(path)
      return next
    })
    setCurrent(path)
    if ((list.current?.parentElement?.clientWidth ?? 0) < 720) setTree(false)
    requestAnimationFrame(() => sections.current.get(path)?.scrollIntoView({ block: 'start' }))
  }
  function toggle(path: string) {
    setCollapsed((old) => {
      const next = new Set(old)
      if (!next.delete(path)) next.add(path)
      return next
    })
  }
  const partial = files.some((f) => f.partial)
  return (
    <section className="task-changes" aria-label="任务文件变更">
      {error && <p role="alert">{error}</p>}
      {!files.length ? (
        <p className="changes-empty">
          {!edits
            ? error
              ? ''
              : '正在读取变更…'
            : edits.length
              ? '已报告的修改均已还原。'
              : '暂无变更。这里展示 Agent 报告的文件修改。'}
        </p>
      ) : (
        <>
          <div className="changes-bar">
            <button
              title="切换文件树"
              aria-label="切换文件树"
              onClick={() =>
                setTree(
                  tree === undefined
                    ? (list.current?.parentElement?.clientWidth ?? 0) < 720
                    : !tree,
                )
              }
            >
              <FolderTree size={16} />
            </button>
            <strong>{files.length} 个文件</strong>
            <span className="changes-total" title="仅统计可确认的差异">
              {partial ? '已知 ' : ''}
              <span className="hub-count-add">+{files.reduce((n, f) => n + f.added, 0)}</span>{' '}
              <span className="hub-count-delete">−{files.reduce((n, f) => n + f.deleted, 0)}</span>
            </span>
            <DiffControls split={split} wrap={wrap} setSplit={setSplit} setWrap={setWrap} />
            <button
              title={allClosed ? '全部展开' : '全部折叠'}
              aria-label={allClosed ? '全部展开' : '全部折叠'}
              onClick={() => setCollapsed(new Set(allClosed ? [] : files.map((f) => f.path)))}
            >
              {allClosed ? <ChevronsUpDown size={16} /> : <ChevronsDownUp size={16} />}
            </button>
          </div>
          <div className="changes-body">
            {tree !== false && (
              <nav className={tree ? 'is-open' : ''} aria-label="变更文件树">
                <label>
                  <Search size={14} />
                  <input
                    value={filter}
                    onChange={(e) => setFilter(e.target.value)}
                    placeholder="筛选文件"
                  />
                </label>
                <Tree files={visible} current={current || visible[0]?.path} select={select} />
                {!visible.length && <p>没有匹配的文件</p>}
              </nav>
            )}
            <div
              className="changes-list"
              ref={list}
              onScroll={(e) => {
                const y = e.currentTarget.getBoundingClientRect().top
                const top = files.find(
                  (f) =>
                    (sections.current.get(f.path)?.getBoundingClientRect().bottom ?? 0) > y + 12,
                )
                if (top) setCurrent(top.path)
              }}
            >
              {files.map((file) => {
                const { path } = file
                const closed = collapsed.has(path)
                const Glyph = fileIcon(path)
                const from = file.edits.find((e) => e.destination)?.path
                const status = from
                  ? '重命名'
                  : file.contents?.before === null
                    ? '新增'
                    : file.contents?.after === null
                      ? '删除'
                      : ''
                return (
                  <article
                    key={path}
                    ref={(el) => {
                      if (el) sections.current.set(path, el)
                      else sections.current.delete(path)
                    }}
                  >
                    <header>
                      <button aria-expanded={!closed} onClick={() => toggle(path)} title={path}>
                        <ChevronRight size={14} />
                        <Glyph size={15} />
                        <span>{path}</span>
                      </button>
                      {status && <small title={from}>{status}</small>}
                      <Counts file={file} />
                      <button
                        aria-label="复制文件路径"
                        title="复制文件路径"
                        onClick={async () => {
                          try {
                            await navigator.clipboard.writeText(path)
                            setCopied(path)
                            window.setTimeout(() => setCopied(''), 1500)
                          } catch {
                            setError('无法访问剪贴板，请手动复制文件路径。')
                          }
                        }}
                      >
                        {copied === path ? <Check size={14} /> : <Copy size={14} />}
                      </button>
                    </header>
                    {!closed && <DiffContents file={file} split={split} wrap={wrap} />}
                  </article>
                )
              })}
            </div>
          </div>
        </>
      )}
    </section>
  )
}
