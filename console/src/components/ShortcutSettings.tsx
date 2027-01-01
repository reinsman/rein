import { useEffect, useId, useRef, useState } from 'react'
import {
  Button,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  IconButton,
  InputAdornment,
  Tab,
  Tabs,
  TextField,
  Tooltip,
  Typography,
} from '@mui/material'
import { CircleAlert, CircleCheck, Pencil, Search, X } from 'lucide-react'
import {
  available,
  bindingError,
  browserConflict,
  desktop,
  chord,
  defaults,
  primary,
  type Bindings,
  type Command,
} from '../shortcuts'
import './ShortcutSettings.css'

interface Row {
  group: string
  label: string
  scope: string
  keys: string[]
  id?: Command
}
function rowsFor(bindings: Bindings): Row[] {
  const search = '快速搜索',
    chat = '消息与提及'
  return [
    ...available.map((item) => ({ ...item, keys: [bindings[item.id]] })),
    { group: search, label: '选择上一项或下一项', scope: '搜索结果', keys: ['↑', '↓'] },
    { group: search, label: '打开选中项', scope: '搜索结果', keys: ['Enter'] },
    { group: search, label: '返回全部项目', scope: '项目内搜索为空', keys: ['Backspace'] },
    { group: chat, label: '插入换行', scope: '消息输入框', keys: ['Shift+Enter'] },
    { group: chat, label: '浏览输入历史', scope: '群聊首行或末行', keys: ['↑', '↓'] },
    { group: chat, label: '选择上一项或下一项', scope: '@ 候选列表', keys: ['↑', '↓'] },
    { group: chat, label: '插入选中项', scope: '@ 候选列表', keys: ['Enter', 'Tab'] },
    { group: chat, label: '关闭候选列表', scope: '@ 候选列表', keys: ['Esc'] },
  ]
}
function normalize(s: string) {
  return s
    .toLowerCase()
    .replace(/command|cmd|control|ctrl|⌘/g, 'mod')
    .replace(/⇧/g, 'shift')
    .replace(/\s/g, '')
    .replace('shift+mod+', 'mod+shift+')
}
function Keys({ value }: { value: string }) {
  return value ? (
    <span className="shortcut-keys">
      {value.split('+').map((k) => (
        <kbd key={k}>{k === 'Mod' ? primary : k === 'Shift' ? '⇧' : k}</kbd>
      ))}
    </span>
  ) : (
    <span>未绑定</span>
  )
}
interface Props {
  bindings: Bindings
  saved: boolean
  onChange: (next: Bindings) => void
}
export function ShortcutSettings({ bindings, saved, onChange }: Props) {
  const [query, setQuery] = useState('')
  const [group, setGroup] = useState('')
  const [reset, setReset] = useState(false)
  const [editing, setEditing] = useState<Command>()
  const [draft, setDraft] = useState('')
  const [invalid, setInvalid] = useState(false)
  const rows = rowsFor(bindings)
  const groups = Array.from(new Set(rows.map((r) => r.group)))
  const panelId = useId()
  const searchInput = useRef<HTMLInputElement>(null)
  const term = normalize(query)
  const matches = rows.filter((row) =>
    [row.label, row.scope, row.group, ...row.keys].some((text) => normalize(text).includes(term)),
  )
  const filtered = group ? matches.filter((row) => row.group === group) : matches
  const editButton = useRef<HTMLButtonElement | null>(null)
  function finishEditing() {
    setEditing(undefined)
    editButton.current?.focus()
  }
  function propose(value: string) {
    setDraft(value)
    setInvalid(false)
  }
  useEffect(() => {
    if (!desktop || !editing || reset) return
    const record = ({ detail }: CustomEvent<Command>) => {
      if (bindings[detail]?.startsWith('Mod+')) propose(bindings[detail])
    }
    window.addEventListener('rein:shortcut', record)
    return () => window.removeEventListener('rein:shortcut', record)
  }, [bindings, editing, reset])
  const error = invalid
    ? '请使用字母、数字或标点，可搭配 Ctrl、⌘、Alt 或 Shift。'
    : editing
      ? bindingError(editing, draft, bindings)
      : ''
  return (
    <section
      className="settings-content shortcut-settings"
      aria-label="快捷键"
      onKeyDownCapture={(e) => {
        if (!editing || reset || e.nativeEvent.isComposing || e.keyCode === 229) return
        if (e.key === 'Tab') return
        if (e.key === 'Escape') {
          e.preventDefault()
          e.stopPropagation()
          finishEditing()
          return
        }
        if (
          (e.key === 'Enter' || e.key === ' ') &&
          !(e.target as HTMLElement).closest('.shortcut-record')
        )
          return
        e.preventDefault()
        e.stopPropagation()
        if (['Meta', 'Alt', 'Control', 'Shift'].includes(e.key) || e.repeat) return
        const key = chord(e.nativeEvent)
        if (key) propose(key)
        else setInvalid(true)
      }}
    >
      <div className="shortcut-heading">
        <h2>快捷键</h2>
        <Button variant="outlined" onClick={() => setReset(true)}>
          恢复默认快捷键
        </Button>
      </div>
      <p className="settings-description">
        共 {rows.length} 项，{available.length} 项可自定义。字母不区分大小写，Shift 需按标注使用。
        {!desktop && ' 警告图标表示可能与浏览器快捷键冲突。'}
      </p>
      <div className="shortcut-filters" onFocus={() => setEditing(undefined)}>
        <Tabs
          aria-label="快捷键分类"
          variant="scrollable"
          scrollButtons="auto"
          value={group}
          onChange={(_, next) => setGroup(next)}
        >
          {['', ...groups].map((name) => (
            <Tab
              key={name}
              id={panelId + '-' + (name || 'all')}
              aria-controls={panelId}
              value={name}
              label={
                <span className="shortcut-tab-label">
                  {name || '全部'}
                  <Typography component="span">
                    {name ? matches.filter((row) => row.group === name).length : matches.length}
                  </Typography>
                </span>
              }
            />
          ))}
        </Tabs>
        <TextField
          className="shortcut-search"
          type="search"
          size="small"
          inputRef={searchInput}
          placeholder="搜索操作或按键"
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          slotProps={{
            htmlInput: { 'aria-label': '搜索操作或按键' },
            input: {
              startAdornment: (
                <InputAdornment position="start">
                  <Search size={16} />
                </InputAdornment>
              ),
              endAdornment: query && (
                <InputAdornment position="end">
                  <IconButton
                    aria-label="清空搜索"
                    onClick={() => {
                      setQuery('')
                      searchInput.current?.focus()
                    }}
                  >
                    <X size={14} />
                  </IconButton>
                </InputAdornment>
              ),
            },
          }}
        />
      </div>
      <div
        key={group}
        className="shortcut-list"
        role="tabpanel"
        id={panelId}
        aria-labelledby={panelId + '-' + (group || 'all')}
        tabIndex={0}
      >
        {!filtered.length && (
          <div className="shortcut-empty">
            没有匹配的快捷键
            <Button
              onClick={() => {
                setGroup('')
                setQuery('')
              }}
            >
              清空筛选
            </Button>
          </div>
        )}
        {groups.map((g) => {
          const items = filtered.filter((row) => row.group === g)
          if (!items.length) return null
          return (
            <div key={g}>
              {!group && (
                <h3>
                  {g}
                  <span>{items.length}</span>
                </h3>
              )}
              {items.map(({ id, label, keys, scope }) => {
                const recording = id && editing === id
                const warning = id && browserConflict(recording ? draft : keys[0])
                return (
                  <div
                    key={label}
                    className={recording ? 'shortcut-item recording' : 'shortcut-item'}
                  >
                    <div className="shortcut-row">
                      <div className="shortcut-name">
                        <span>{label}</span>
                        <small>
                          {scope}
                          {warning && !recording && (
                            <Tooltip title={warning} arrow>
                              <span tabIndex={0} className="shortcut-warning" aria-label={warning}>
                                <CircleAlert size={14} />
                              </span>
                            </Tooltip>
                          )}
                        </small>
                      </div>
                      <div className="shortcut-binding">
                        {recording ? (
                          <button
                            type="button"
                            autoFocus
                            className="shortcut-record"
                            aria-label="录制快捷键"
                          >
                            <Keys value={draft} />
                          </button>
                        ) : (
                          keys.map((key, i) => (
                            <span key={key}>
                              {i > 0 && ' 或 '}
                              <Keys value={key} />
                            </span>
                          ))
                        )}
                      </div>
                      <div className="shortcut-action">
                        {id ? (
                          <button
                            aria-label={recording ? '取消录制' : '修改' + label + '快捷键'}
                            title={recording ? '取消录制' : '修改快捷键'}
                            onClick={(event) => {
                              if (recording) return finishEditing()
                              editButton.current = event.currentTarget
                              setEditing(id)
                              propose(bindings[id])
                            }}
                          >
                            {recording ? '录制中' : <Pencil size={14} />}
                          </button>
                        ) : (
                          '固定'
                        )}
                      </div>
                    </div>
                    {recording && (
                      <div className="shortcut-edit">
                        <div
                          role="status"
                          className={error ? 'shortcut-error' : warning ? 'shortcut-warning' : ''}
                        >
                          {error || warning || '按下新的快捷键，按 Esc 取消。'}
                        </div>
                        <Button onClick={() => propose('')}>清除绑定</Button>
                        <Button onClick={() => propose(defaults[id])}>恢复默认</Button>
                        <Button variant="outlined" onClick={finishEditing}>
                          取消
                        </Button>
                        <Button
                          variant="contained"
                          disabled={!!error || draft === bindings[id]}
                          onClick={() => {
                            onChange({ ...bindings, [id]: draft })
                            finishEditing()
                          }}
                        >
                          保存
                        </Button>
                      </div>
                    )}
                  </div>
                )
              })}
            </div>
          )
        })}
      </div>
      <div className="settings-status" role="status">
        {saved ? (
          <>
            <CircleCheck size={14} color="#08a56d" />
            更改仅保存在此设备
          </>
        ) : (
          <>
            <CircleAlert size={14} color="#db2e32" />
            当前浏览器无法保存，快捷键仅本次有效
          </>
        )}
      </div>
      <Dialog open={reset} onClose={() => setReset(false)}>
        <DialogTitle>恢复默认快捷键？</DialogTitle>
        <DialogContent>将重置全部 {available.length} 项自定义按键。</DialogContent>
        <DialogActions>
          <Button onClick={() => setReset(false)}>取消</Button>
          <Button
            variant="contained"
            onClick={() => {
              onChange({ ...defaults })
              setEditing(undefined)
              setReset(false)
            }}
          >
            确认恢复
          </Button>
        </DialogActions>
      </Dialog>
    </section>
  )
}
