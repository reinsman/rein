import { useEffect, useId, useMemo, useState } from 'react'
import { Alert, Autocomplete, Button, ButtonBase, MenuItem, Select, TextField, createFilterOptions } from '@mui/material'
import { Bot, ChevronDown, Plus, RotateCcw } from 'lucide-react'
import type { AgentPermissions } from '../localTypes'
import { permissionLabels } from '../services/agentConfigService'
import {
  agentTypeDefaultsService,
  type DiscoveredChoice,
  type AgentTypeDefault,
  type AgentTypeDefaultsResponse,
} from '../services/agentTypeDefaults'
import { Row } from './Settings'

const PROVIDER_META: Record<
  string,
  {
    label: string
    icon: string
    modelPlaceholder: string
    bypassDescription: string
    bypassArgsPlaceholder: string
  }
> = {
  codex: {
    label: 'Codex',
    icon: '/providers/codex.svg',
    modelPlaceholder: '例如 gpt-5.4（留空使用 CLI 默认）',
    bypassDescription:
      '启用 Codex 原生无沙箱模式（agent-full-access / danger-full-access），允许访问本地服务与工作区外命令。',
    bypassArgsPlaceholder: '留空自动使用原生无沙箱模式（可选填写额外启动参数）',
  },
  claude: {
    label: 'Claude Code',
    icon: '/providers/claude.svg',
    modelPlaceholder: '例如 claude-sonnet-4-5（留空使用 CLI 默认）',
    bypassDescription:
      '启用 bypassPermissions 无沙箱模式；直接调用 claude CLI 时自动附加 --dangerously-skip-permissions。',
    bypassArgsPlaceholder: '留空使用内置策略（如 --dangerously-skip-permissions）',
  },
  pi: {
    label: 'Pi',
    icon: '/providers/pi.svg',
    modelPlaceholder: '输入模型 ID（留空使用 CLI 默认）',
    bypassDescription:
      'Pi 原生无 OS 沙箱限制；开启后若需附加自定义启动参数可在下方填写。',
    bypassArgsPlaceholder: '可选：空格分隔的额外启动参数',
  },
  antigravity: {
    label: 'Antigravity',
    icon: '/providers/antigravity.svg',
    modelPlaceholder: '输入模型 ID（留空使用 CLI 默认）',
    bypassDescription:
      '启动 agy acp 时自动附加 --sandbox=false --dangerously-skip-permissions，避免终端命令被 macOS 沙箱拦截。',
    bypassArgsPlaceholder: '留空默认：--sandbox=false --dangerously-skip-permissions',
  },
}

const VALID_TYPE_RE = /^[a-z0-9_-]{1,64}$/

function parseArgs(raw: string): string[] {
  return raw
    .trim()
    .split(/\s+/)
    .filter(Boolean)
}

function normalizeEntry(entry?: AgentTypeDefault): AgentTypeDefault {
  if (!entry) return {}
  const next: AgentTypeDefault = {}
  const model = entry.model?.trim()
  if (model) next.model = model
  const effort = entry.reasoning_effort?.trim()
  if (effort) next.reasoning_effort = effort
  const mode = entry.mode?.trim()
  if (mode) next.mode = mode
  if (entry.permissions) next.permissions = entry.permissions
  if (entry.bypass_sandbox) next.bypass_sandbox = true
  const args = (entry.bypass_sandbox_args ?? []).map((item) => item.trim()).filter(Boolean)
  if (args.length > 0) next.bypass_sandbox_args = args
  return next
}

function normalizeMap(
  map: Record<string, AgentTypeDefault>,
): Record<string, AgentTypeDefault> {
  const result: Record<string, AgentTypeDefault> = {}
  for (const key of Object.keys(map).sort()) {
    const clean = normalizeEntry(map[key])
    if (
      clean.model ||
      clean.reasoning_effort ||
      clean.mode ||
      clean.permissions ||
      clean.bypass_sandbox ||
      (clean.bypass_sandbox_args && clean.bypass_sandbox_args.length > 0)
    ) {
      result[key] = clean
    }
  }
  return result
}

function argsEqual(a?: string[], b?: string[]): boolean {
  const aa = a ?? []
  const bb = b ?? []
  return aa.length === bb.length && aa.every((item, i) => item === bb[i])
}

function entryEqual(a?: AgentTypeDefault, b?: AgentTypeDefault): boolean {
  const na = normalizeEntry(a)
  const nb = normalizeEntry(b)
  return (
    (na.model ?? '') === (nb.model ?? '') &&
    (na.reasoning_effort ?? '') === (nb.reasoning_effort ?? '') &&
    (na.mode ?? '') === (nb.mode ?? '') &&
    (na.permissions ?? '') === (nb.permissions ?? '') &&
    Boolean(na.bypass_sandbox) === Boolean(nb.bypass_sandbox) &&
    argsEqual(na.bypass_sandbox_args, nb.bypass_sandbox_args)
  )
}

function mapsEqual(
  a: Record<string, AgentTypeDefault>,
  b: Record<string, AgentTypeDefault>,
): boolean {
  const na = normalizeMap(a)
  const nb = normalizeMap(b)
  const keysA = Object.keys(na)
  const keysB = Object.keys(nb)
  if (keysA.length !== keysB.length) return false
  return keysA.every((key, i) => key === keysB[i] && entryEqual(na[key], nb[key]))
}

function summaryText(entry?: AgentTypeDefault): string {
  const clean = normalizeEntry(entry)
  const parts: string[] = []
  if (clean.model) parts.push(clean.model)
  if (clean.reasoning_effort) parts.push(`思考 ${clean.reasoning_effort}`)
  if (clean.permissions) parts.push(permissionLabels[clean.permissions])
  if (clean.bypass_sandbox) parts.push('绕过沙箱')
  if (clean.mode) parts.push(`模式 ${clean.mode}`)
  return parts.length > 0 ? parts.join(' · ') : '使用 CLI 默认'
}

function hasAnyValue(entry?: AgentTypeDefault): boolean {
  const clean = normalizeEntry(entry)
  return Boolean(
    clean.model ||
      clean.reasoning_effort ||
      clean.mode ||
      clean.permissions ||
      clean.bypass_sandbox ||
      (clean.bypass_sandbox_args && clean.bypass_sandbox_args.length > 0),
  )
}

function ProviderChoice({
  label, choices = [], value, placeholder, maxLength, disabled, onChange,
}: {
  label: string
  choices?: DiscoveredChoice[]
  value?: string | null
  placeholder: string
  maxLength: number
  disabled: boolean
  onChange: (value: string | null) => void
}) {
  const inputProps = { 'aria-label': label, maxLength }
  if (!choices.length) {
    return (
      <TextField
        fullWidth
        value={value ?? ''}
        placeholder={placeholder}
        disabled={disabled}
        slotProps={{ htmlInput: inputProps }}
        onChange={(event) => onChange(event.target.value || null)}
      />
    )
  }
  return (
    <Autocomplete
      freeSolo
      fullWidth
      size="small"
      openOnFocus
      forcePopupIcon
      openText="展开选项"
      closeText="收起选项"
      clearText="清空"
      disabled={disabled}
      options={choices}
      getOptionKey={(choice) => typeof choice === 'string' ? choice : choice.value}
      getOptionLabel={(choice) => typeof choice === 'string' ? choice : choice.value}
      filterOptions={createFilterOptions<DiscoveredChoice>({
        stringify: (choice) => choice.name + ' ' + choice.value,
      })}
      value={choices.find((choice) => choice.value === value) ?? value ?? null}
      inputValue={value ?? ''}
      onInputChange={(_, text, reason) => {
        if (reason !== 'reset') onChange(text || null)
      }}
      renderOption={({ key, ...props }, choice) => (
        <li key={key} {...props}>
          {choice.name === choice.value ? choice.value : choice.name + ' · ' + choice.value}
        </li>
      )}
      renderInput={(params) => (
        <TextField
          {...params}
          placeholder={placeholder}
          slotProps={{
            ...params.slotProps,
            htmlInput: { ...params.slotProps.htmlInput, ...inputProps },
          }}
        />
      )}
    />
  )
}

export function AgentTypeDefaultsSettings({
  notify,
  onDirty,
}: {
  notify: (message: string) => void
  onDirty: (dirty: boolean) => void
}) {
  const [data, setData] = useState<AgentTypeDefaultsResponse>()
  const [draft, setDraft] = useState<Record<string, AgentTypeDefault>>({})
  const [argsDraft, setArgsDraft] = useState<Record<string, string>>({})
  const [customTypes, setCustomTypes] = useState<string[]>([])
  const [expanded, setExpanded] = useState<Record<string, boolean>>({})
  const [addingType, setAddingType] = useState(false)
  const [newTypeInput, setNewTypeInput] = useState('')
  const [newTypeError, setNewTypeError] = useState('')
  const [loading, setLoading] = useState(true)
  const [reload, setReload] = useState(0)
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState('')
  const baseId = useId()

  useEffect(() => {
    const controller = new AbortController()
    void agentTypeDefaultsService
      .get(AbortSignal.any([controller.signal, AbortSignal.timeout(10000)]))
      .then(
        (response) => {
          if (controller.signal.aborted) return
          setData(response)
          setDraft(response.defaults)
          setArgsDraft({})
          setCustomTypes([])
          setLoading(false)
        },
        (failure) => {
          if (controller.signal.aborted) return
          setError((failure as Error).message)
          setLoading(false)
        },
      )
    return () => controller.abort()
  }, [reload])

  const providerTypes = useMemo(() => {
    if (!data) return []
    const builtins = data.builtin_types
    const extras = new Set<string>()
    for (const key of [
      ...Object.keys(data.defaults),
      ...Object.keys(data.configured_agents),
      ...Object.keys(draft),
      ...customTypes,
    ]) {
      if (!builtins.includes(key)) extras.add(key)
    }
    return [...builtins, ...Array.from(extras).sort()]
  }, [data, draft, customTypes])

  const dirty = useMemo(
    () => (data ? !mapsEqual(draft, data.defaults) : false),
    [data, draft],
  )

  function applyDraft(next: Record<string, AgentTypeDefault>) {
    setDraft(next)
    setError('')
    onDirty(data ? !mapsEqual(next, data.defaults) : false)
  }

  function updateProvider(provider: string, patch: Partial<AgentTypeDefault>) {
    const current = draft[provider] ?? {}
    applyDraft({
      ...draft,
      [provider]: { ...current, ...patch },
    })
  }

  function clearProvider(provider: string) {
    const next = { ...draft }
    delete next[provider]
    setArgsDraft((prev) => {
      const copy = { ...prev }
      delete copy[provider]
      return copy
    })
    setCustomTypes((prev) => prev.filter((item) => item !== provider))
    applyDraft(next)
  }

  function addCustomType() {
    const key = newTypeInput.trim().toLowerCase()
    if (!key) {
      setNewTypeError('请输入 Agent 类型标识')
      return
    }
    if (!VALID_TYPE_RE.test(key)) {
      setNewTypeError('仅支持 1–64 个小写字母、数字、短横线或下划线')
      return
    }
    if (providerTypes.includes(key)) {
      setExpanded((prev) => ({ ...prev, [key]: true }))
      setAddingType(false)
      setNewTypeInput('')
      setNewTypeError('')
      return
    }
    setCustomTypes((prev) => [...prev, key])
    setExpanded((prev) => ({ ...prev, [key]: true }))
    setAddingType(false)
    setNewTypeInput('')
    setNewTypeError('')
  }

  function resetDraft() {
    if (!data) return
    setDraft(data.defaults)
    setArgsDraft({})
    setCustomTypes([])
    setError('')
    onDirty(false)
  }

  async function save() {
    if (!data) return
    setSaving(true)
    setError('')
    try {
      const saved = await agentTypeDefaultsService.save(normalizeMap(draft))
      setData(saved)
      setDraft(saved.defaults)
      setArgsDraft({})
      setCustomTypes([])
      onDirty(false)
      notify('Agent 类型新会话默认配置已保存')
    } catch (failure) {
      setError((failure as Error).message)
    } finally {
      setSaving(false)
    }
  }

  if (!data) {
    return loading ? (
      <p role="status">正在读取 Agent 类型默认配置…</p>
    ) : (
      <Alert
        severity="error"
        action={
          <Button
            onClick={() => {
              setError('')
              setLoading(true)
              setReload((v) => v + 1)
            }}
          >
            重试
          </Button>
        }
      >
        {error}
      </Alert>
    )
  }

  return (
    <div className="agent-type-defaults">
      {error && (
        <Alert severity="error" className="agent-type-defaults-error">
          {error}
        </Alert>
      )}
      <p className="agent-type-defaults-note">
        这些设置仅用于 Rein 启动的新会话，不会修改原生 CLI 的配置文件。侧栏中为单个 Agent
        指定的设置优先于此处的默认值。已开始的会话（包括续聊）保留原有设置。
      </p>

      <div className="agent-type-list" role="list" aria-label="Agent 类型新会话默认配置">
        {providerTypes.map((provider) => {
          const meta = PROVIDER_META[provider]
          const isBuiltin = data.builtin_types.includes(provider)
          const agents = data.configured_agents[provider] ?? []
          const discovered = data.discovered_options[provider]
          const entry = draft[provider] ?? {}
          const isOpen = Boolean(expanded[provider])
          const isConfigured = hasAnyValue(entry)
          const isModified = !entryEqual(entry, data.defaults[provider])
          const panelId = `${baseId}-panel-${provider}`

          return (
            <section
              key={provider}
              role="listitem"
              className={`agent-type-item${isOpen ? ' is-open' : ''}`}
            >
              <button
                type="button"
                className="agent-type-row"
                aria-expanded={isOpen}
                aria-controls={panelId}
                onClick={() =>
                  setExpanded((prev) => ({ ...prev, [provider]: !prev[provider] }))
                }
              >
                <span className="agent-type-identity">
                  <span className="agent-type-icon" aria-hidden="true">
                    {meta ? (
                      <img src={meta.icon} alt="" width={18} height={18} />
                    ) : (
                      <Bot size={16} />
                    )}
                  </span>
                  <span className="agent-type-name-group">
                    <span className="agent-type-title">
                      <strong>{meta?.label ?? provider}</strong>
                      <code className="agent-type-key">{provider}</code>
                      {isModified && <span className="agent-type-unsaved">未保存</span>}
                    </span>
                    <span className="agent-type-agents">
                      {agents.length > 0
                        ? `关联 Agent：${agents.join('、')}`
                        : '尚未创建 Agent（预设将在创建后对新会话生效）'}
                    </span>
                  </span>
                </span>
                <span className="agent-type-summary-wrap">
                  <span
                    className={`agent-type-summary${isConfigured ? ' is-configured' : ''}`}
                    title={summaryText(entry)}
                  >
                    {summaryText(entry)}
                  </span>
                  <ChevronDown
                    size={16}
                    className="agent-type-chevron"
                    aria-hidden="true"
                  />
                </span>
              </button>

              {isOpen && (
                <div id={panelId} className="agent-type-editor">
                  <Row
                    label="默认模型"
                    description={
                      discovered && discovered.models.length > 0
                        ? `可从已探测的 ${discovered.models.length} 个模型中选择，或直接输入模型 ID。`
                        : '直接输入该类型新会话使用的模型 ID，留空则使用 CLI 默认。'
                    }
                  >
                    <ProviderChoice
                      label={`${meta?.label ?? provider} 默认模型`}
                      choices={discovered?.models}
                      value={entry.model}
                      placeholder={meta?.modelPlaceholder ?? '输入模型 ID（留空使用 CLI 默认）'}
                      maxLength={512}
                      disabled={saving}
                      onChange={(model) => updateProvider(provider, { model })}
                    />
                  </Row>

                  <Row
                    label="默认思考强度"
                    description={
                      discovered && discovered.thought_levels.length > 0
                        ? '可选已探测的思考强度 ID，或留空使用 CLI 默认。'
                        : '可选，使用 ACP 协商的思考强度 ID（如 low / medium / high）。'
                    }
                  >
                    <ProviderChoice
                      label={`${meta?.label ?? provider} 默认思考强度`}
                      choices={discovered?.thought_levels}
                      value={entry.reasoning_effort}
                      placeholder="例如 medium / high（留空使用 CLI 默认）"
                      maxLength={128}
                      disabled={saving}
                      onChange={(reasoning_effort) => updateProvider(provider, { reasoning_effort })}
                    />
                  </Row>

                  <Row
                    label="默认权限模式"
                    description="决定该类型新建会话时的权限审批策略；若单个 Agent 未单独覆盖则继承此项。"
                  >
                    <Select
                      fullWidth
                      displayEmpty
                      value={entry.permissions ?? ''}
                      disabled={saving}
                      inputProps={{
                        'aria-label': `${meta?.label ?? provider} 默认权限模式`,
                      }}
                      onChange={(event) =>
                        updateProvider(provider, {
                          permissions: (String(event.target.value) || null) as AgentPermissions | null,
                        })
                      }
                    >
                      <MenuItem value="">不覆盖（跟随系统默认：允许全部）</MenuItem>
                      {(Object.entries(permissionLabels) as [AgentPermissions, string][]).map(
                        ([id, label]) => (
                          <MenuItem key={id} value={id}>
                            {label}
                          </MenuItem>
                        ),
                      )}
                    </Select>
                  </Row>

                  <Row
                    label="绕过沙箱"
                    description={
                      meta?.bypassDescription ??
                      '仅在明确允许全部时生效。收紧权限会清除继承的绕过参数并重建进程。'
                    }
                  >
                    <ButtonBase
                      role="switch"
                      aria-label={`${meta?.label ?? provider} 绕过沙箱`}
                      aria-checked={Boolean(entry.bypass_sandbox)}
                      disabled={saving}
                      className="setting-switch"
                      onClick={() =>
                        updateProvider(provider, { bypass_sandbox: !entry.bypass_sandbox })
                      }
                    >
                      <img
                        src={`/icons/switch-MuiSwitchSmall${entry.bypass_sandbox ? 'On' : 'Off'}.svg`}
                        alt=""
                      />
                    </ButtonBase>
                  </Row>

                  {(entry.bypass_sandbox ||
                    (entry.bypass_sandbox_args && entry.bypass_sandbox_args.length > 0)) && (
                    <Row
                      label="自定义绕过参数"
                      description="可选，空格分隔的 CLI 启动参数；留空则使用该类型的内置绕过策略。"
                    >
                      <TextField
                        fullWidth
                        value={
                          argsDraft[provider] ?? (entry.bypass_sandbox_args ?? []).join(' ')
                        }
                        placeholder={
                          meta?.bypassArgsPlaceholder ?? '例如 --no-sandbox --yolo'
                        }
                        disabled={saving}
                        slotProps={{
                          htmlInput: {
                            'aria-label': `${meta?.label ?? provider} 自定义绕过参数`,
                            maxLength: 512,
                          },
                        }}
                        onChange={(event) => {
                          const raw = event.target.value
                          setArgsDraft((prev) => ({ ...prev, [provider]: raw }))
                          updateProvider(provider, {
                            bypass_sandbox_args: parseArgs(raw),
                          })
                        }}
                      />
                    </Row>
                  )}

                  {(isConfigured || (!isBuiltin && agents.length === 0)) && (
                    <div className="agent-type-editor-footer">
                      <Button
                        size="small"
                        variant="text"
                        disabled={saving}
                        startIcon={<RotateCcw size={13} aria-hidden="true" />}
                        onClick={() => clearProvider(provider)}
                      >
                        {!isBuiltin && agents.length === 0 ? '移除此自定义类型' : '恢复默认'}
                      </Button>
                    </div>
                  )}
                </div>
              )}
            </section>
          )
        })}
      </div>

      <div className="agent-type-add">
        {addingType ? (
          <div className="agent-type-add-form">
            <TextField
              size="small"
              value={newTypeInput}
              placeholder="输入类型标识，例如 opencode、cursor"
              disabled={saving}
              error={Boolean(newTypeError)}
              helperText={newTypeError || '与新建 Agent 时的“Agent 类型”字段一致（小写字母、数字、- 或 _）'}
              slotProps={{
                htmlInput: { 'aria-label': '自定义 Agent 类型标识', maxLength: 64 },
              }}
              onChange={(event) => {
                setNewTypeInput(event.target.value)
                setNewTypeError('')
              }}
              onKeyDown={(event) => {
                if (event.key === 'Enter') {
                  event.preventDefault()
                  addCustomType()
                } else if (event.key === 'Escape') {
                  setAddingType(false)
                  setNewTypeInput('')
                  setNewTypeError('')
                }
              }}
            />
            <div className="agent-type-add-actions">
              <Button size="small" variant="contained" onClick={addCustomType}>
                添加
              </Button>
              <Button
                size="small"
                variant="outlined"
                onClick={() => {
                  setAddingType(false)
                  setNewTypeInput('')
                  setNewTypeError('')
                }}
              >
                取消
              </Button>
            </div>
          </div>
        ) : (
          <Button
            size="small"
            variant="outlined"
            disabled={saving}
            startIcon={<Plus size={14} aria-hidden="true" />}
            onClick={() => setAddingType(true)}
          >
            添加自定义 Agent 类型
          </Button>
        )}
      </div>

      <div className="memory-provider-actions">
        {dirty && (
          <Button variant="outlined" disabled={saving} onClick={resetDraft}>
            放弃修改
          </Button>
        )}
        <Button
          variant="contained"
          disabled={!dirty || saving}
          onClick={() => void save()}
        >
          {saving ? '正在保存…' : '保存配置'}
        </Button>
      </div>
    </div>
  )
}
