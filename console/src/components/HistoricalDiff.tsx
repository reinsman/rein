import { useMemo } from 'react'
import type { FileChange } from '../services/localService'
import DiffContents from './DiffContents'
import { summarize } from './taskDiff'

// Historical rows can also come from numbered edits without unified hunk headers.
// Retain the recorded coordinates, including gaps between separate edit ranges.
function historicalEdit(path: string, change: FileChange) {
  const { lines, kind } = change
  if (kind === 'add' || kind === 'delete') {
    return { ...change, text: change.text ?? lines.map((line) => line.text.slice(1)).join('\n') }
  }
  const header = lines.findIndex((line) => line.kind === 'hunk')
  if (header >= 0)
    return {
      ...change,
      text: lines
        .slice(header)
        .map((line) => line.text)
        .join('\n'),
    }
  const hunks: string[] = []
  let group: FileChange['lines'] = []
  let old = 0,
    next = 0
  function flush() {
    if (!group.length) return
    const removed = group.filter((line) => line.old != null).length
    const added = group.filter((line) => line.next != null).length
    hunks.push(
      `@@ -${removed ? old - removed : Math.max(0, old - 1)},${removed} +${added ? next - added : Math.max(0, next - 1)},${added} @@`,
      ...group.map((line) => line.text),
    )
    group = []
  }
  for (const line of lines) {
    if (line.old == null && line.next == null) {
      flush()
      continue
    }
    if ((line.old != null && line.old !== old) || (line.next != null && line.next !== next)) flush()
    if (!group.length) {
      old = line.old ?? line.next!
      next = line.next ?? line.old!
    }
    group.push(line)
    if (line.old != null) old++
    if (line.next != null) next++
  }
  flush()
  return { path, kind, format: 'unified', text: hunks.join('\n') }
}

export default function HistoricalDiff({
  path,
  change,
  split,
  wrap,
}: {
  path: string
  change: FileChange
  split: boolean
  wrap: boolean
}) {
  const file = useMemo(
    () =>
      change.format === 'write' || !change.lines.length
        ? undefined
        : summarize(path, [historicalEdit(path, change)]),
    [path, change],
  )
  if (!change.lines.length) return <p className="hub-change-label">未返回文本差异。</p>
  if (!file || file.partial)
    return (
      <pre
        className="history-raw"
        tabIndex={0}
        aria-label={path}
        style={{ whiteSpace: wrap ? 'pre-wrap' : 'pre' }}
      >
        {change.lines.map((line) => line.text).join('\n')}
      </pre>
    )
  return <DiffContents file={file} split={split} wrap={wrap} />
}
