import { useEffect, useRef, useState } from 'react'
import {
  Alert,
  Button,
  ButtonBase,
  Dialog,
  DialogTitle,
  ListItemButton,
  MenuItem,
  Select,
  TextField,
} from '@mui/material'
import { Ban, Database } from 'lucide-react'
import type { Agent, AgentConfiguration } from '../types'
import type { AgentPermissions, AgentSkills } from '../localTypes'
import {
  agentConfigService,
  permissionLabels,
} from '../services/agentConfigService'
import {
  agentTypeDefaultsService,
  type AgentTypeDefault,
} from '../services/agentTypeDefaults'
import { reinService } from '../services/reinService'
import { AgentQuotaPanel } from './UsageIndicator'
import { localService } from '../services/localService'
import { acpConfig } from '../services/acpConfig'
import { preferencesService } from '../services/preferences'
import { Row } from './Settings'
import { Action, Icon } from './shared'

const personalizationCategory = {
  name: '个性化设置',
  icon: 'tune',
  description: '设置此 Agent 的回复风格或个人偏好。保存后的修改只对新会话生效。',
}
const memoryCategory = {
  name: '记忆',
  icon: 'flow',
  description: '设置此 Agent 的记忆来源、搜索路径和同步。',
}
const categories = [
  { name: '基本设置', icon: 'settings', description: '设置此 Agent 的身份与 ACP 启动类型。' },
  {
    name: '权限配置',
    icon: 'shield',
    description: '配置 ACP 权限审批与只读策略。',
  },
  {
    name: '模型与思考',
    icon: 'flow',
    description: '设置新会话默认模型、思考强度与模式。',
  },
  { name: 'SKILL 配置', icon: 'doc', description: '查看和更新 Rein 内置技能。' },
  { name: '本地配置', icon: 'computer', description: '配置工作目录、ACP 启动命令和环境变量。' },
  memoryCategory,
  personalizationCategory,
]
export function AgentSettings({
  agent,
  onClose,
  onSaved,
  onDeleted,
}: {
  agent?: Agent
  onClose: () => void
  onSaved: (agent: Agent) => void
  onDeleted?: (name: string) => void
}) {
  const creating = !agent
  const [online, setOnline] = useState(Boolean(agent?.online))
  const [toggling, setToggling] = useState(false)
  const [removing, setRemoving] = useState(false)
  const [legacyPersonalization] = useState(() =>
    agent && agent.personalization === undefined
      ? preferencesService.legacyAgentPersonalization(agent.id)
      : undefined,
  )
  const [value, setValue] = useState<AgentConfiguration>(() => ({
    ...agentConfigService.get(agent),
    personalization: agent?.personalization ?? legacyPersonalization,
  }))
  const [category, setCategory] = useState(0)
  const [dirty, setDirty] = useState(false)
  const hasChanges = dirty || legacyPersonalization !== undefined
  const activeCategory = categories[category]
  const [error, setError] = useState('')
  const [probe, setProbe] = useState('')
  const [saving, setSaving] = useState(false)
  const [discarding, setDiscarding] = useState(false)
  const [skills, setSkills] = useState<AgentSkills | null>(agent?.skills ?? null)
  const [skillError, setSkillError] = useState('')
  const [loadingSkills, setLoadingSkills] = useState(false)
  const [installing, setInstalling] = useState(false)
  const [typeDefaults, setTypeDefaults] = useState<Record<string, AgentTypeDefault>>({})
  const navRef = useRef<HTMLElement>(null)
  const typeDefault = typeDefaults[value.provider.trim().toLowerCase()]
  useEffect(() => {
    const controller = new AbortController()
    void agentTypeDefaultsService
      .get(controller.signal)
      .then((res) => {
        if (!controller.signal.aborted) setTypeDefaults(res.defaults)
      })
      .catch(() => {})
    return () => controller.abort()
  }, [])
  const openViking = value.memory?.provider === 'openviking' ? value.memory : undefined
  const defaultMemoryPath = `viking://user/default/peers/${value.name.trim() || '{Agent 名称}'}`
  const savedMemory = agent?.memory?.provider === 'openviking' ? agent.memory : undefined
  useEffect(() => {
    const nav = navRef.current
    if (!nav) return
    const reveal = () => {
      if (nav.scrollWidth > nav.clientWidth)
        nav.querySelector('.Mui-selected')?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
    }
    const observer = new ResizeObserver(reveal)
    observer.observe(nav)
    reveal()
    return () => observer.disconnect()
  }, [category])

  function update(patch: Partial<AgentConfiguration>) {
    setValue((previous) => ({ ...previous, ...patch }))
    setDirty(true)
    setDiscarding(false)
    setError('')
  }
  async function save() {
    setSaving(true)
    setError('')
    try {
      const configuration = {
        ...value,
        name: value.name.trim(),
        model: value.model?.trim() || null,
      }
      const saved = await reinService.saveAgent(configuration, agent?.id)
      if (agent && legacyPersonalization !== undefined)
        preferencesService.clearLegacyAgentPersonalization(agent.id, legacyPersonalization)
      onSaved(saved)
      onClose()
    } catch (err) {
      setError((err as Error).message)
    } finally {
      setSaving(false)
    }
  }
  function close() {
    if (saving || installing) return
    if (dirty) setDiscarding(true)
    else onClose()
  }
  async function refreshSkills(install = false) {
    if (!agent) return
    setSkillError('')
    if (install) setInstalling(true)
    else setLoadingSkills(true)
    try {
      setSkills(
        await (install ? localService.installReinSpec(agent.id) : localService.skills(agent.id)),
      )
    } catch (err) {
      setSkillError((err as Error).message)
    } finally {
      setLoadingSkills(false)
      setInstalling(false)
    }
  }
  function input(
    key: 'name' | 'model' | 'directory' | 'command' | 'provider' | 'mode' | 'read_only_mode' | 'reasoning_effort',
    label: string,
    placeholder?: string,
  ) {
    return (
      <TextField
        fullWidth
        value={value[key] ?? ''}
        placeholder={placeholder}
        disabled={saving || (key === 'name' && !creating)}
        onChange={(e) => update({ [key]: e.target.value || (['name', 'provider', 'command'].includes(key) ? '' : null) })}
        slotProps={{ htmlInput: { 'aria-label': label, maxLength: 2000 } }}
      />
    )
  }
  function select(
    label: string,
    current: string,
    options: string[][],
    change: (next: string) => void,
  ) {
    return (
      <Select
        fullWidth
        displayEmpty
        value={current}
        disabled={saving}
        inputProps={{ 'aria-label': label }}
        onChange={(e) => change(String(e.target.value))}
      >
        {options.map(([id, name]) => (
          <MenuItem key={id} value={id}>
            {name}
          </MenuItem>
        ))}
      </Select>
    )
  }

  return (
    <Dialog
      open
      onClose={close}
      maxWidth={false}
      className="settings-dialog agent-config-dialog"
      aria-labelledby="agent-settings-title"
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
      <DialogTitle className="settings-title" id="agent-settings-title">
        <span>{creating ? '新建 Agent' : `Agent 设置 · ${agent.name}`}</span>
        <Action
          label={creating ? '关闭新建 Agent' : '关闭 Agent 设置'}
          icon="close"
          onClick={close}
        />
      </DialogTitle>
      <div className="settings-body">
        <nav className="settings-nav" aria-label="Agent 配置分类" ref={navRef}>
          {(creating ? categories.slice(0, -1) : categories).map((item, i) => (
            <ListItemButton
              component="button"
              key={item.name}
              selected={category === i}
              aria-current={category === i ? 'true' : undefined}
              onClick={() => setCategory(i)}
            >
              <Icon name={item.icon} />
              {item.name}
            </ListItemButton>
          ))}
          <span className="spacer" />
          <small>
            {creating ? '新建 Agent' : agent.name} · {value.provider || 'ACP'}
          </small>
        </nav>
        <section
          className={`settings-content${activeCategory === memoryCategory ? ' agent-memory-settings' : ''}`}
          aria-label={activeCategory.name}
        >
          <h2 id="agent-settings-category">{activeCategory.name}</h2>
          <p className="settings-description" id="agent-settings-description">
            {activeCategory.description}
          </p>
          {error && (
            <Alert severity="error" className="agent-config-error">
              {error}
            </Alert>
          )}
          <div className="settings-fields">
            {category === 0 && (
              <>
                <Row
                  label="名称"
                  description={
                    creating
                      ? '1–64 个字母、数字、短横线或下划线。'
                      : '名称关联对话与任务历史，创建后保持不变。'
                  }
                >
                  {input('name', '名称')}
                </Row>
                <Row label="Agent 类型" description="可选的展示标签，例如 codex、pi、antigravity 或其他 ACP Agent。">
                  {input('provider', 'Agent 类型')}
                </Row>
                {!creating && agent && (
                  <>
                    <Row
                      label="在线状态"
                      description="上线后接受新消息与任务调度；下线需等待当前执行结束。"
                    >
                      <ButtonBase
                        role="switch"
                        aria-label="切换 Agent 在线状态"
                        aria-checked={online}
                        className="setting-switch"
                        disabled={saving || toggling || removing}
                        onClick={async () => {
                          setToggling(true)
                          setError('')
                          try {
                            await reinService.setAgentAvailability(agent.name, !online)
                            setOnline(!online)
                          } catch (failure) {
                            setError(failure instanceof Error ? failure.message : '更新状态失败')
                          } finally {
                            setToggling(false)
                          }
                        }}
                      >
                        <img
                          src={`/icons/switch-MuiSwitchSmall${online ? 'On' : 'Off'}.svg`}
                          alt=""
                        />
                      </ButtonBase>
                    </Row>
                    <AgentQuotaPanel key={agent.id} agentName={agent.id} />
                    <Row
                      label="删除 Agent"
                      description="仅移除配置，保留历史对话记录；执行中或担任主 Agent 时需先解除。"
                    >
                      <Button
                        variant="outlined"
                        color="error"
                        disabled={saving || toggling || removing}
                        onClick={async () => {
                          if (!window.confirm(`确定删除 Agent「${agent.name}」吗？历史对话会保留。`))
                            return
                          setRemoving(true)
                          setError('')
                          try {
                            await reinService.removeAgent(agent.name)
                            onDeleted?.(agent.name)
                            onClose()
                          } catch (failure) {
                            setError(failure instanceof Error ? failure.message : '删除 Agent 失败')
                          } finally {
                            setRemoving(false)
                          }
                        }}
                      >
                        {removing ? '正在删除…' : '删除 Agent'}
                      </Button>
                    </Row>
                  </>
                )}
              </>
            )}
            {category === 1 && (
              <>
                <Row
                  label="审批策略"
                  description={
                    typeDefault?.permissions
                      ? `默认继承「${value.provider.trim()}」类型配置（${permissionLabels[typeDefault.permissions]}），可在此单独覆盖。`
                      : '处理 ACP Agent 发出的权限请求；未指定时继承系统 Agent 类型默认策略。'
                  }
                >
                  {select(
                    '审批策略',
                    value.permissions ?? '',
                    [
                      [
                        '',
                        typeDefault?.permissions
                          ? `继承类型默认（${permissionLabels[typeDefault.permissions]}）`
                          : '继承类型默认（请求审批）',
                      ],
                      ...Object.entries(permissionLabels),
                    ],
                    (permissions) =>
                      update({ permissions: (permissions || null) as AgentPermissions | null }),
                  )}
                </Row>
                {(value.permissions === 'read_only' ||
                  (!value.permissions && typeDefault?.permissions === 'read_only') ||
                  Boolean(value.read_only_mode)) && (
                  <Row
                    label="只读模式 ID"
                    description="仅当底层 ACP Agent 的原生只读模式 ID 不是 read-only 时填写（一般留空即可）。"
                  >
                    {input('read_only_mode', '只读模式 ID', 'read-only')}
                  </Row>
                )}
              </>
            )}
            {category === 2 && (
              <>
                <Row
                  label="默认模型"
                  description={
                    typeDefault?.model
                      ? `留空继承类型默认：${typeDefault.model}`
                      : '留空使用类型默认或 Agent CLI 配置。'
                  }
                >
                  {input('model', '模型覆盖', typeDefault?.model ?? undefined)}
                </Row>
                <Row
                  label="默认思考强度"
                  description={
                    typeDefault?.reasoning_effort
                      ? `留空继承类型默认：${typeDefault.reasoning_effort}`
                      : '使用 ACP 协商的值 ID。'
                  }
                >
                  {input('reasoning_effort', '思考强度', typeDefault?.reasoning_effort ?? undefined)}
                </Row>
                <Row
                  label="默认模式"
                  description={
                    typeDefault?.mode
                      ? `留空继承类型默认：${typeDefault.mode}`
                      : '使用 ACP 协商的模式 ID。'
                  }
                >
                  {input('mode', '模式', typeDefault?.mode ?? undefined)}
                </Row>
                {!creating && agent && <Row label="能力发现" description="探测当前已保存的 ACP 启动配置。"><Button onClick={async () => { try { const result = await acpConfig.probe(agent.id); setProbe(result.config_options.map((o) => `${o.name}: ${o.currentValue}`).join(' · ') || '未提供配置选项') } catch (error) { setError(String(error)) } }}>探测能力</Button></Row>}
                {probe && <Alert severity="info">{probe}</Alert>}
                {!creating && agent && <AgentQuotaPanel key={agent.id} agentName={agent.id} />}
              </>
            )}
            {category === 3 && (
              <>
                <Row label="Rein 技能目录" description="Rein 将内置技能路径写入执行上下文。">
                  <code>{skills?.source_path ?? '创建 Agent 后显示实际目录'}</code>
                </Row>
                <Row label="内置技能" description="查看或刷新 Rein 提供的工作流技能。">
                  <Button variant="outlined" disabled={creating || loadingSkills || installing} onClick={() => void refreshSkills()}>
                    {loadingSkills ? '正在刷新…' : '刷新技能'}
                  </Button>
                </Row>
                {(skillError || skills?.error) && <Alert severity="error">{skillError || skills?.error}</Alert>}
                {skills?.entries.map((skill) => <Row key={skill.path} label={skill.name} description={skill.path}><span>{skill.enabled ? '可用' : '缺失'}</span></Row>)}
                {!creating && <Row label="更新内置技能" description="保留已有的用户自定义文件。">
                  <Button variant="outlined" disabled={installing} onClick={() => void refreshSkills(true)}>{installing ? '正在更新…' : '更新 rein-spec'}</Button>
                </Row>}
              </>
            )}
            {category === 4 && (
              <>
                <Row
                  label="工作目录"
                  description="独立对话留空使用 Agent 类型目录。项目内的任务和对话使用项目的首选工作目录。"
                >
                  {input('directory', '工作目录', `<REIND_HOME>/agents/${value.provider}/`)}
                </Row>
                <Row label="ACP 启动命令" description="可执行文件绝对路径或 PATH 中的命令。">
                  {input('command', 'ACP 启动命令')}
                </Row>
                <Row label="启动参数" description="每行一个参数，保留参数边界。">
                  <TextField fullWidth multiline value={(value.args ?? []).join('\n')} onChange={(event) => update({ args: event.target.value.split('\n') })} slotProps={{ htmlInput: { 'aria-label': '启动参数' } }} />
                </Row>
                <Row label="环境变量白名单" description="每行一个环境变量名。">
                  <TextField fullWidth multiline value={(value.env_passthrough ?? []).join('\n')} onChange={(event) => update({ env_passthrough: event.target.value.split('\n').filter(Boolean) })} slotProps={{ htmlInput: { 'aria-label': '环境变量白名单' } }} />
                </Row>
              </>
            )}
            {activeCategory === memoryCategory && (
              <>
                <Row label="接入记忆" description="关闭时显示项目、会话和任务等工程索引。">
                  <Select
                    fullWidth
                    value={openViking ? 'openviking' : 'disabled'}
                    disabled={saving}
                    inputProps={{ 'aria-label': '接入记忆' }}
                    onChange={(event) =>
                      update({
                        memory:
                          event.target.value === 'openviking'
                            ? (savedMemory ?? { provider: 'openviking' })
                            : { provider: 'disabled' },
                      })
                    }
                  >
                    <MenuItem value="disabled">
                      <span className="agent-memory-option">
                        <Ban size={16} aria-hidden />
                        关闭记忆
                      </span>
                    </MenuItem>
                    <MenuItem value="openviking">
                      <span className="agent-memory-option">
                        <Database size={16} aria-hidden />
                        OpenViking 托管
                      </span>
                    </MenuItem>
                  </Select>
                </Row>
                {openViking && (
                  <Row
                    label="OV 基础路径"
                    description="默认使用此 Agent 的 peer 目录。rein-platform 技能会按需搜索。"
                  >
                    <TextField
                      className="agent-memory-path"
                      fullWidth
                      value={openViking.base_path ?? defaultMemoryPath}
                      placeholder={defaultMemoryPath}
                      disabled={saving}
                      slotProps={{ htmlInput: { 'aria-label': 'OV 基础路径' } }}
                      onChange={(event) =>
                        update({ memory: { ...openViking, base_path: event.target.value } })
                      }
                    />
                  </Row>
                )}
              </>
            )}
            {activeCategory === personalizationCategory && (
              <TextField
                fullWidth
                multiline
                minRows={6}
                maxRows={10}
                value={value.personalization ?? ''}
                disabled={saving}
                onChange={(e) => update({ personalization: e.target.value })}
                slotProps={{
                  htmlInput: {
                    'aria-labelledby': 'agent-settings-category',
                    'aria-describedby': 'agent-settings-description',
                  },
                }}
              />
            )}
          </div>
          {discarding && (
            <Alert
              severity="warning"
              className="agent-config-error"
              action={<Button onClick={onClose}>放弃更改</Button>}
            >
              有尚未保存的更改。可以保存，或放弃后关闭。
            </Alert>
          )}
          <div className="settings-status" role="status">
            <span>
              {creating
                ? '创建后可在设置中上线，或使用 rein agent up'
                : hasChanges
                  ? '更改待保存'
                  : '配置保存到本机'}
            </span>
            <Button
              variant="contained"
              disabled={saving || installing || !value.name.trim() || (!creating && !hasChanges)}
              onClick={() => void save()}
            >
              {saving ? '正在保存…' : creating ? '创建 Agent' : '保存配置'}
            </Button>
          </div>
        </section>
      </div>
    </Dialog>
  )
}
