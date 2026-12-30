import { lazy, Suspense, useId, useMemo, useState } from 'react'
import { Button } from '@mui/material'
import { fileIcon } from './fileIcon'
import { type AgentEvent, type FileChange, type RunUpdate } from '../services/localService'
import { Icon } from './shared'
import { ChevronRight } from 'lucide-react'
import { DiffControls } from './DiffControls'

const HistoricalDiff = lazy(() => import('./HistoricalDiff'))

type Tool = NonNullable<AgentEvent['tool']>
type Change = FileChange & { label: string }

function relativePath(path: string, directory?: string) {
  const prefix = directory && directory.replace(/\/+$/, '') + '/'
  if (prefix && path.startsWith(prefix)) {
    const relative = path.slice(prefix.length)
    if (!relative.split('/').includes('..')) return relative
  }
  return path.replace(/^(\.\/)+/, '')
}

function toolChanges(tool: Tool, directory?: string): Change[] {
  return (tool.fileChanges ?? []).map((change) => ({
    ...change,
    label: change.destination
      ? `重命名 → ${relativePath(change.destination, directory)}`
      : change.kind === 'add'
        ? '新增'
        : change.kind === 'delete'
          ? '删除'
          : change.kind === 'write'
            ? '写入内容（未记录原内容）'
            : '修改',
  }))
}

function collectChanges(events: AgentEvent[], workspace?: string) {
  const files = new Map<
    string,
    {
      path: string
      added: number
      deleted: number
      known: boolean
      changes: Change[]
    }
  >()
  const tools = new Map<string, Tool>()
  for (const { tool } of events) {
    if (!tool) continue
    tools.set(tool.callId, tool)
  }
  for (const tool of tools.values()) {
    for (const change of toolChanges(tool, workspace)) {
      const path = relativePath(change.path, workspace)
      const file = files.get(path) ?? {
        path: change.path,
        added: 0,
        deleted: 0,
        known: false,
        changes: [],
      }
      const lines = change.lines
      file.known ||=
        change.format !== 'write' && (!!lines.length || change.label.startsWith('重命名'))
      for (const line of lines) {
        if (line.kind === 'add') file.added++
        if (line.kind === 'delete') file.deleted++
      }
      file.changes.push({ ...change, lines })
      files.set(path, file)
    }
  }
  return files
}

export function RunChanges({ record, directory }: { record: RunUpdate; directory?: string }) {
  const changes = useMemo(() => {
    // A tool id belongs to a single turn. Never mix snapshots across later turns or runs.
    const turns: AgentEvent[][] = [[]]
    for (const event of record.events) {
      if (event.turnStarted) turns.push([])
      if (event.tool) turns.at(-1)!.push(event)
    }
    if (!turns[0].length) turns.shift()
    return turns.map((events) => collectChanges(events, record.run.workingDirectory ?? directory))
  }, [record, directory])
  return changes.map((files, index) =>
    files.size ? (
      <HistoricalChanges
        key={index}
        files={files}
        turn={changes.length > 1 ? index + 1 : undefined}
      />
    ) : null,
  )
}

function HistoricalChanges({
  files,
  turn,
}: {
  files: ReturnType<typeof collectChanges>
  turn?: number
}) {
  const [showAll, setShowAll] = useState(false)
  const extraId = useId()
  const entries = [...files]
  const [open, setOpen] = useState(new Set<string>())
  const [split, setSplit] = useState(false)
  const [wrap, setWrap] = useState(false)
  function fileRows(rows: typeof entries) {
    return rows.map(([path, file]) => (
      <details
        className="hub-file-change"
        key={path}
        onToggle={(event) => {
          const expanded = event.currentTarget.open
          setOpen((previous) => {
            const next = new Set(previous)
            if (expanded) next.add(path)
            else next.delete(path)
            return next
          })
        }}
      >
        <summary className="hub-activity-summary">
          <ChevronRight size={14} />
          <Icon name={fileIcon(path)} size={15} />
          <span className="hub-file-path" title={file.path}>
            {path}
          </span>
          {file.known ? (
            <span
              className="hub-change-count"
              aria-label={`增加 ${file.added} 行，删除 ${file.deleted} 行`}
            >
              <span className="hub-count-add">+{file.added}</span>
              <span className="hub-count-delete">−{file.deleted}</span>
            </span>
          ) : (
            <span className="hub-change-count muted" title="未记录可统计的差异">
              —
            </span>
          )}
        </summary>
        {open.has(path) && (
          <Suspense fallback={<p className="hub-change-label">正在加载差异…</p>}>
            {file.changes.map((change, index) => (
              <div key={index}>
                <p className="hub-change-label">
                  {file.changes.length > 1 && `第 ${index + 1} 次 · `}
                  {change.label}
                </p>
                <HistoricalDiff path={path} change={change} split={split} wrap={wrap} />
              </div>
            ))}
          </Suspense>
        )}
      </details>
    ))
  }
  return (
    <section className="hub-changes" aria-label="文件变更">
      <div className="history-diff-bar">
        <h3>
          {turn && `第 ${turn} 轮 · `}文件变更 · {files.size} 个文件
        </h3>
        {!!open.size && (
          <DiffControls split={split} wrap={wrap} setSplit={setSplit} setWrap={setWrap} />
        )}
      </div>
      {fileRows(entries.slice(0, 5))}
      {files.size > 5 && (
        <>
          <div id={extraId} hidden={!showAll}>
            {showAll && fileRows(entries.slice(5))}
          </div>
          <Button
            size="small"
            aria-expanded={showAll}
            aria-controls={extraId}
            onClick={() => {
              if (showAll)
                setOpen(
                  new Set(
                    entries
                      .slice(0, 5)
                      .map(([path]) => path)
                      .filter((path) => open.has(path)),
                  ),
                )
              setShowAll(!showAll)
            }}
          >
            {showAll ? '收起' : `显示剩余 ${files.size - 5} 个`}
          </Button>
        </>
      )}
    </section>
  )
}
