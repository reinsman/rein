import { Palette } from 'lucide-react'
import { AppearanceSettings } from './AppearanceSettings'
import type { Appearance, Mode } from '../appearance'
import { ShortcutSettings } from './ShortcutSettings'
import type { Bindings } from '../shortcuts'
import { useEffect, useState } from 'react'
import {
  Alert,
  Button,
  ButtonBase,
  Dialog,
  DialogTitle,
  ListItemButton,
  MenuItem,
  Select,
} from '@mui/material'
import type { ReactNode } from 'react'
import type { Preferences } from '../services/preferences'
import { request as localRequest } from '../services/localService'
import { reinService } from '../services/reinService'
import { Action, Icon } from './shared'
import { WorkflowSettings } from './WorkflowSettings'
import { OpenVikingSettings } from './OpenVikingSettings'
import { DecisionSettings } from './DecisionSettings'
import { AgentTypeDefaultsSettings } from './AgentTypeDefaultsSettings'

const memoryCategory = {
  name: '记忆',
  icon: 'flow',
  description: '管理所有 Agent 共用的记忆存储连接。',
}
const decisionCategory = {
  name: '决策',
  icon: 'decision',
  description: '配置系统决策判定服务连接。',
}
const notificationCategory = {
  name: '通知',
  icon: 'notify',
  description: '选择希望收到提醒的任务事件。',
}
const dataCategory = {
  name: '数据与隐私',
  icon: 'shield',
  description: '管理本机记录与 Agent 记忆。',
}
const generalCategory = { name: '通用', icon: 'tune', description: '偏好设置适用于此设备。' }
const cliCategory = {
  name: '命令行工具',
  icon: 'code',
  description: '安装后，可在终端运行 rein --help 查看可用命令。',
}
const shortcutsCategory = { name: '快捷键', icon: 'keyboard', description: '' }
const agentCategory = {
  name: 'Agent 配置',
  icon: 'flow',
  description: '为每种 Agent 类型配置启动参数、模型参数、思考强度、权限模式和绕过沙箱策略。',
}
const roleCategory = {
  name: 'Agent 角色',
  icon: 'computer',
  description: '分配 Agent 角色并设置 Todo 自动领取。',
}
type CliStatus = 'installed' | 'missing' | 'conflict' | 'broken'
type CliInfo = { status: CliStatus; target: string | null; readOnly: boolean }
type CliAction = 'status' | 'install' | 'reinstall' | 'uninstall'
const cliLink = (
  window as Window & {
    __REIN_CLI_LINK__?: (action: CliAction) => Promise<CliInfo>
  }
).__REIN_CLI_LINK__

const cliStatusText: Record<CliStatus, string> = {
  installed: '已安装 ✓',
  missing: '未安装',
  conflict: '路径已占用',
  broken: '链接已失效',
}

type DaemonStatus = { type: 'status'; pid: number; console_url: string }

function DaemonSettings() {
  const [daemon, setDaemon] = useState<DaemonStatus | null>()
  const [feedback, setFeedback] = useState('')
  useEffect(() => {
    let active = true
    async function check() {
      const result = await localRequest<DaemonStatus>('/api/daemon', {
        cache: 'no-store',
        signal: AbortSignal.timeout(3000),
      }).catch(() => null)
      if (active) setDaemon(result?.type === 'status' && result.console_url ? result : null)
    }
    void check()
    const interval = window.setInterval(check, 5000)
    return () => {
      active = false
      window.clearInterval(interval)
    }
  }, [])
  useEffect(() => {
    if (!feedback) return
    const timer = window.setTimeout(() => setFeedback(''), 2500)
    return () => window.clearTimeout(timer)
  }, [feedback])
  async function copyAddress() {
    if (!daemon) return
    try {
      await navigator.clipboard.writeText(daemon.console_url)
      setFeedback('已复制')
    } catch {
      setFeedback('请手动复制地址')
    }
  }
  return (
    <>
      <Row
        label="reind 后台服务"
        description={daemon ? `进程 ID  ${daemon.pid}` : '每 5 秒自动检查一次'}
      >
        <span role="status">
          {daemon === undefined ? '检查中…' : daemon ? '运行中' : '无法连接'}
        </span>
      </Row>
      {daemon && (
        <Row
          label="监听地址"
          description={
            <code style={{ userSelect: 'text', WebkitUserSelect: 'text' }}>
              {daemon.console_url}
            </code>
          }
        >
          <Button onClick={() => void copyAddress()}>{feedback || '复制地址'}</Button>
        </Row>
      )}
    </>
  )
}

function CliSettings() {
  const [info, setInfo] = useState<CliInfo>()
  const state = info?.status
  const [busy, setBusy] = useState(true)
  const [error, setError] = useState('')
  function onError(reason: unknown) {
    setError(String(reason))
    setInfo(undefined)
  }
  function request(action: CliAction) {
    setBusy(true)
    setError('')
    void cliLink?.(action)
      .then(setInfo, onError)
      .finally(() => setBusy(false))
  }
  useEffect(() => {
    void cliLink?.('status')
      .then(setInfo, onError)
      .finally(() => setBusy(false))
  }, [])
  const installed = state === 'installed'
  return (
    <>
      <DaemonSettings />
      <Row label="rein CLI" description="/usr/local/bin/rein">
        <span role="status">{busy ? '处理中…' : state ? cliStatusText[state] : '操作失败'}</span>
      </Row>
      {info?.target && (
        <div className="setting-row">
          <div>
            <label>链接目标</label>
            <p style={{ overflowWrap: 'anywhere' }}>{info.target}</p>
          </div>
        </div>
      )}
      {info?.readOnly ? (
        <Row
          label={import.meta.env.DEV ? '开发模式 · 只读' : '只读模式'}
          description="如需安装或卸载命令，请从 /Applications/Rein.app 启动 Rein。"
        >
          <Button disabled={busy} onClick={() => request('status')}>
            重新检查
          </Button>
        </Row>
      ) : state === 'conflict' || state === 'broken' ? (
        <Alert severity="warning">此路径已有其他文件或链接，Rein 不会覆盖它。</Alert>
      ) : state ? (
        <Row
          label="管理命令"
          description="仅修改软链接，不更改 Shell 配置。系统可能会要求管理员授权。"
        >
          <Button disabled={busy} onClick={() => request(installed ? 'reinstall' : 'install')}>
            {installed ? '重新安装' : '安装'}
          </Button>
          {installed && (
            <Button color="error" disabled={busy} onClick={() => request('uninstall')}>
              卸载
            </Button>
          )}
        </Row>
      ) : null}
      {error && <Alert severity="error">{error}</Alert>}
      {(error || (!info?.readOnly && (state === 'conflict' || state === 'broken'))) && (
        <Button disabled={busy} onClick={() => request('status')}>
          重新检查
        </Button>
      )}
    </>
  )
}

const appearanceCategory = {
  name: '外观',
  icon: Palette,
  description: '主题和明暗模式分别设置。复制内置主题后可以修改配色和侧栏装饰。',
}
const categories = [
  generalCategory,
  appearanceCategory,
  shortcutsCategory,
  agentCategory,
  roleCategory,
  memoryCategory,
  decisionCategory,
  notificationCategory,
  dataCategory,
  ...(cliLink ? [cliCategory] : []),
]
export function Row({
  label,
  description,
  children,
}: {
  label: string
  description: ReactNode
  children: ReactNode
}) {
  return (
    <div className="setting-row">
      <div>
        <label>{label}</label>
        <p>{description}</p>
      </div>
      <div className="setting-control">{children}</div>
    </div>
  )
}
interface Props {
  mode: Mode
  themes: Record<string, Appearance>
  onThemes: (themes: Record<string, Appearance>) => void
  preview: (theme: Appearance | null) => void
  destination?: 'general' | 'shortcuts'
  bindings: Bindings
  bindingsSaved: boolean
  onBindingsChange: (next: Bindings) => void
  open: boolean
  onClose: () => void
  value: Preferences
  onChange: (value: Preferences) => boolean
  notify: (text: string) => void
}
export function Settings({
  mode,
  themes,
  onThemes,
  preview,
  destination,
  bindings,
  bindingsSaved,
  onBindingsChange,
  open,
  onClose,
  value,
  onChange,
  notify,
}: Props) {
  const [activeCategory, setCategory] = useState<(typeof categories)[number]>(generalCategory)
  useEffect(() => {
    if (!open || activeCategory !== appearanceCategory) preview(null)
  }, [open, activeCategory, preview])
  const [status, setStatus] = useState('更改自动保存')
  const [hasDraft, setHasDraft] = useState(false)
  const [showDraftWarning, setShowDraftWarning] = useState(false)
  const [permission, setPermission] = useState<NotificationPermission | 'unsupported'>(() =>
    typeof Notification === 'undefined' ? 'unsupported' : Notification.permission,
  )
  const [maintenance, setMaintenance] = useState<{
    data_dir: string
    db_size_bytes: number
    log_size_bytes: number
  } | null>(null)
  const [pruning, setPruning] = useState(false)
  const agentTypeSettings = activeCategory === agentCategory
  const memorySettings = activeCategory === memoryCategory
  const decisionSettings = activeCategory === decisionCategory
  useEffect(() => {
    if (!open || activeCategory !== dataCategory) return
    let active = true
    void reinService
      .maintenanceInfo()
      .then((info) => {
        if (active) setMaintenance(info)
      })
      .catch(() => {})
    return () => {
      active = false
    }
  }, [open, activeCategory])
  function updateDraft(dirty: boolean) {
    setHasDraft(dirty)
    if (!dirty) setShowDraftWarning(false)
  }
  function close() {
    if (hasDraft) setShowDraftWarning(true)
    else onClose()
  }
  function update<K extends keyof Preferences>(key: K, next: Preferences[K]) {
    const ok = onChange({ ...value, [key]: next })
    setStatus(ok ? '更改已保存到此设备' : '当前浏览器无法保存，设置仅本次有效')
    notify(ok ? '配置已保存' : '配置已应用，本地存储不可用')
  }
  function select(key: keyof Preferences, label: string, options: string[]) {
    return (
      <Select
        value={String(value[key])}
        onChange={(e) => update(key, e.target.value as never)}
        inputProps={{ 'aria-label': label }}
        className="setting-select"
      >
        {options.map((option) => (
          <MenuItem key={option} value={option}>
            {option}
          </MenuItem>
        ))}
      </Select>
    )
  }
  function toggle(key: keyof Preferences, label: string) {
    return (
      <ButtonBase
        role="switch"
        aria-label={label}
        aria-checked={Boolean(value[key])}
        className="setting-switch"
        onClick={() => update(key, !value[key] as never)}
      >
        <img src={`/icons/switch-MuiSwitchSmall${value[key] ? 'On' : 'Off'}.svg`} alt="" />
      </ButtonBase>
    )
  }
  async function exportData() {
    const blob = new Blob([await reinService.exportData()], { type: 'application/json' })
    const url = URL.createObjectURL(blob)
    const a = document.createElement('a')
    a.href = url
    a.download = 'rein-local-data.json'
    a.click()
    URL.revokeObjectURL(url)
    notify('本机数据已导出')
  }
  async function requestDesktopNotification() {
    if (typeof Notification === 'undefined') {
      notify('当前浏览器不支持桌面通知')
      return
    }
    const result = await Notification.requestPermission()
    setPermission(result)
    notify(
      result === 'granted'
        ? '已开启浏览器桌面通知'
        : result === 'denied'
          ? '浏览器通知权限已被拒绝，请在浏览器地址栏设置中允许'
          : '未授予桌面通知权限',
    )
  }
  async function pruneHistory() {
    const days = Number.parseInt(value.retention, 10) || 30
    if (!window.confirm(`确定清理超过 ${days} 天的已结束运行记录、事件和审计日志吗？`)) return
    setPruning(true)
    try {
      const result = await reinService.pruneHistory(days)
      const info = await reinService.maintenanceInfo().catch(() => null)
      if (info) setMaintenance(info)
      notify(
        `已清理 ${result.deleted_runs} 条运行记录、${result.deleted_events} 条事件、${result.deleted_audit} 条审计日志`,
      )
    } catch (error) {
      notify(error instanceof Error ? error.message : '清理历史记录失败')
    } finally {
      setPruning(false)
    }
  }
  const formatBytes = (bytes: number) =>
    bytes >= 1024 * 1024
      ? `${(bytes / (1024 * 1024)).toFixed(1)} MiB`
      : `${(bytes / 1024).toFixed(1)} KiB`
  return (
    <>
      <Dialog
        open={open}
        onClose={close}
        maxWidth={false}
        className="settings-dialog"
        slotProps={{
          transition: {
            onEnter: () => {
              if (destination)
                setCategory(destination === 'shortcuts' ? shortcutsCategory : generalCategory)
            },
          },
          paper: {
            sx: {
              width: 1040,
              maxWidth: 'calc(100vw - 32px)',
              height: 720,
              maxHeight: 'calc(100dvh - 32px)',
              margin: 2,
            },
          },
        }}
      >
        <DialogTitle className="settings-title">
          配置
          <Action label="关闭配置" icon="close" onClick={close} />
        </DialogTitle>
        <div className="settings-body">
          <nav className="settings-nav" aria-label="配置分类">
            {categories.map((item) => (
              <ListItemButton
                selected={activeCategory === item}
                key={item.name}
                onClick={() => {
                  if (item === activeCategory) return
                  if (hasDraft) setShowDraftWarning(true)
                  else setCategory(item)
                }}
              >
                <Icon name={item.icon} />
                {item.name}
              </ListItemButton>
            ))}
            <span className="spacer" />
            <small>Rein · 本机配置</small>
          </nav>
          {activeCategory === shortcutsCategory ? (
            <ShortcutSettings
              bindings={bindings}
              saved={bindingsSaved}
              onChange={onBindingsChange}
            />
          ) : (
            <section
              className={`settings-content${agentTypeSettings || memorySettings || decisionSettings ? ' agent-memory-settings openviking-settings' : ''}`}
              aria-label={activeCategory.name}
            >
              <h2>{activeCategory.name}</h2>
              <p className="settings-description">{activeCategory.description}</p>
              {showDraftWarning && <Alert severity="warning">请先保存或放弃修改。</Alert>}
              <div className="settings-fields">
                {open && activeCategory === appearanceCategory && (
                  <AppearanceSettings
                    mode={mode}
                    value={value}
                    update={onChange}
                    themes={themes}
                    onThemes={onThemes}
                    preview={(theme) => {
                      preview(theme)
                      updateDraft(!!theme)
                    }}
                  />
                )}
                {activeCategory === cliCategory && <CliSettings />}
                {activeCategory === generalCategory && (
                  <>
                    <Row label="语言" description="界面显示语言。">
                      {select('language', '语言', ['简体中文'])}
                    </Row>
                    <Row label="界面字号" description="适合开发人员的紧凑排版。">
                      {select('fontSize', '界面字号', ['13 px · 紧凑', '14 px · 标准'])}
                    </Row>
                    <Row label="发送消息" description="Shift + Enter 始终换行。">
                      {select('sendMode', '发送消息方式', ['Enter 发送', 'Ctrl / ⌘ + Enter 发送'])}
                    </Row>
                  </>
                )}
                {agentTypeSettings && (
                  <AgentTypeDefaultsSettings notify={notify} onDirty={updateDraft} />
                )}
                {activeCategory === roleCategory && <WorkflowSettings notify={notify} />}
                {memorySettings && <OpenVikingSettings notify={notify} onDirty={updateDraft} />}
                {decisionSettings && <DecisionSettings notify={notify} onDirty={updateDraft} />}
                {activeCategory === notificationCategory && (
                  <>
                    <Row label="需要你回复" description="Agent 等待确认或补充信息时提醒。">
                      {toggle('replyNotification', '需要你回复')}
                    </Row>
                    <Row label="任务完成" description="任务执行结束并可查看结果时提醒。">
                      {toggle('doneNotification', '任务完成')}
                    </Row>
                    <Row label="任务异常" description="失败或意外中断时提醒。">
                      {toggle('errorNotification', '任务异常')}
                    </Row>
                    <Row label="提示音" description="通知到达时播放声音。">
                      {toggle('sound', '提示音')}
                    </Row>
                    <Row
                      label="浏览器通知"
                      description={
                        permission === 'granted'
                          ? '已授予桌面通知权限，任务需要回复、完成或异常时会推送提醒。'
                          : permission === 'denied'
                            ? '桌面通知权限已被浏览器拒绝，请在站点设置中重新允许。'
                            : '授权后可在任务等待审批/输入、完成或异常时发送系统通知。'
                      }
                    >
                      <Button
                        variant="outlined"
                        disabled={permission === 'granted' || permission === 'unsupported'}
                        onClick={() => void requestDesktopNotification()}
                      >
                        {permission === 'granted'
                          ? '已允许桌面通知'
                          : permission === 'unsupported'
                            ? '浏览器不支持'
                            : '允许桌面通知'}
                      </Button>
                    </Row>
                  </>
                )}
                {activeCategory === dataCategory && (
                  <>
                    <Row
                      label="操作日志保留时间"
                      description="选择清理已结束运行记录、事件与审计日志的保留天数。"
                    >
                      {select('retention', '操作日志保留时间', ['7 天', '30 天', '90 天'])}
                    </Row>
                    <Row label="导出数据" description="导出当前本机的项目、需求、Spec 和任务快照。">
                      <Button variant="outlined" onClick={() => void exportData()}>
                        导出
                      </Button>
                    </Row>
                    <Row
                      label="本地数据目录"
                      description={
                        maintenance
                          ? `SQLite ${formatBytes(maintenance.db_size_bytes)} · 日志 ${formatBytes(maintenance.log_size_bytes)}`
                          : '正在读取本机数据目录…'
                      }
                    >
                      <code className="skill-default-path">
                        {maintenance?.data_dir ?? '~/.reind'}
                      </code>
                    </Row>
                    <Row
                      label="清理过期记录"
                      description={`删除超过 ${value.retention} 的已结束运行记录、执行事件和审计日志。`}
                    >
                      <Button
                        variant="outlined"
                        disabled={pruning}
                        onClick={() => void pruneHistory()}
                      >
                        {pruning ? '正在清理…' : '立即清理'}
                      </Button>
                    </Row>
                  </>
                )}
              </div>
              {!agentTypeSettings &&
                !memorySettings &&
                !decisionSettings &&
                activeCategory !== cliCategory &&
                activeCategory !== appearanceCategory && (
                  <div className="settings-status" role="status">
                    <Icon name="save" size={14} />
                    <span>{activeCategory === roleCategory ? '角色配置需点击保存' : status}</span>
                  </div>
                )}
            </section>
          )}
        </div>
      </Dialog>
    </>
  )
}
