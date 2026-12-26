import { lazy, Suspense, useState, type ReactNode } from 'react'
import { ToggleButton, ToggleButtonGroup } from '@mui/material'
import { Code, Eye } from 'lucide-react'
import Markdown, { type Components } from 'react-markdown'
import remarkGfm from 'remark-gfm'

const MarkdownSource = lazy(() => import('./MarkdownSource'))
const previewComponents: Components = {
  a: ({ node: _node, href, ...props }) => (
    <a
      {...props}
      href={href}
      target={href?.startsWith('#') ? undefined : '_blank'}
      rel="noreferrer"
    />
  ),
}

export type MarkdownView = 'source' | 'preview'

export function MarkdownViewSwitch({
  view,
  disabled,
  onChange,
  sourceLabel = '源码',
  sourceIcon,
}: {
  view: MarkdownView | null
  disabled?: boolean
  onChange: (view: MarkdownView) => void
  sourceLabel?: string
  sourceIcon?: ReactNode
}) {
  return (
    <ToggleButtonGroup
      className="markdown-view-switch"
      exclusive
      size="small"
      value={view}
      disabled={disabled}
      aria-label="Markdown 编辑视图"
      onChange={(_, next: MarkdownView | null) => {
        if (next) onChange(next)
      }}
    >
      <ToggleButton value="source">
        {sourceIcon ?? <Code size={15} aria-hidden />}
        {sourceLabel}
      </ToggleButton>
      <ToggleButton value="preview">
        <Eye size={15} aria-hidden />
        预览
      </ToggleButton>
    </ToggleButtonGroup>
  )
}

export function MarkdownWorkspace({
  view,
  value,
  label = 'Markdown 正文',
  disabled = false,
  emptyPreview,
  onChange,
}: {
  view: MarkdownView
  value: string
  label?: string
  disabled?: boolean
  emptyPreview?: ReactNode
  onChange: (value: string) => void
}) {
  const source = view === 'source'
  const [sourceVisited, setSourceVisited] = useState(source)
  if (source && !sourceVisited) setSourceVisited(true)

  return (
    <div className="markdown-workspace">
      {(source || sourceVisited) && (
        <div className="markdown-editor-source" hidden={!source}>
          <Suspense
            fallback={
              <p className="markdown-editor-status" role="status">
                正在加载编辑器…
              </p>
            }
          >
            <MarkdownSource value={value} label={label} disabled={disabled} onChange={onChange} />
          </Suspense>
        </div>
      )}
      {!source && (
        <div
          className="markdown-editor-preview"
          role="region"
          aria-label="Markdown 预览"
          tabIndex={0}
        >
          {value.trim() ? (
            <article className="markdown-preview-content">
              <Markdown remarkPlugins={[remarkGfm]} skipHtml components={previewComponents}>
                {value}
              </Markdown>
            </article>
          ) : (
            (emptyPreview ?? <p className="markdown-editor-status">暂无正文</p>)
          )}
        </div>
      )}
    </div>
  )
}
