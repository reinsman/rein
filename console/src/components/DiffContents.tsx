import { useTheme } from '@mui/material/styles'
import { Component, useMemo, type ReactNode } from 'react'
import { MultiFileDiff, PatchDiff } from '@pierre/diffs/react'
import type { TaskDiffFile } from './taskDiff'

function Raw({ file }: { file: TaskDiffFile }) {
  return (
    <div className="changes-raw">
      <p>部分记录 · 无法确认完整差异，按执行顺序展示 Agent 报告的内容。</p>
      {file.edits.map((e, i) => (
        <pre key={i}>
          {e.newText !== undefined
            ? [e.oldText ?? '（新增）', e.newText].join('\n↓\n')
            : e.text || '未提供文本差异'}
        </pre>
      ))}
    </div>
  )
}
class SafeDiff extends Component<{ file: TaskDiffFile; children: ReactNode }> {
  state = { failed: false }
  static getDerivedStateFromError() {
    return { failed: true }
  }
  render() {
    return this.state.failed ? <Raw file={this.props.file} /> : this.props.children
  }
}

export default function DiffContents({
  file,
  split,
  wrap,
}: {
  file: TaskDiffFile
  split: boolean
  wrap: boolean
}) {
  const {
    palette: { mode },
  } = useTheme()
  const options = useMemo(
    () => ({
      themeType: mode,
      theme: mode === 'dark' ? ('github-dark' as const) : ('github-light' as const),
      disableFileHeader: true,
      diffStyle: split ? ('split' as const) : ('unified' as const),
      overflow: wrap ? ('wrap' as const) : ('scroll' as const),
    }),
    [split, wrap, mode],
  )
  const { contents, path } = file
  const oldFile = useMemo(
    () => ({ name: path, contents: contents?.before ?? '' }),
    [path, contents],
  )
  const newFile = useMemo(() => ({ name: path, contents: contents?.after ?? '' }), [path, contents])
  if (file.partial) return <Raw file={file} />
  if (!file.added && !file.deleted) return <p className="muted">没有文本行差异</p>
  return (
    <SafeDiff file={file}>
      {contents ? (
        <MultiFileDiff oldFile={oldFile} newFile={newFile} options={options} />
      ) : (
        <PatchDiff patch={file.patch} options={options} />
      )}
    </SafeDiff>
  )
}
