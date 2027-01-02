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
import { Ban, Bot, Database } from 'lucide-react'
import type { Agent, AgentConfiguration } from '../types'
import type { AgentPermissions, AgentSkills } from '../localTypes'
import {
  agentConfigService,
  permissionLabels,
} from '../services/agentConfigService'
import {
  AGENT_PROVIDER_META,
  BUILTIN_AGENT_TYPES,
  agentTypeDefaultsService,
  type AgentTypeDefault,
} from '../services/agentTypeDefaults'
import { reinService } from '../services/reinService'
import { AgentQuotaPanel } from './UsageIndicator'
import { localService } from '../services/localService'
import { acpConfig, type Capabilities } from '../services/acpConfig'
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
  { name: '基本设置', icon: 'settings', description: '设置此 Agent 的身份、类型与工作目录。' },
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
  memoryCategory,
  personalizationCategory,
]
const stageNames = {
  registered: '已注册',
  command: '命令已启动',
  initialize: '握手成功',
  session_new: '当前目录可建立会话',
  first_reply: '已收到首次回复',
}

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
  const [probe, setProbe] = useState<Capabilities>()
  useEffect(() => {
    if (!agent || creating) return
    const controller = new AbortController()
    void acpConfig.capabilities(agent.id, controller.signal).then(setProbe, () => {})
    return () => controller.abort()
  }, [agent, creating])
  const [saving, setSaving] = useState(false)
  const [discarding, setDiscarding] = useState(false)
  const [skills, setSkills] = useState<AgentSkills | null>(agent?.skills ?? null)
  const [skillError, setSkillError] = useState('')
  const [loadingSkills, setLoadingSkills] = useState(false)
  const [installing, setInstalling] = useState(false)
  const [builtinTypes, setBuiltinTypes] = useState<string[]>([...BUILTIN_AGENT_TYPES])
  const [typeDefaults, setTypeDefaults] = useState<Record<string, AgentTypeDefault>>({})
  const navRef = useRef<HTMLElement>(null)
  const normalizedProvider = value.provider.trim().toLowerCase()
  const typeDefault = typeDefaults[normalizedProvider]
  const providerOptions = (() => {
    const ordered: string[] = []
    const seen = new Set<string>()
    const push = (provider: string) => {
      if (seen.has(provider)) return
      seen.add(provider)
      ordered.push(provider)
    }
    for (const provider of builtinTypes) push(provider)
    for (const provider of Object.keys(typeDefaults).sort()) push(provider)
    if (!creating && !seen.has(value.provider)) push(value.provider)
    return ordered
  })()
  useEffect(() => {
    const controller = new AbortController()
    void agentTypeDefaultsService
      .get(controller.signal)
      .then((res) => {
        if (controller.signal.aborted) return
        if (res.builtin_types.length > 0) setBuiltinTypes(res.builtin_types)
        setTypeDefaults(res.defaults)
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
    key: 'name' | 'model' | 'directory' | 'mode' | 'read_only_mode' | 'reasoning_effort',
    label: string,
    placeholder?: string,
  ) {
    return (
      <TextField
        fullWidth
        value={value[key] ?? ''}
        placeholder={placeholder}
        disabled={saving || (key === 'name' && !creating)}
        onChange={(e) => update({ [key]: e.target.value || (key === 'name' ? '' : null) })}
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
                <Row
                  label="Agent 类型"
                  description="从系统设置已接入的 Agent 类型中选择，启动参数与默认配置统一在「系统设置 → Agent 配置」维护。"
                >
                  <Select
                    fullWidth
                    displayEmpty
                    value={value.provider}
                    disabled={saving}
                    inputProps={{ 'aria-label': 'Agent 类型' }}
                    onChange={(event) => update({ provider: String(event.target.value) })}
                  >
                    {providerOptions.map((provider) => {
                      const meta = AGENT_PROVIDER_META[provider.trim().toLowerCase()]
                      return (
                        <MenuItem key={provider} value={provider}>
                          <span className="agent-memory-option">
                            {meta ? (
                              <img src={meta.icon} alt="" width={16} height={16} aria-hidden />
                            ) : (
                              <Bot size={16} aria-hidden />
                            )}
                            {meta?.label ?? (provider || '未指定 (ACP)')}
                          </span>
                        </MenuItem>
                      )
                    })}
                  </Select>
                </Row>
                <Row
                  label="工作目录"
                  description="独立对话留空使用 Agent 工作目录。项目内的任务和对话使用项目的首选工作目录。"
                >
                  {input('directory', '工作目录', `<REIND_HOME>/workspaces/${value.name.trim() || '{Agent 名称}'}/`)}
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
                      : '默认请求审批。本机进程的文件访问能力未验证，执行独占目录。'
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
                    description="只读策略要求 Agent 回读此模式，并拒绝写入请求。文件隔离未验证。"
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
                {!creating && agent && (
                  <Row label="能力发现" description="检测命令、协议和当前目录的建会话能力。首次回复由用户发送消息验证。">
                    <Button onClick={async () => {
                      setError('')
                      try {
                        setProbe(await acpConfig.probe(agent.id))
                      } catch (failure) {
                        setError(String(failure))
                        setProbe(await acpConfig.capabilities(agent.id).catch(() => undefined))
                      }
                    }}>探测能力</Button>
                  </Row>
                )}
                {probe && <Alert severity={probe.diagnostic.failure_stage ? 'warning' : 'info'}>
                  <div>{stageNames[probe.diagnostic.stage]} · {probe.diagnostic.protocol ? `ACP v${probe.diagnostic.protocol}` : '协议待确认'}</div>
                  {probe.diagnostic.failure_stage && <div>失败阶段 {probe.diagnostic.failure_stage} · {probe.diagnostic.reason}</div>}
                  <div>{probe.diagnostic.next_step}</div>
                  <div>{probe.diagnostic.command} · {probe.diagnostic.directory}</div>
                  <div>{permissionLabels[probe.execution_plan.approval]} · 文件隔离未验证 · {probe.execution_plan.bypass ? '启用绕过' : '未启用绕过'}</div>
                  <div>{probe.config_options.map(o => `${o.name}: ${o.currentValue}`).join(' · ') || '未提供配置选项'}</div>
                  {probe.diagnostic.sampled_at && <small>{new Date(probe.diagnostic.sampled_at).toLocaleString()}</small>}
                </Alert>}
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
