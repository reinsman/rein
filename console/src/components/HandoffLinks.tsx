import { useEffect, useId, useMemo, useRef, useState } from 'react'
import { Alert, Button, Dialog, DialogContent, DialogTitle, Tooltip } from '@mui/material'
import { ChevronDown, FileCode } from 'lucide-react'
import Markdown from 'react-markdown'
import remarkGfm from 'remark-gfm'
import { Action, Icon } from './shared'
import { fetchRunCached, terminalRun } from '../services/localService'
import {
  workflowService,
  type Handoff,
  type QueueTask,
  type WorkflowState,
} from '../services/workflow'

type TaskHandoff = Handoff & { title: string }

function ownHandoffs(task: QueueTask): TaskHandoff[] {
  return task.handoffs.map((handoff) => ({ ...handoff, title: task.title }))
}

function taskHandoffs(task: QueueTask, workflow?: WorkflowState, file?: string): TaskHandoff[] {
  if (file) return ownHandoffs(task).filter((handoff) => handoff.file === file)
  if (task.role !== 'coding' || !task.spec_id) return ownHandoffs(task)
  const spec = workflow?.specs.find((s) => s.id === task.spec_id)
  const criteria = spec?.plan.tasks.find((t) => t.id === task.plan_id)?.acceptance_ids ?? []
  const reviews =
    workflow?.tasks.filter(
      (t) =>
        t.spec_id === task.spec_id &&
        t.role === 'review' &&
        (t.result?.responsible_task_id === task.id ||
          (task.criterion_id && t.criterion_id === task.criterion_id) ||
          (t.criterion_id && criteria.includes(t.criterion_id))),
    ) ?? []
  return [...ownHandoffs(task), ...reviews.flatMap(ownHandoffs)]
}
type ChangedFileSummary = {
  path: string
  fullPath: string
  added: number
  deleted: number
  known: boolean
}
const runChangesCache = new Map<string, ChangedFileSummary[]>()

function splitMiddlePath(path: string) {
  if (path.length <= 24) return { head: path, tail: '' }
  const slash = path.lastIndexOf('/')
  const tailStart = slash > 0 && path.length - slash <= 22 ? slash : path.length - 14
  return { head: path.slice(0, tailStart), tail: path.slice(tailStart) }
}

function MiddleEllipsisPath({ path, title }: { path: string; title?: string }) {
  const { head, tail } = splitMiddlePath(path)
  return (
    <span className="task-artifact-path" title={title ?? path}>
      <span className="task-artifact-path-head">{head}</span>
      {tail && <span className="task-artifact-path-tail">{tail}</span>}
    </span>
  )
}

function relativeFilePath(path: string, directory?: string) {
  const prefix = directory && directory.replace(/\/+$/, '') + '/'
  if (prefix && path.startsWith(prefix)) {
    const relative = path.slice(prefix.length)
    if (!relative.split('/').includes('..')) return relative
  }
  return path.replace(/^(\.\/)+/, '')
}

export function TaskArtifactSummary({
  task,
  file,
  report,
  runId,
}: {
  task: QueueTask
  file?: string
  report?: string
  runId?: string | null
}) {
  const [opened, setOpened] = useState<TaskHandoff>()
  const [content, setContent] = useState<string>()
  const [error, setError] = useState('')
  const [changedFiles, setChangedFiles] = useState<ChangedFileSummary[]>(() =>
    runId ? (runChangesCache.get(runId) ?? []) : [],
  )
  const requestId = useRef(0)
  const handoffs = useMemo(() => taskHandoffs(task, undefined, file), [task, file])

  useEffect(() => {
    if (!runId || runChangesCache.has(runId)) return
    let cancelled = false
    void fetchRunCached(runId)
      .then((record) => {
        const workspace = record.run.workingDirectory ?? task.directory
        const tools = new Map<string, NonNullable<(typeof record.events)[number]['tool']>>()
        for (const event of record.events) {
          if (event.tool) tools.set(event.tool.callId, event.tool)
        }
        const map = new Map<string, ChangedFileSummary>()
        for (const tool of tools.values()) {
          for (const change of tool.fileChanges ?? []) {
            const path = relativeFilePath(change.path, workspace)
            const entry = map.get(path) ?? {
              path,
              fullPath: change.path,
              added: 0,
              deleted: 0,
              known: false,
            }
            const lines = change.lines ?? []
            entry.known ||= change.format !== 'write' && lines.length > 0
            for (const line of lines) {
              if (line.kind === 'add') entry.added++
              if (line.kind === 'delete') entry.deleted++
            }
            map.set(path, entry)
          }
        }
        const list = [...map.values()]
        if (terminalRun(record.run)) runChangesCache.set(runId, list)
        if (!cancelled) setChangedFiles(list)
      })
      .catch(() => {
        // Ignore missing/unauthorized run records; handoff link still works.
      })
    return () => {
      cancelled = true
    }
  }, [runId, task.directory])

  function close() {
    requestId.current++
    setOpened(undefined)
  }

  async function open(handoff: TaskHandoff) {
    const req = ++requestId.current
    setOpened(handoff)
    setContent(undefined)
    setError('')
    try {
      const loaded = await workflowService.file(task.spec_id ?? task.id, handoff.file)
      if (req === requestId.current) setContent(loaded.content)
    } catch (failure) {
      if (req === requestId.current)
        setError(failure instanceof Error ? failure.message : '无法读取交接文件')
    }
  }

  if (!handoffs.length && !changedFiles.length) return null

  const summaryParts = [
    handoffs.length ? 'Handoff' : '',
    changedFiles.length ? `${changedFiles.length} 个文件 changed` : '',
  ].filter(Boolean)

  return (
    <>
      <details className="task-artifact-strip">
        <summary className="task-artifact-summary">
          <Icon name="handoff" size={14} />
          <span className="task-artifact-label">{summaryParts.join(' · ')}</span>
          <ChevronDown size={14} className="task-artifact-chevron" aria-hidden="true" />
        </summary>
        <ul className="task-artifact-list" aria-label="任务产物与文件变更">
          {handoffs.map((handoff) => (
            <li key={`handoff:${handoff.file}`}>
              <button
                type="button"
                className="task-artifact-row"
                aria-haspopup="dialog"
                onClick={() => void open(handoff)}
              >
                <Icon name="handoff" size={13} />
                <MiddleEllipsisPath
                  path={handoff.file.split('/').at(-1) || 'Handoff'}
                  title={handoff.file}
                />
                <span className="task-artifact-tag">Handoff</span>
              </button>
            </li>
          ))}
          {changedFiles.map((item) => (
            <li key={`file:${item.path}`} className="task-artifact-row is-static">
              <FileCode size={13} aria-hidden="true" />
              <MiddleEllipsisPath path={item.path} title={item.fullPath} />
              {item.known ? (
                <span
                  className="hub-change-count"
                  aria-label={`增加 ${item.added} 行，删除 ${item.deleted} 行`}
                >
                  <span className="hub-count-add">+{item.added}</span>
                  <span className="hub-count-delete">-{item.deleted}</span>
                </span>
              ) : (
                <span className="hub-change-count muted" title="未记录可统计的差异">
                  —
                </span>
              )}
            </li>
          ))}
        </ul>
      </details>
      <Dialog open={!!opened} onClose={close} fullWidth maxWidth="md">
        <DialogTitle className="dialog-title">
          <span className="handoff-dialog-title">
            <Icon name="handoff" size={16} />
            <span>Task Handoff · {opened?.title}</span>
          </span>
          <Action label="关闭交接文件" icon="close" onClick={close} />
        </DialogTitle>
        <DialogContent>
          <p className="muted handoff-filename">{opened?.file}</p>
          {error ? (
            <Alert severity="error">{error}</Alert>
          ) : content === undefined ? (
            <p role="status">正在读取…</p>
          ) : content.trim() ? (
            <div className="sdd-markdown">
              <Markdown remarkPlugins={[remarkGfm]}>{content}</Markdown>
            </div>
          ) : (
            <p className="muted">交接文件为空。</p>
          )}
          {report && (
            <details className="handoff-full-report">
              <summary>查看完整任务报告</summary>
              <p>{report}</p>
            </details>
          )}
          <Button onClick={close}>关闭</Button>
        </DialogContent>
      </Dialog>
    </>
  )
}

export function HandoffLinks({
  task,
  workflow,
  empty,
  file,
  report,
  inline = false,
  compact = false,
}: {
  task: QueueTask
  workflow?: WorkflowState
  empty?: string
  file?: string
  report?: string
  inline?: boolean
  compact?: boolean
}) {
  const [opened, setOpened] = useState<TaskHandoff>()
  const [content, setContent] = useState<string>()
  const [error, setError] = useState('')
  const readerId = useId()
  const requestId = useRef(0)
  const handoffs = taskHandoffs(task, workflow, file)
  if (!handoffs.length) return empty ? <p className="muted">{empty}</p> : null
  function close() {
    requestId.current++
    setOpened(undefined)
  }
  async function open(handoff: TaskHandoff) {
    const request = ++requestId.current
    setOpened(handoff)
    setContent(undefined)
    setError('')
    try {
      const file = await workflowService.file(task.spec_id ?? task.id, handoff.file)
      if (request === requestId.current) setContent(file.content)
    } catch (failure) {
      if (request === requestId.current)
        setError(failure instanceof Error ? failure.message : '无法读取交接文件')
    }
  }
  const body = (
    <>
      <p className="muted handoff-filename">{opened?.file}</p>
      {error ? (
        <Alert severity="error">{error}</Alert>
      ) : content === undefined ? (
        <p role="status">正在读取…</p>
      ) : content.trim() ? (
        <div className="sdd-markdown">
          <Markdown remarkPlugins={[remarkGfm]}>{content}</Markdown>
        </div>
      ) : (
        <p className="muted">交接文件为空。</p>
      )}
    </>
  )
  const handoffLabel = (handoff: TaskHandoff) =>
    `${
      handoff.kind === 'review' ? 'Review' : handoff.kind === 'repair' ? '返修' : 'Coding'
    } Handoff · ${handoff.agent_id || '系统'}`

  return (
    <>
      {compact ? (
        <span className="handoff-compact-icons" aria-label="任务交接文件">
          {handoffs.map((handoff) => {
            const label = handoffLabel(handoff)
            return (
              <Tooltip key={handoff.file} title={label}>
                <button
                  type="button"
                  className="task-card-icon-btn handoff-compact-btn"
                  aria-label={label}
                  aria-haspopup="dialog"
                  onClick={(event) => {
                    event.stopPropagation()
                    void open(handoff)
                  }}
                >
                  <Icon name="handoff" size={14} />
                </button>
              </Tooltip>
            )
          })}
        </span>
      ) : (
        <ul className="handoff-links" aria-label="任务交接文件">
          {handoffs.map((handoff, index) => (
            <li key={handoff.file}>
              <button
                type="button"
                aria-haspopup={inline ? undefined : 'dialog'}
                aria-expanded={inline ? opened?.file === handoff.file : undefined}
                aria-controls={inline ? `${readerId}-${index}` : undefined}
                onClick={(event) => {
                  event.stopPropagation()
                  if (inline && opened?.file === handoff.file) close()
                  else void open(handoff)
                }}
              >
                <Icon name="handoff" size={14} />
                {file ? <span>Handoff</span> : <span>{handoffLabel(handoff)}</span>}
                {inline && (
                  <span className="hub-activity-chevron">
                    <Icon name="down" size={13} />
                  </span>
                )}
              </button>
              {inline && (
                <div
                  className="handoff-inline-reader"
                  id={`${readerId}-${index}`}
                  hidden={opened?.file !== handoff.file}
                >
                  {opened?.file === handoff.file && body}
                </div>
              )}
            </li>
          ))}
        </ul>
      )}
      {!inline && (
        <Dialog open={!!opened} onClose={close} fullWidth maxWidth="md">
          <DialogTitle className="dialog-title">
            <span className="handoff-dialog-title">
              <Icon name="handoff" size={16} />
              <span>Task Handoff · {opened?.title}</span>
            </span>
            <Action label="关闭交接文件" icon="close" onClick={close} />
          </DialogTitle>
          <DialogContent>
            {body}
            {report && (
              <details className="handoff-full-report">
                <summary>查看完整任务报告</summary>
                <p>{report}</p>
              </details>
            )}
            <Button onClick={close}>关闭</Button>
          </DialogContent>
        </Dialog>
      )}
    </>
  )
}
