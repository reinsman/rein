import { useEffect, useState } from 'react'
import {
  Alert,
  Button,
  ButtonBase,
  Dialog,
  DialogTitle,
  ListItemButton,
  Select,
} from '@mui/material'
import type { ReactNode } from 'react'
import type { Preferences } from '../services/preferences'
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
const categories = [
  { name: '通用', icon: 'tune', description: '偏好设置适用于此设备。' },
  {
    name: 'Agent 配置',
    icon: 'flow',
    description: '配置每种 Agent 类型新建会话时的默认模型、权限模式与绕过沙箱策略。',
  },
  { name: 'Agent 角色', icon: 'computer', description: '分配 Agent 角色并设置 Todo 自动领取。' },
  memoryCategory,
  decisionCategory,
  notificationCategory,
  dataCategory,
]
export function Row({
  label,
  description,
  children,
}: {
  label: string
  description: string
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
  open: boolean
  onClose: () => void
  value: Preferences
  onChange: (value: Preferences) => boolean
  notify: (text: string) => void
}
export function Settings({ open, onClose, value, onChange, notify }: Props) {
  const [category, setCategory] = useState(0)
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
  const activeCategory = categories[category]
  const agentTypeSettings = category === 1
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
        native
        value={String(value[key])}
        onChange={(e) => update(key, e.target.value as never)}
        inputProps={{ 'aria-label': label }}
        className="setting-select"
      >
        {options.map((option) => (
          <option key={option}>{option}</option>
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
            {categories.map((item, i) => (
              <ListItemButton
                selected={category === i}
                key={item.name}
                onClick={() => {
                  if (i === category) return
                  if (hasDraft) setShowDraftWarning(true)
                  else setCategory(i)
                }}
              >
                <Icon name={item.icon} />
                {item.name}
              </ListItemButton>
            ))}
            <span className="spacer" />
            <small>Rein · 本机配置</small>
          </nav>
          <section
            className={`settings-content${agentTypeSettings || memorySettings || decisionSettings ? ' agent-memory-settings openviking-settings' : ''}`}
            aria-label={activeCategory.name}
          >
            <h2>{activeCategory.name}</h2>
            <p className="settings-description">{activeCategory.description}</p>
            {showDraftWarning && <Alert severity="warning">请先保存或放弃修改。</Alert>}
            <div className="settings-fields">
              {category === 0 && (
                <>
                  <Row label="外观" description="选择界面配色。">
                    {select('appearance', '外观', ['浅色'])}
                  </Row>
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
              {category === 2 && <WorkflowSettings notify={notify} />}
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
            {!agentTypeSettings && !memorySettings && !decisionSettings && (
              <div className="settings-status" role="status">
                <Icon name="save" size={14} />
                <span>
                  {category === 2 ? '角色配置需点击保存' : status}
                </span>
              </div>
            )}
          </section>
        </div>
      </Dialog>
    </>
  )
}
