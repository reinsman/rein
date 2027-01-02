import { useState } from 'react'
import { MenuItem, Select } from '@mui/material'
import { Button } from './ui/button'
import {
  builtins,
  editorThemes,
  type Appearance,
  type Colors,
  type Decoration,
  type Mode,
} from '../appearance'
import { request } from '../services/localService'
import type { Preferences } from '../services/preferences'

const labels: Record<keyof Colors, string> = {
  primary: '主色',
  accent: '强调色',
  foreground: '前景色',
  background: '工作区背景',
  sidebar: '侧栏背景',
}

// Decode SVG in an isolated image document. Only PNG pixels reach the daemon.
async function importImage(file: File) {
  if (!['image/svg+xml', 'image/png'].includes(file.type) || file.size > 4 * 1024 * 1024)
    throw Error('请选择 4 MB 以内的 SVG 或 PNG')
  const image = new Image()
  image.src = await new Promise<string>((resolve, reject) => {
    const reader = new FileReader()
    reader.onload = () => resolve(String(reader.result))
    reader.onerror = () => reject(new Error('读取图片失败'))
    reader.readAsDataURL(file)
  })
  await image.decode().catch(() => {
    throw new Error('无法解析图片，请检查 SVG 或 PNG 文件')
  })
  const canvas = document.createElement('canvas')
  const scale = 400 / Math.max(image.naturalWidth, image.naturalHeight)
  canvas.width = Math.max(1, Math.round(image.naturalWidth * scale))
  canvas.height = Math.max(1, Math.round(image.naturalHeight * scale))
  canvas.getContext('2d')!.drawImage(image, 0, 0, canvas.width, canvas.height)
  const result = canvas.toDataURL('image/png')
  if (result.length > 450000) throw Error('图片过于复杂，请使用更简单的图案')
  return result
}

export function AppearanceSettings({
  value,
  mode,
  themes,
  update,
  onThemes,
  preview,
}: {
  value: Preferences
  mode: Mode
  themes: Record<string, Appearance>
  update: (p: Preferences) => boolean
  onThemes: (items: Record<string, Appearance>) => void
  preview: (theme: Appearance | null) => void
}) {
  const all = { ...builtins, ...themes }
  const id = Object.hasOwn(all, value.theme) ? value.theme : 'rein'
  const [draft, setDraft] = useState<Appearance | null>(null)
  const [editId, setEditId] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const [confirmDelete, setConfirmDelete] = useState(false)
  const selected = draft ?? all[id]
  const p = selected[mode]
  const decor = p.decoration
  function edit(next: Appearance | null) {
    setConfirmDelete(false)
    setDraft(next)
    preview(next)
    setError('')
  }
  function change(fields: Partial<typeof p>) {
    edit({ ...selected, [mode]: { ...p, ...fields } })
  }
  function decorate(fields: Partial<Decoration>) {
    if (decor) change({ decoration: { ...decor, ...fields } })
  }
  function apply(key: string) {
    setConfirmDelete(false)
    if (
      !update({
        ...value,
        theme: key,
        appearance: editorThemes.includes(key) ? '深色' : value.appearance,
      })
    )
      setError('当前设备无法保存偏好设置')
  }
  async function run(action: () => Promise<void>) {
    setBusy(true)
    setError('')
    try {
      await action()
    } catch (e) {
      setError(e instanceof Error ? e.message : '操作失败')
    } finally {
      setBusy(false)
    }
  }
  function exportTheme() {
    const blob = new Blob([JSON.stringify(selected, null, 2)], { type: 'application/json' })
    const link = document.createElement('a')
    link.href = URL.createObjectURL(blob)
    link.download = 'rein-' + selected.name + '.json'
    link.click()
    setTimeout(() => URL.revokeObjectURL(link.href), 1000)
  }
  function save() {
    if (!draft) return
    void run(async () => {
      const key = editId || crypto.randomUUID()
      const theme = { ...draft, name: draft.name.trim() }
      await request('/api/themes/' + key, { method: 'PUT', body: JSON.stringify(theme) })
      onThemes({ ...themes, [key]: theme })
      edit(null)
      apply(key)
    })
  }
  function remove() {
    void run(async () => {
      await request('/api/themes/' + id, { method: 'DELETE' })
      const next = { ...themes }
      delete next[id]
      onThemes(next)
      apply('rein')
    })
  }
  function cards(keys: string[]) {
    return (
      <div className="theme-grid">
        {keys.map((key) => {
          const colors = all[key][mode]
          return (
            <Button
              key={key}
              variant="outline"
              aria-pressed={key === id}
              onClick={() => apply(key)}
            >
              <span
                className="theme-sample"
                style={{ background: colors.background, borderLeftColor: colors.sidebar }}
              >
                <i style={{ background: colors.primary }} />
                <i style={{ background: colors.accent }} />
              </span>
              <span>{all[key].name}</span>
            </Button>
          )
        })}
      </div>
    )
  }
  return (
    <div className="appearance-settings">
      <div className="theme-actions">
        {['跟随系统', '浅色', '深色'].map((label) => (
          <Button
            key={label}
            variant={value.appearance === label ? 'default' : 'outline'}
            aria-pressed={value.appearance === label}
            onClick={() => update({ ...value, appearance: label })}
          >
            {label}
          </Button>
        ))}
      </div>
      {error && <p role="alert">{error}</p>}
      {!draft ? (
        <>
          <h3>内置主题</h3>
          {cards(Object.keys(builtins).filter((k) => !editorThemes.includes(k)))}
          <details>
            <summary>更多配色</summary>
            {cards(editorThemes)}
          </details>
          <h3>我的主题</h3>
          {cards(Object.keys(themes))}
          <div className="theme-actions">
            <Button
              variant="outline"
              onClick={() => {
                setEditId('')
                edit({ ...selected, name: selected.name + ' 副本' })
              }}
            >
              复制为我的主题
            </Button>
            <Button
              variant="outline"
              onClick={() => {
                setEditId('')
                edit({ ...builtins.rein, name: '新主题' })
              }}
            >
              新建主题
            </Button>
            <Button variant="outline" onClick={exportTheme}>
              导出主题
            </Button>
            {Object.hasOwn(themes, id) && (
              <>
                <Button
                  variant="outline"
                  onClick={() => {
                    setEditId(id)
                    edit(selected)
                  }}
                >
                  编辑
                </Button>
                <Button
                  variant="outline"
                  disabled={busy}
                  onClick={() => (confirmDelete ? remove() : setConfirmDelete(true))}
                >
                  {confirmDelete ? '确认删除' : '删除'}
                </Button>
                {confirmDelete && (
                  <Button variant="ghost" onClick={() => setConfirmDelete(false)}>
                    取消
                  </Button>
                )}
              </>
            )}
          </div>
        </>
      ) : (
        <>
          <fieldset className="theme-editor" disabled={busy}>
            <label>
              主题名称
              <input
                value={selected.name}
                maxLength={64}
                onChange={(e) => edit({ ...selected, name: e.target.value })}
              />
            </label>
            <h3>{mode === 'light' ? '浅色' : '深色'}配色</h3>
            <div className="theme-colors">
              {(Object.keys(labels) as (keyof Colors)[]).map((k) => (
                <div key={k}>
                  {labels[k]}
                  <input
                    type="color"
                    aria-label={labels[k]}
                    value={p[k]}
                    onChange={(e) => change({ [k]: e.target.value })}
                  />
                  <input
                    key={p[k]}
                    aria-label={labels[k] + '色值'}
                    defaultValue={p[k]}
                    spellCheck={false}
                    maxLength={7}
                    pattern="#?[0-9a-fA-F]{6}"
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') e.currentTarget.blur()
                    }}
                    onBlur={(e) => {
                      const raw = e.currentTarget.value
                      if (/^#?[0-9a-f]{6}$/i.test(raw))
                        change({ [k]: '#' + raw.replace('#', '').toUpperCase() })
                      else e.currentTarget.value = p[k]
                    }}
                  />
                </div>
              ))}
            </div>
            <label>
              侧栏装饰
              <input
                type="file"
                accept="image/png,image/svg+xml"
                disabled={busy}
                onChange={(e) => {
                  const file = e.target.files?.[0]
                  e.target.value = ''
                  if (file)
                    void run(async () => {
                      const image = await importImage(file)
                      change({
                        decoration: {
                          image,
                          opacity: 35,
                          size: 50,
                          position: 'center',
                          tint: 'original',
                        },
                      })
                    })
                }}
              />
            </label>
            {decor && (
              <div className="theme-actions">
                <label>
                  不透明度
                  <input
                    type="range"
                    value={decor.opacity}
                    onChange={(e) => decorate({ opacity: +e.target.value })}
                  />
                </label>
                <label>
                  尺寸
                  <input
                    type="range"
                    min="1"
                    value={decor.size}
                    onChange={(e) => decorate({ size: +e.target.value })}
                  />
                </label>
                <Select
                  size="small"
                  inputProps={{ 'aria-label': '位置' }}
                  value={decor.position}
                  onChange={(e) => decorate({ position: e.target.value as Decoration['position'] })}
                >
                  <MenuItem value="top">顶部</MenuItem>
                  <MenuItem value="center">居中</MenuItem>
                  <MenuItem value="bottom">底部</MenuItem>
                </Select>
                <Select
                  size="small"
                  inputProps={{ 'aria-label': '着色' }}
                  value={decor.tint}
                  onChange={(e) => decorate({ tint: e.target.value as Decoration['tint'] })}
                >
                  <MenuItem value="original">保留原色</MenuItem>
                  <MenuItem value="primary">主色</MenuItem>
                  <MenuItem value="accent">强调色</MenuItem>
                </Select>
                <Button variant="ghost" onClick={() => change({ decoration: undefined })}>
                  移除图片
                </Button>
              </div>
            )}
            <div className="theme-actions">
              <Button disabled={busy || !selected.name.trim()} onClick={save}>
                保存主题
              </Button>
              <Button variant="outline" disabled={busy} onClick={() => edit(null)}>
                取消
              </Button>
            </div>
          </fieldset>
        </>
      )}
    </div>
  )
}
