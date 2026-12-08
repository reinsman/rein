import { useEffect, useId, useState } from 'react'
import { Alert, Button, Dialog, DialogActions, DialogContent, DialogTitle } from '@mui/material'
import { Eye, Pencil, Trash2 } from 'lucide-react'
import {
  localService,
  type MemoryContent,
  type MemoryFile,
  type MemoryFileChange,
  type MemoryTarget,
} from '../services/localService'
import { Action } from './shared'
import { MarkdownViewSwitch, MarkdownWorkspace, type MarkdownView } from './MarkdownWorkspace'

export function MemoryFileActions({
  onOpen,
  onDelete,
}: {
  onOpen: () => void
  onDelete?: () => void
}) {
  return (
    <div className="memory-file-actions" role="group" aria-label="记忆文件操作">
      <Action label={onDelete ? '编辑' : '预览'} onClick={onOpen}>
        {onDelete ? <Pencil size={15} /> : <Eye size={15} />}
      </Action>
      {onDelete && (
        <Action label="删除" className="memory-file-delete" onClick={onDelete}>
          <Trash2 size={15} />
        </Action>
      )}
    </div>
  )
}

export type MemoryFileRequest = {
  path: string
  uri?: string
  editable: boolean
  action: 'open' | 'delete'
}

export function MemoryFileDialog({
  agent,
  request: { action, path, uri, editable },
  onClose,
  onChange,
}: {
  agent: string
  request: MemoryFileRequest
  onClose: () => void
  onChange: (change: MemoryFileChange) => void
}) {
  const titleId = useId()
  const [view, setView] = useState<MarkdownView>('preview')
  const [preview, setPreview] = useState<MemoryContent>()
  const [original, setOriginal] = useState<MemoryFile>()
  const [content, setContent] = useState('')
  const [pending, setPending] = useState(false)
  const [error, setError] = useState('')
  const deleting = action === 'delete'
  const canEdit = preview?.editable ?? editable
  const dirty = original !== undefined && original.content !== content

  useEffect(() => {
    if (deleting) return
    const controller = new AbortController()
    const target: MemoryTarget = uri ? { uri } : { path }
    void localService.readMemory(agent, target, controller.signal).then(
      (value) => {
        if (!controller.signal.aborted) setPreview(value)
      },
      (failure) => {
        if (!controller.signal.aborted)
          setError(failure instanceof Error ? failure.message : '读取记忆失败。')
      },
    )
    return () => controller.abort()
  }, [agent, deleting, path, uri])

  useEffect(() => {
    if (view !== 'source' || !preview?.editable || original) return
    const controller = new AbortController()
    const target: MemoryTarget = uri ? { uri } : { path }
    void localService.readMemoryFile(agent, target, controller.signal).then(
      (value) => {
        if (controller.signal.aborted) return
        setOriginal(value)
        setContent(value.content)
      },
      (failure) => {
        if (!controller.signal.aborted)
          setError(failure instanceof Error ? failure.message : '读取 Markdown 失败。')
      },
    )
    return () => controller.abort()
  }, [agent, original, path, preview?.editable, uri, view])

  async function submit() {
    if (pending || (!deleting && (!original || !dirty))) return
    setPending(true)
    setError('')
    try {
      const change = deleting
        ? await localService.deleteMemory(agent, uri ? { uri } : { path })
        : await localService.submitMemory(agent, { ...original!, content })
      onChange(!deleting && change.content === null ? { ...change, content } : change)
      onClose()
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : '记忆文件操作失败。')
    } finally {
      setPending(false)
    }
  }

  const value = original ? content : view === 'preview' ? preview?.content : undefined
  const previewOnly = !deleting && !canEdit
  return (
    <Dialog
      className={deleting ? undefined : 'memory-editor-dialog'}
      open
      fullWidth
      maxWidth={deleting ? 'xs' : 'md'}
      aria-labelledby={titleId}
      onClose={() => {
        if (!pending && !dirty) onClose()
      }}
    >
      {deleting ? (
        <DialogTitle id={titleId}>删除记忆文件？</DialogTitle>
      ) : (
        <div className="memory-editor-heading">
          <div className="memory-editor-file">
            <DialogTitle id={titleId}>
              {canEdit ? '编辑记忆' : preview?.summary ? '目录摘要' : '记忆预览'}
            </DialogTitle>
            {(path || uri) && (
              <p className="memory-file-path" title={uri ?? path}>
                {path || uri}
              </p>
            )}
          </div>
          {canEdit && (
            <MarkdownViewSwitch
              view={view}
              disabled={!preview}
              onChange={(next) => {
                setError('')
                setView(next)
              }}
            />
          )}
        </div>
      )}
      <form
        className={deleting ? undefined : 'memory-editor-form'}
        onSubmit={(event) => {
          event.preventDefault()
          void submit()
        }}
      >
        {deleting ? (
          <DialogContent className="memory-file-dialog-content" dividers>
            <p className="memory-file-path">{path}</p>
            <p>文件将从 OpenViking 中删除，此操作不可撤销。</p>
            {error && <Alert severity="error">{error}</Alert>}
          </DialogContent>
        ) : (
          <DialogContent className="memory-editor-content" dividers>
            <div className="memory-editor-workspace">
              {value !== undefined ? (
                <MarkdownWorkspace
                  view={view}
                  value={value}
                  disabled={pending}
                  onChange={(next) => {
                    setContent(next)
                    setError('')
                  }}
                />
              ) : !error ? (
                <p className="markdown-editor-status" role="status">
                  正在读取记忆…
                </p>
              ) : null}
            </div>
            {error && (
              <Alert className="memory-editor-alert" severity="error">
                {error}
              </Alert>
            )}
          </DialogContent>
        )}
        <DialogActions
          className={deleting ? undefined : 'memory-editor-footer'}
          disableSpacing={!deleting}
        >
          {canEdit && !deleting && (
            <span className="memory-editor-dirty" role="status">
              {dirty ? '有未提交修改' : ''}
            </span>
          )}
          <Button autoFocus={deleting} disabled={pending} onClick={onClose}>
            {previewOnly ? '关闭' : '取消'}
          </Button>
          {!previewOnly && (
            <Button
              type="submit"
              variant="contained"
              color={deleting ? 'error' : 'primary'}
              disabled={pending || (!deleting && !dirty)}
            >
              {deleting ? (pending ? '删除中…' : '确认删除') : pending ? '提交中…' : '提交'}
            </Button>
          )}
        </DialogActions>
      </form>
    </Dialog>
  )
}
