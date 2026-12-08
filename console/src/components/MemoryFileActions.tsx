import { lazy, Suspense, useCallback, useEffect, useId, useState } from 'react'
import {
  Alert,
  Button,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  ToggleButton,
  ToggleButtonGroup,
} from '@mui/material'
import { Code, Eye, Pencil, Trash2 } from 'lucide-react'
import Markdown from 'react-markdown'
import remarkGfm from 'remark-gfm'
import {
  localService,
  type MemoryFile,
  type MemoryFileChange,
  type MemoryTarget,
} from '../services/localService'
import { Action } from './shared'

const MemoryMarkdownSource = lazy(() => import('./MemoryMarkdownSource'))

export function MemoryFileActions({
  agent,
  path,
  uri,
  onChange,
}: {
  agent: string
  path: string
  uri?: string
  onChange: (change: MemoryFileChange) => void
}) {
  const titleId = useId()
  const [action, setAction] = useState<'edit' | 'delete'>('edit')
  const [view, setView] = useState<'source' | 'preview'>('source')
  const [show, setShow] = useState(false)
  const [original, setOriginal] = useState<MemoryFile>()
  const [content, setContent] = useState('')
  const [pending, setPending] = useState(false)
  const [error, setError] = useState('')
  const editing = action === 'edit'
  const dirty = original !== undefined && original.content !== content
  const changeContent = useCallback((next: string) => {
    setContent(next)
    setError('')
  }, [])

  useEffect(() => {
    if (!show || !editing) return
    const controller = new AbortController()
    const target: MemoryTarget = uri ? { uri } : { path }
    void localService.readMemoryFile(agent, target, controller.signal).then(
      (value) => {
        if (controller.signal.aborted) return
        setContent(value.content)
        setOriginal(value)
      },
      (failure) => {
        if (!controller.signal.aborted)
          setError(failure instanceof Error ? failure.message : '读取 Markdown 失败。')
      },
    )
    return () => controller.abort()
  }, [agent, editing, path, show, uri])

  function open(next: 'edit' | 'delete') {
    setOriginal(undefined)
    setContent('')
    setError('')
    setView('source')
    setAction(next)
    setShow(true)
  }

  async function submit() {
    if (!show || pending || (editing && (!original || !dirty))) return
    setPending(true)
    setError('')
    try {
      const change =
        editing && original
          ? await localService.submitMemory(agent, { ...original, content })
          : await localService.deleteMemory(agent, uri ? { uri } : { path })
      setShow(false)
      onChange(editing && change.content === null ? { ...change, content } : change)
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : '记忆文件操作失败。')
    } finally {
      setPending(false)
    }
  }

  return (
    <>
      <div className="memory-file-actions" role="group" aria-label="记忆文件操作">
        <Action label="编辑" onClick={() => open('edit')}>
          <Pencil size={15} />
        </Action>
        <Action label="删除" className="memory-file-delete" onClick={() => open('delete')}>
          <Trash2 size={15} />
        </Action>
      </div>
      <Dialog
        className={editing ? 'memory-editor-dialog' : undefined}
        open={show}
        fullWidth
        maxWidth={editing ? 'md' : 'xs'}
        aria-labelledby={titleId}
        onClose={() => {
          if (!pending && !dirty) setShow(false)
        }}
      >
        {editing ? (
          <div className="memory-editor-heading">
            <div className="memory-editor-file">
              <DialogTitle id={titleId}>编辑记忆</DialogTitle>
              <p className="memory-file-path" title={path}>
                {path}
              </p>
            </div>
            <ToggleButtonGroup
              className="memory-editor-switch"
              exclusive
              size="small"
              value={view}
              disabled={!original}
              aria-label="Markdown 编辑视图"
              onChange={(_, next: typeof view | null) => {
                if (next) setView(next)
              }}
            >
              <ToggleButton value="source">
                <Code size={15} aria-hidden />
                源码
              </ToggleButton>
              <ToggleButton value="preview">
                <Eye size={15} aria-hidden />
                预览
              </ToggleButton>
            </ToggleButtonGroup>
          </div>
        ) : (
          <DialogTitle id={titleId}>删除记忆文件？</DialogTitle>
        )}
        <form
          className={editing ? 'memory-editor-form' : undefined}
          onSubmit={(event) => {
            event.preventDefault()
            void submit()
          }}
        >
          {editing ? (
            <DialogContent className="memory-editor-content" dividers>
              <div className="memory-editor-workspace">
                {original ? (
                  <>
                    <div className="memory-editor-source" hidden={view !== 'source'}>
                      <Suspense
                        fallback={
                          <p className="memory-editor-status" role="status">
                            正在加载编辑器…
                          </p>
                        }
                      >
                        <MemoryMarkdownSource
                          initialContent={original.content}
                          disabled={pending}
                          onChange={changeContent}
                        />
                      </Suspense>
                    </div>
                    {view === 'preview' && (
                      <div
                        className="memory-editor-preview"
                        role="region"
                        aria-label="Markdown 预览"
                        tabIndex={0}
                      >
                        <article className="memory-editor-markdown">
                          {content.trim() ? (
                            <Markdown
                              remarkPlugins={[remarkGfm]}
                              skipHtml
                              components={{
                                a: ({ node: _node, href, ...props }) => (
                                  <a
                                    {...props}
                                    href={href}
                                    target={href?.startsWith('#') ? undefined : '_blank'}
                                    rel="noreferrer"
                                  />
                                ),
                              }}
                            >
                              {content}
                            </Markdown>
                          ) : (
                            <p className="memory-editor-empty">暂无正文</p>
                          )}
                        </article>
                      </div>
                    )}
                  </>
                ) : !error ? (
                  <p className="memory-editor-status" role="status">
                    正在读取 Markdown…
                  </p>
                ) : null}
              </div>
              {error && (
                <Alert className="memory-editor-alert" severity="error">
                  {error}
                </Alert>
              )}
            </DialogContent>
          ) : (
            <DialogContent className="memory-file-dialog-content" dividers>
              <p className="memory-file-path">{path}</p>
              <p>文件将从 OpenViking 中删除，此操作不可撤销。</p>
              {error && <Alert severity="error">{error}</Alert>}
            </DialogContent>
          )}
          <DialogActions
            className={editing ? 'memory-editor-footer' : undefined}
            disableSpacing={editing}
          >
            {editing && (
              <span className="memory-editor-dirty" role="status">
                {dirty ? '有未提交修改' : ''}
              </span>
            )}
            <Button autoFocus={!editing} disabled={pending} onClick={() => setShow(false)}>
              取消
            </Button>
            <Button
              type="submit"
              variant="contained"
              color={editing ? 'primary' : 'error'}
              disabled={pending || (editing && !dirty)}
            >
              {editing ? (pending ? '提交中…' : '提交') : pending ? '删除中…' : '确认删除'}
            </Button>
          </DialogActions>
        </form>
      </Dialog>
    </>
  )
}
