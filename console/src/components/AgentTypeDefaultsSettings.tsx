import { useEffect, useId, useMemo, useState } from 'react'
import {
  Alert,
  Autocomplete,
  Button,
  ButtonBase,
  MenuItem,
  Select,
  Tab,
  Tabs,
  TextField,
  createFilterOptions,
} from '@mui/material'
import { Bot, ChevronRight, Plus, RefreshCw, RotateCcw, Trash2, X } from 'lucide-react'
import type { AgentPermissions } from '../localTypes'
import { permissionLabels } from '../services/agentConfigService'
import {
  AGENT_PROVIDER_META,
  BUILTIN_AGENT_TYPE_DEFAULTS,
  DEFAULT_AGENT_TIMEOUTS,
  agentTypeDefaultsService,
  type AgentTimeouts,
  type DiscoveredChoice,
  type AgentTypeDefault,
  type AgentTypeDefaultsResponse,
} from '../services/agentTypeDefaults'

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
    ...AGENT_PROVIDER_META.codex,
    modelPlaceholder: '例如 gpt-5.4（留空使用 CLI 默认）',
    bypassDescription:
      '启用 Codex 原生无沙箱模式（agent-full-access / danger-full-access），允许访问本地服务与工作区外命令。',
    bypassArgsPlaceholder: '留空自动使用原生无沙箱模式（可选填写额外启动参数）',
  },
  claude: {
    ...AGENT_PROVIDER_META.claude,
    modelPlaceholder: '例如 claude-sonnet-4-5（留空使用 CLI 默认）',
    bypassDescription:
      '启用 bypassPermissions 无沙箱模式；直接调用 claude CLI 时自动附加 --dangerously-skip-permissions。',
    bypassArgsPlaceholder: '留空使用内置策略（如 --dangerously-skip-permissions）',
  },
  pi: {
    ...AGENT_PROVIDER_META.pi,
    modelPlaceholder: '输入模型 ID（留空使用 CLI 默认）',
    bypassDescription:
      'Pi 原生无 OS 沙箱限制；开启后若需附加自定义启动参数可在下方填写。',
    bypassArgsPlaceholder: '可选：空格分隔的额外启动参数',
  },
  antigravity: {
    ...AGENT_PROVIDER_META.antigravity,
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

type EnvRow = { id: number; key: string; value: string }

function envMapToRows(env?: Record<string, string>, startId = 1): EnvRow[] {
  if (!env) return []
  return Object.keys(env)
    .sort()
    .map((key, index) => ({ id: startId + index, key, value: env[key] }))
}

function envRowsToMap(rows: EnvRow[]): Record<string, string> {
  const result: Record<string, string> = {}
  for (const row of rows) {
    const key = row.key.trim()
    if (key) result[key] = row.value
  }
  return result
}

function envEqual(a?: Record<string, string>, b?: Record<string, string>): boolean {
  const ka = Object.keys(a ?? {}).sort()
  const kb = Object.keys(b ?? {}).sort()
  return (
    ka.length === kb.length &&
    ka.every((key, i) => key === kb[i] && (a ?? {})[key] === (b ?? {})[key])
  )
}

function normalizeTimeouts(t?: AgentTimeouts | null): AgentTimeouts | undefined {
  if (!t) return undefined
  return {
    startup_seconds: Math.max(
      1,
      Math.floor(Number(t.startup_seconds) || DEFAULT_AGENT_TIMEOUTS.startup_seconds),
    ),
    turn_seconds: Math.max(
      1,
      Math.floor(Number(t.turn_seconds) || DEFAULT_AGENT_TIMEOUTS.turn_seconds),
    ),
    cancel_grace_seconds: Math.max(
      1,
      Math.floor(Number(t.cancel_grace_seconds) || DEFAULT_AGENT_TIMEOUTS.cancel_grace_seconds),
    ),
    idle_ttl_seconds: Number.isFinite(Number(t.idle_ttl_seconds))
      ? Math.max(0, Math.floor(Number(t.idle_ttl_seconds)))
      : DEFAULT_AGENT_TIMEOUTS.idle_ttl_seconds,
  }
}

function timeoutsEqual(a?: AgentTimeouts | null, b?: AgentTimeouts | null): boolean {
  const na = normalizeTimeouts(a) ?? DEFAULT_AGENT_TIMEOUTS
  const nb = normalizeTimeouts(b) ?? DEFAULT_AGENT_TIMEOUTS
  return (
    na.startup_seconds === nb.startup_seconds &&
    na.turn_seconds === nb.turn_seconds &&
    na.cancel_grace_seconds === nb.cancel_grace_seconds &&
    na.idle_ttl_seconds === nb.idle_ttl_seconds
  )
}

function normalizeEntry(entry?: AgentTypeDefault): AgentTypeDefault {
  if (!entry) return {}
  const next: AgentTypeDefault = {}
  const command = entry.command?.trim()
  if (command) next.command = command
  const launchArgs = (entry.args ?? []).filter((item) => item.length > 0)
  if (launchArgs.length > 0) next.args = launchArgs
  const envEntries = Object.entries(entry.env ?? {})
    .map(([k, v]) => [k.trim(), v] as const)
    .filter(([k]) => k.length > 0)
    .sort(([a], [b]) => a.localeCompare(b))
  if (envEntries.length > 0) next.env = Object.fromEntries(envEntries)
  const envPassthrough = Array.from(
    new Set((entry.env_passthrough ?? []).map((item) => item.trim()).filter(Boolean)),
  )
  if (envPassthrough.length > 0) next.env_passthrough = envPassthrough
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
  const timeouts = normalizeTimeouts(entry.timeouts)
  if (timeouts) next.timeouts = timeouts
  return next
}

function normalizeMap(
  map: Record<string, AgentTypeDefault>,
): Record<string, AgentTypeDefault> {
  const result: Record<string, AgentTypeDefault> = {}
  for (const key of Object.keys(map).sort()) {
    const clean = normalizeEntry(map[key])
    if (
      clean.command ||
      (clean.args && clean.args.length > 0) ||
      (clean.env && Object.keys(clean.env).length > 0) ||
      (clean.env_passthrough && clean.env_passthrough.length > 0) ||
      clean.model ||
      clean.reasoning_effort ||
      clean.mode ||
      clean.permissions ||
      clean.bypass_sandbox ||
      (clean.bypass_sandbox_args && clean.bypass_sandbox_args.length > 0) ||
      Boolean(clean.timeouts)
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
    (na.command ?? '') === (nb.command ?? '') &&
    argsEqual(na.args, nb.args) &&
    envEqual(na.env, nb.env) &&
    argsEqual(na.env_passthrough, nb.env_passthrough) &&
    (na.model ?? '') === (nb.model ?? '') &&
    (na.reasoning_effort ?? '') === (nb.reasoning_effort ?? '') &&
    (na.mode ?? '') === (nb.mode ?? '') &&
    (na.permissions ?? '') === (nb.permissions ?? '') &&
    Boolean(na.bypass_sandbox) === Boolean(nb.bypass_sandbox) &&
    argsEqual(na.bypass_sandbox_args, nb.bypass_sandbox_args) &&
    timeoutsEqual(na.timeouts, nb.timeouts)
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

function hasAnyValue(entry?: AgentTypeDefault): boolean {
  const clean = normalizeEntry(entry)
  return Boolean(
    clean.command ||
      (clean.args && clean.args.length > 0) ||
      (clean.env && Object.keys(clean.env).length > 0) ||
      (clean.env_passthrough && clean.env_passthrough.length > 0) ||
      clean.model ||
      clean.reasoning_effort ||
      clean.mode ||
      clean.permissions ||
      clean.bypass_sandbox ||
      (clean.bypass_sandbox_args && clean.bypass_sandbox_args.length > 0),
  )
}

function ProviderChoice({
  label,
  choices = [],
  value,
  placeholder,
  maxLength,
  disabled,
  onChange,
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
        size="small"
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
      getOptionKey={(choice) => (typeof choice === 'string' ? choice : choice.value)}
      getOptionLabel={(choice) => (typeof choice === 'string' ? choice : choice.value)}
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
  const [argInput, setArgInput] = useState<Record<string, string>>({})
  const [passthroughInput, setPassthroughInput] = useState<Record<string, string>>({})
  const [envRows, setEnvRows] = useState<Record<string, EnvRow[]>>({})
  const [nextRowId, setNextRowId] = useState(1000)
  const [customTypes, setCustomTypes] = useState<string[]>([])
  const [selectedType, setSelectedType] = useState('')
  const [addingType, setAddingType] = useState(false)
  const [newTypeInput, setNewTypeInput] = useState('')
  const [newTypeError, setNewTypeError] = useState('')
  const [loading, setLoading] = useState(true)
  const [reload, setReload] = useState(0)
  const [saving, setSaving] = useState(false)
  const [refreshing, setRefreshing] = useState<Record<string, boolean>>({})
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
          setArgInput({})
          setPassthroughInput({})
          setEnvRows({})
          setCustomTypes([])
          setSelectedType((prev) => prev || response.builtin_types[0] || 'codex')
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

  const activeProvider = providerTypes.includes(selectedType)
    ? selectedType
    : (providerTypes[0] ?? '')

  const hasPendingInput = useMemo(
    () =>
      Object.values(argInput).some((v) => v.trim().length > 0) ||
      Object.values(passthroughInput).some((v) => v.trim().length > 0),
    [argInput, passthroughInput],
  )

  const dirty = useMemo(
    () => (data ? !mapsEqual(draft, data.defaults) || hasPendingInput : false),
    [data, draft, hasPendingInput],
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
    const builtin = BUILTIN_AGENT_TYPE_DEFAULTS[provider]
    if (builtin) {
      next[provider] = { ...builtin }
    } else {
      delete next[provider]
    }
    setArgsDraft((prev) => {
      const copy = { ...prev }
      delete copy[provider]
      return copy
    })
    setArgInput((prev) => {
      const copy = { ...prev }
      delete copy[provider]
      return copy
    })
    setPassthroughInput((prev) => {
      const copy = { ...prev }
      delete copy[provider]
      return copy
    })
    setEnvRows((prev) => {
      const copy = { ...prev }
      delete copy[provider]
      return copy
    })
    setCustomTypes((prev) => prev.filter((item) => item !== provider))
    if (!builtin && activeProvider === provider) {
      setSelectedType(data?.builtin_types[0] ?? 'codex')
    }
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
    if (!providerTypes.includes(key)) {
      setCustomTypes((prev) => [...prev, key])
    }
    setSelectedType(key)
    setAddingType(false)
    setNewTypeInput('')
    setNewTypeError('')
  }

  function addLaunchArg(provider: string, raw?: string) {
    const text = (raw ?? argInput[provider] ?? '').trim()
    if (!text) return
    const current = draft[provider]?.args ?? []
    updateProvider(provider, { args: [...current, text] })
    setArgInput((prev) => ({ ...prev, [provider]: '' }))
  }

  function removeLaunchArg(provider: string, index: number) {
    const current = draft[provider]?.args ?? []
    updateProvider(provider, { args: current.filter((_, i) => i !== index) })
  }

  function addPassthroughVar(provider: string, raw?: string) {
    const text = (raw ?? passthroughInput[provider] ?? '').trim()
    if (!text) return
    const current = draft[provider]?.env_passthrough ?? []
    if (!current.includes(text)) {
      updateProvider(provider, { env_passthrough: [...current, text] })
    }
    setPassthroughInput((prev) => ({ ...prev, [provider]: '' }))
  }

  function removePassthroughVar(provider: string, name: string) {
    const current = draft[provider]?.env_passthrough ?? []
    updateProvider(provider, { env_passthrough: current.filter((item) => item !== name) })
  }

  function getProviderEnvRows(provider: string, entry: AgentTypeDefault): EnvRow[] {
    return envRows[provider] ?? envMapToRows(entry.env)
  }

  function updateProviderEnvRows(provider: string, rows: EnvRow[]) {
    setEnvRows((prev) => ({ ...prev, [provider]: rows }))
    updateProvider(provider, { env: envRowsToMap(rows) })
  }

  function addEnvRow(provider: string, entry: AgentTypeDefault) {
    const current = getProviderEnvRows(provider, entry)
    const id = nextRowId
    setNextRowId((value) => value + 1)
    setEnvRows((prev) => ({ ...prev, [provider]: [...current, { id, key: '', value: '' }] }))
  }

  async function refreshProvider(provider: string) {
    setRefreshing((prev) => ({ ...prev, [provider]: true }))
    setError('')
    try {
      const refreshed = await agentTypeDefaultsService.refresh(provider)
      setData(refreshed)
      const updated = refreshed.defaults[provider]
      if (updated) {
        setDraft((prev) => ({
          ...prev,
          [provider]: {
            ...(prev[provider] ?? {}),
            discovered_models: updated.discovered_models,
            discovered_thought_levels: updated.discovered_thought_levels,
            permission_modes: updated.permission_modes,
            catalog_synced_at: updated.catalog_synced_at,
          },
        }))
      }
      const modelCount = updated?.discovered_models?.length ?? 0
      const thoughtCount = updated?.discovered_thought_levels?.length ?? 0
      notify(
        `${PROVIDER_META[provider]?.label ?? provider} 已同步：${modelCount} 个模型，${thoughtCount} 档思考强度`,
      )
    } catch (failure) {
      setError((failure as Error).message)
    } finally {
      setRefreshing((prev) => ({ ...prev, [provider]: false }))
    }
  }

  function resetDraft() {
    if (!data) return
    setDraft(data.defaults)
    setArgsDraft({})
    setArgInput({})
    setPassthroughInput({})
    setEnvRows({})
    setCustomTypes([])
    setError('')
    onDirty(false)
  }

  async function save() {
    if (!data) return
    setSaving(true)
    setError('')
    try {
      const merged: Record<string, AgentTypeDefault> = { ...draft }
      for (const [provider, raw] of Object.entries(argInput)) {
        const text = raw.trim()
        if (!text) continue
        const current = merged[provider] ?? {}
        merged[provider] = { ...current, args: [...(current.args ?? []), text] }
      }
      for (const [provider, raw] of Object.entries(passthroughInput)) {
        const text = raw.trim()
        if (!text) continue
        const current = merged[provider] ?? {}
        const list = current.env_passthrough ?? []
        if (!list.includes(text)) {
          merged[provider] = { ...current, env_passthrough: [...list, text] }
        }
      }
      const saved = await agentTypeDefaultsService.save(normalizeMap(merged))
      setData(saved)
      setDraft(saved.defaults)
      setArgsDraft({})
      setArgInput({})
      setPassthroughInput({})
      setEnvRows({})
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

  const provider = activeProvider
  const meta = PROVIDER_META[provider]
  const displayName = meta?.label ?? provider
  const isBuiltin = data.builtin_types.includes(provider)
  const agents = data.configured_agents[provider] ?? []
  const discovered = data.discovered_options[provider]
  const entry = draft[provider] ?? {}
  const persistedEntry = data.defaults[provider]
  const modelChoices =
    (entry.discovered_models?.length ? entry.discovered_models : undefined) ??
    (persistedEntry?.discovered_models?.length ? persistedEntry.discovered_models : undefined) ??
    discovered?.models
  const thoughtChoices =
    (entry.discovered_thought_levels?.length ? entry.discovered_thought_levels : undefined) ??
    (persistedEntry?.discovered_thought_levels?.length
      ? persistedEntry.discovered_thought_levels
      : undefined) ??
    discovered?.thought_levels
  const permissionModes = entry.permission_modes ?? persistedEntry?.permission_modes ?? []
  const syncedAt = entry.catalog_synced_at ?? persistedEntry?.catalog_synced_at
  const timeouts = entry.timeouts ?? DEFAULT_AGENT_TIMEOUTS
  const isRefreshing = Boolean(refreshing[provider])
  const isConfigured = isBuiltin
    ? !entryEqual(entry, BUILTIN_AGENT_TYPE_DEFAULTS[provider])
    : hasAnyValue(entry)
  const panelId = `${baseId}-panel-${provider}`
  const rows = getProviderEnvRows(provider, entry)

  return (
    <div className="agent-type-defaults">
      {error && (
        <Alert severity="error" className="agent-type-defaults-error">
          {error}
        </Alert>
      )}

      <div className="agent-type-tabs-bar">
        <Tabs
          aria-label="Agent 类型"
          variant="scrollable"
          scrollButtons="auto"
          value={provider || false}
          onChange={(_, next) => setSelectedType(String(next))}
        >
          {providerTypes.map((key) => {
            const tabMeta = PROVIDER_META[key]
            const modified = !entryEqual(draft[key] ?? {}, data.defaults[key])
            return (
              <Tab
                key={key}
                value={key}
                aria-controls={`${baseId}-panel-${key}`}
                label={
                  <span className="agent-type-tab-label">
                    <span className="agent-type-tab-icon" aria-hidden="true">
                      {tabMeta ? (
                        <img src={tabMeta.icon} alt="" width={15} height={15} />
                      ) : (
                        <Bot size={14} />
                      )}
                    </span>
                    <span>{tabMeta?.label ?? key}</span>
                    {modified && (
                      <span
                        className="agent-type-tab-dot"
                        title="有未保存修改"
                        aria-label="未保存"
                      />
                    )}
                  </span>
                }
              />
            )
          })}
        </Tabs>
        <button
          type="button"
          className="agent-type-tab-add"
          aria-label="添加自定义 Agent 类型"
          disabled={saving}
          onClick={() => setAddingType((v) => !v)}
        >
          <Plus size={14} aria-hidden="true" />
          <span>自定义</span>
        </button>
      </div>

      {addingType && (
        <div className="agent-type-add-inline">
          <TextField
            size="small"
            value={newTypeInput}
            placeholder="输入类型标识，例如 opencode、cursor"
            disabled={saving}
            error={Boolean(newTypeError)}
            helperText={
              newTypeError ||
              '添加后可在 Agent 设置的“Agent 类型”中选择（小写字母、数字、- 或 _）'
            }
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
      )}

      {provider && (
        <div id={panelId} role="tabpanel" className="agent-type-panel">
          <div className="agent-type-panel-head">
            <div className="agent-type-panel-identity">
              <div className="agent-type-panel-title">
                <strong>{displayName}</strong>
                <code className="agent-type-key">{provider}</code>
              </div>
              <p className="agent-type-panel-sub">
                {agents.length > 0
                  ? `关联 Agent：${agents.join('、')}`
                  : '尚未创建此类型 Agent，预设将在创建后生效'}
              </p>
            </div>
            <div className="agent-type-panel-actions">
              <Button
                size="small"
                variant="outlined"
                disabled={saving || isRefreshing}
                aria-label={`刷新 ${displayName} 模型与思考`}
                startIcon={
                  <RefreshCw
                    size={13}
                    aria-hidden="true"
                    className={isRefreshing ? 'agent-type-spin' : undefined}
                  />
                }
                onClick={() => void refreshProvider(provider)}
              >
                {isRefreshing ? '正在刷新…' : '刷新模型与思考'}
              </Button>
              {(isConfigured || (!isBuiltin && agents.length === 0)) && (
                <Button
                  size="small"
                  variant="text"
                  disabled={saving}
                  startIcon={<RotateCcw size={13} aria-hidden="true" />}
                  onClick={() => clearProvider(provider)}
                >
                  {!isBuiltin && agents.length === 0 ? '移除' : '恢复默认'}
                </Button>
              )}
            </div>
          </div>

          <section className="agent-type-section" aria-label="模型与思考">
            <div className="agent-type-section-head">
              <h3>模型与思考</h3>
              <span className="agent-type-meta">
                {syncedAt
                  ? `已缓存 ${modelChoices?.length ?? 0} 个模型 · ${thoughtChoices?.length ?? 0} 档思考`
                  : '尚未同步原生能力'}
              </span>
            </div>
            <div className="agent-type-two-col">
              <div className="agent-type-field">
                <label className="agent-type-field-label">默认模型</label>
                <ProviderChoice
                  label={`${displayName} 默认模型`}
                  choices={modelChoices}
                  value={entry.model}
                  placeholder={meta?.modelPlaceholder ?? '输入模型 ID（留空使用 CLI 默认）'}
                  maxLength={512}
                  disabled={saving}
                  onChange={(model) => updateProvider(provider, { model })}
                />
                <p className="agent-type-field-hint">
                  留空使用 CLI 默认；其他聊天窗口直接使用此处缓存的模型列表。
                </p>
              </div>
              <div className="agent-type-field">
                <label className="agent-type-field-label">默认思考强度</label>
                <ProviderChoice
                  label={`${displayName} 默认思考强度`}
                  choices={thoughtChoices}
                  value={entry.reasoning_effort}
                  placeholder="例如 medium / high（留空使用 CLI 默认）"
                  maxLength={128}
                  disabled={saving}
                  onChange={(reasoning_effort) => updateProvider(provider, { reasoning_effort })}
                />
                <p className="agent-type-field-hint">
                  可选，使用 ACP 协商的思考强度 ID。
                </p>
              </div>
            </div>
          </section>

          <section className="agent-type-section" aria-label="权限与沙箱">
            <div className="agent-type-section-head">
              <h3>权限与沙箱</h3>
            </div>
            <div className="agent-type-stack">
              <div className="agent-type-inline-row">
                <div className="agent-type-inline-copy">
                  <label className="agent-type-field-label">默认权限模式</label>
                  <p className="agent-type-field-hint">
                    仅开放该类型支持的 Rein 统一权限模式，单个 Agent 未覆盖时继承。
                  </p>
                </div>
                <div className="agent-type-inline-control">
                  <Select
                    fullWidth
                    size="small"
                    displayEmpty
                    value={entry.permissions ?? ''}
                    disabled={saving}
                    inputProps={{ 'aria-label': `${displayName} 默认权限模式` }}
                    onChange={(event) =>
                      updateProvider(provider, {
                        permissions: (String(event.target.value) || null) as AgentPermissions | null,
                      })
                    }
                  >
                    <MenuItem value="">不覆盖（跟随系统默认：允许全部）</MenuItem>
                    {(Object.entries(permissionLabels) as [AgentPermissions, string][]).map(
                      ([id, label]) => {
                        const mapping = permissionModes.find((m) => m.policy === id)
                        const unsupported = mapping?.supported === false
                        return (
                          <MenuItem key={id} value={id} disabled={unsupported}>
                            {unsupported ? `${label}（当前类型不支持）` : label}
                          </MenuItem>
                        )
                      },
                    )}
                  </Select>
                </div>
              </div>

              <div className="agent-type-inline-row">
                <div className="agent-type-inline-copy">
                  <label className="agent-type-field-label">绕过沙箱</label>
                  <p className="agent-type-field-hint">
                    {meta?.bypassDescription ??
                      '仅在明确允许全部时生效。收紧权限会清除继承的绕过参数并重建进程。'}
                  </p>
                </div>
                <div className="agent-type-inline-switch">
                  <ButtonBase
                    role="switch"
                    aria-label={`${displayName} 绕过沙箱`}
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
                </div>
              </div>

              {(entry.bypass_sandbox ||
                (entry.bypass_sandbox_args && entry.bypass_sandbox_args.length > 0)) && (
                <div className="agent-type-field">
                  <label className="agent-type-field-label">自定义绕过参数</label>
                  <TextField
                    fullWidth
                    size="small"
                    value={argsDraft[provider] ?? (entry.bypass_sandbox_args ?? []).join(' ')}
                    placeholder={meta?.bypassArgsPlaceholder ?? '例如 --no-sandbox --yolo'}
                    disabled={saving}
                    slotProps={{
                      htmlInput: {
                        'aria-label': `${displayName} 自定义绕过参数`,
                        className: 'agent-type-mono-input',
                        maxLength: 512,
                      },
                    }}
                    onChange={(event) => {
                      const raw = event.target.value
                      setArgsDraft((prev) => ({ ...prev, [provider]: raw }))
                      updateProvider(provider, { bypass_sandbox_args: parseArgs(raw) })
                    }}
                  />
                  <p className="agent-type-field-hint">
                    可选，空格分隔的 CLI 启动参数；留空使用该类型的内置绕过策略。
                  </p>
                </div>
              )}

              {permissionModes.length > 0 && (
                <details className="agent-type-disclosure">
                  <summary className="agent-type-disclosure-summary">
                    <ChevronRight size={14} className="agent-type-disclosure-arrow" aria-hidden="true" />
                    <span>查看统一权限与 {displayName} 原生模式对照说明</span>
                    <span className="agent-type-disclosure-meta">
                      支持 {permissionModes.filter((m) => m.supported).length}/{permissionModes.length} 项
                    </span>
                  </summary>
                  <div
                    className="agent-type-perm-table"
                    role="region"
                    aria-label={`${displayName} 统一权限与原生模式对照`}
                  >
                    {permissionModes.map((mapping) => (
                      <div
                        key={mapping.policy}
                        className={`agent-type-perm-row${mapping.supported ? '' : ' is-unsupported'}`}
                      >
                        <span className="agent-type-perm-policy">
                          {permissionLabels[mapping.policy]}
                        </span>
                        <span className="agent-type-perm-native">
                          {!mapping.supported ? (
                            <span className="agent-type-perm-badge is-unsupported">不支持</span>
                          ) : mapping.native_mode ? (
                            <code className="agent-type-perm-badge">{mapping.native_mode}</code>
                          ) : (
                            <span className="agent-type-perm-badge">Rein 权限控制</span>
                          )}
                        </span>
                        <span className="agent-type-perm-note">{mapping.note}</span>
                      </div>
                    ))}
                  </div>
                </details>
              )}
            </div>
          </section>

          <section className="agent-type-section" aria-label="启动参数">
            <div className="agent-type-section-head">
              <h3>启动参数与环境</h3>
            </div>
            <div className="agent-type-stack">
              <div className="agent-type-field">
                <label className="agent-type-field-label" htmlFor={`${panelId}-command-input`}>
                  ACP 启动命令
                </label>
                <TextField
                  id={`${panelId}-command-input`}
                  fullWidth
                  size="small"
                  value={entry.command ?? ''}
                  placeholder={BUILTIN_AGENT_TYPE_DEFAULTS[provider]?.command ?? '例如 opencode'}
                  disabled={saving}
                  slotProps={{
                    htmlInput: {
                      'aria-label': `${displayName} ACP 启动命令`,
                      className: 'agent-type-mono-input',
                      maxLength: 512,
                    },
                  }}
                  onChange={(event) =>
                    updateProvider(provider, { command: event.target.value || null })
                  }
                />
                <p className="agent-type-field-hint">
                  此命令在本机运行，可访问本机进程有权读取的文件。
                </p>
              </div>

              <div className="agent-type-field">
                <label className="agent-type-field-label" htmlFor={`${panelId}-arg-input`}>
                  启动参数
                </label>
                {(entry.args ?? []).length > 0 && (
                  <div
                    className="agent-type-chip-list"
                    role="list"
                    aria-label={`${displayName} 已配置启动参数`}
                  >
                    {(entry.args ?? []).map((arg, index) => (
                      <span key={`${index}-${arg}`} role="listitem" className="agent-type-chip">
                        <code>{arg}</code>
                        <button
                          type="button"
                          className="agent-type-chip-remove"
                          aria-label={`移除参数 ${arg}`}
                          disabled={saving}
                          onClick={() => removeLaunchArg(provider, index)}
                        >
                          <X size={12} aria-hidden="true" />
                        </button>
                      </span>
                    ))}
                  </div>
                )}
                <div className="agent-type-inline-add">
                  <TextField
                    id={`${panelId}-arg-input`}
                    size="small"
                    fullWidth
                    value={argInput[provider] ?? ''}
                    placeholder={
                      BUILTIN_AGENT_TYPE_DEFAULTS[provider]?.args?.[0]
                        ? `输入参数后按回车添加，例如 ${BUILTIN_AGENT_TYPE_DEFAULTS[provider].args[0]}`
                        : '输入参数后按回车添加，例如 -y 或 acp'
                    }
                    disabled={saving}
                    slotProps={{
                      htmlInput: {
                        'aria-label': `${displayName} 启动参数`,
                        className: 'agent-type-mono-input',
                        maxLength: 512,
                      },
                    }}
                    onChange={(event) =>
                      setArgInput((prev) => ({ ...prev, [provider]: event.target.value }))
                    }
                    onKeyDown={(event) => {
                      if (event.key === 'Enter') {
                        event.preventDefault()
                        addLaunchArg(provider)
                      } else if (
                        event.key === 'Backspace' &&
                        !(argInput[provider] ?? '') &&
                        (entry.args ?? []).length > 0
                      ) {
                        removeLaunchArg(provider, (entry.args ?? []).length - 1)
                      }
                    }}
                  />
                  <Button
                    size="small"
                    variant="outlined"
                    disabled={saving || !(argInput[provider] ?? '').trim()}
                    onMouseDown={(event) => event.preventDefault()}
                    onClick={() => addLaunchArg(provider)}
                  >
                    添加
                  </Button>
                </div>
                {entry.command?.trim() && (
                  <p className="agent-type-cmd-preview">
                    <span>命令预览</span>
                    <code>{[entry.command.trim(), ...(entry.args ?? [])].join(' ')}</code>
                  </p>
                )}
              </div>

              <div className="agent-type-field">
                <div className="agent-type-field-head">
                  <div>
                    <label className="agent-type-field-label">环境变量</label>
                    <p className="agent-type-field-hint">
                      启动时直接注入的键值对，适合代理地址或本地路径配置。
                    </p>
                  </div>
                  <Button
                    size="small"
                    variant="outlined"
                    disabled={saving}
                    startIcon={<Plus size={13} aria-hidden="true" />}
                    onClick={() => addEnvRow(provider, entry)}
                  >
                    添加变量
                  </Button>
                </div>
                {rows.length === 0 ? (
                  <p className="agent-type-empty-hint">暂无自定义环境变量</p>
                ) : (
                  <div
                    className="agent-type-kv-list"
                    role="list"
                    aria-label={`${displayName} 环境变量`}
                  >
                    {rows.map((row, index) => (
                      <div key={row.id} role="listitem" className="agent-type-kv-row">
                        <TextField
                          size="small"
                          fullWidth
                          value={row.key}
                          placeholder="变量名，如 HTTP_PROXY"
                          disabled={saving}
                          slotProps={{
                            htmlInput: {
                              'aria-label': `${displayName} 环境变量名 ${index + 1}`,
                              className: 'agent-type-mono-input',
                              maxLength: 128,
                            },
                          }}
                          onChange={(event) => {
                            const next = rows.map((item) =>
                              item.id === row.id ? { ...item, key: event.target.value } : item,
                            )
                            updateProviderEnvRows(provider, next)
                          }}
                        />
                        <span className="agent-type-kv-eq" aria-hidden="true">
                          =
                        </span>
                        <TextField
                          size="small"
                          fullWidth
                          value={row.value}
                          placeholder="变量值，如 http://127.0.0.1:7890"
                          disabled={saving}
                          slotProps={{
                            htmlInput: {
                              'aria-label': `${displayName} 环境变量值 ${index + 1}`,
                              className: 'agent-type-mono-input',
                              maxLength: 4096,
                            },
                          }}
                          onChange={(event) => {
                            const next = rows.map((item) =>
                              item.id === row.id ? { ...item, value: event.target.value } : item,
                            )
                            updateProviderEnvRows(provider, next)
                          }}
                        />
                        <button
                          type="button"
                          className="agent-type-kv-remove"
                          aria-label={`删除环境变量 ${row.key || index + 1}`}
                          disabled={saving}
                          onClick={() => {
                            const next = rows.filter((item) => item.id !== row.id)
                            updateProviderEnvRows(provider, next)
                          }}
                        >
                          <Trash2 size={14} aria-hidden="true" />
                        </button>
                      </div>
                    ))}
                  </div>
                )}
              </div>

              <div className="agent-type-field">
                <label className="agent-type-field-label" htmlFor={`${panelId}-passthrough-input`}>
                  环境变量白名单
                </label>
                <p className="agent-type-field-hint">
                  仅填变量名，启动时从宿主机环境透传对应值（适合 API Key 等敏感变量）。
                </p>
                {(entry.env_passthrough ?? []).length > 0 && (
                  <div
                    className="agent-type-chip-list"
                    role="list"
                    aria-label={`${displayName} 已配置白名单变量`}
                  >
                    {(entry.env_passthrough ?? []).map((key) => (
                      <span key={key} role="listitem" className="agent-type-chip">
                        <code>{key}</code>
                        <button
                          type="button"
                          className="agent-type-chip-remove"
                          aria-label={`移除白名单变量 ${key}`}
                          disabled={saving}
                          onClick={() => removePassthroughVar(provider, key)}
                        >
                          <X size={12} aria-hidden="true" />
                        </button>
                      </span>
                    ))}
                  </div>
                )}
                <div className="agent-type-inline-add">
                  <TextField
                    id={`${panelId}-passthrough-input`}
                    size="small"
                    fullWidth
                    value={passthroughInput[provider] ?? ''}
                    placeholder="输入变量名后按回车添加，例如 OPENAI_API_KEY"
                    disabled={saving}
                    slotProps={{
                      htmlInput: {
                        'aria-label': `${displayName} 环境变量白名单`,
                        className: 'agent-type-mono-input',
                        maxLength: 128,
                      },
                    }}
                    onChange={(event) =>
                      setPassthroughInput((prev) => ({ ...prev, [provider]: event.target.value }))
                    }
                    onKeyDown={(event) => {
                      if (event.key === 'Enter') {
                        event.preventDefault()
                        addPassthroughVar(provider)
                      } else if (
                        event.key === 'Backspace' &&
                        !(passthroughInput[provider] ?? '') &&
                        (entry.env_passthrough ?? []).length > 0
                      ) {
                        const list = entry.env_passthrough ?? []
                        removePassthroughVar(provider, list[list.length - 1])
                      }
                    }}
                  />
                  <Button
                    size="small"
                    variant="outlined"
                    disabled={saving || !(passthroughInput[provider] ?? '').trim()}
                    onMouseDown={(event) => event.preventDefault()}
                    onClick={() => addPassthroughVar(provider)}
                  >
                    添加
                  </Button>
                </div>
              </div>
            </div>
          </section>

          <section className="agent-type-section agent-type-section-last" aria-label="超时设置">
            <details className="agent-type-disclosure">
              <summary className="agent-type-disclosure-summary">
                <ChevronRight size={14} className="agent-type-disclosure-arrow" aria-hidden="true" />
                <span>超时设置</span>
                <span className="agent-type-disclosure-meta">
                  启动 {timeouts.startup_seconds}s · 执行 {timeouts.turn_seconds}s · 取消{' '}
                  {timeouts.cancel_grace_seconds}s · 保活 {timeouts.idle_ttl_seconds}s
                </span>
              </summary>
              <div className="agent-type-timeouts-grid">
                {(
                  [
                    ['startup_seconds', '启动超时（秒）', 1],
                    ['turn_seconds', '单轮执行超时（秒）', 1],
                    ['cancel_grace_seconds', '取消宽限（秒）', 1],
                    ['idle_ttl_seconds', '空闲保活（秒）', 0],
                  ] as [keyof AgentTimeouts, string, number][]
                ).map(([field, label, min]) => (
                  <div key={field} className="agent-type-field">
                    <label
                      className="agent-type-field-label"
                      htmlFor={`${panelId}-timeout-${field}`}
                    >
                      {label}
                    </label>
                    <TextField
                      id={`${panelId}-timeout-${field}`}
                      size="small"
                      type="number"
                      fullWidth
                      value={timeouts[field]}
                      disabled={saving}
                      slotProps={{
                        htmlInput: {
                          'aria-label': `${displayName} ${label}`,
                          className: 'agent-type-mono-input',
                          min,
                          step: 1,
                        },
                      }}
                      onChange={(event) => {
                        const parsed = Number.parseInt(event.target.value, 10)
                        updateProvider(provider, {
                          timeouts: {
                            ...timeouts,
                            [field]: Number.isFinite(parsed) ? Math.max(min, parsed) : min,
                          },
                        })
                      }}
                    />
                  </div>
                ))}
              </div>
            </details>
          </section>
        </div>
      )}

      <div className="agent-type-footer">
        <span className="agent-type-footer-note">
          保存到 <code>agent-type-defaults.json</code> · 仅影响新会话
        </span>
        <div className="agent-type-footer-actions">
          {dirty && (
            <Button variant="outlined" disabled={saving} onClick={resetDraft}>
              放弃修改
            </Button>
          )}
          <Button variant="contained" disabled={!dirty || saving} onClick={() => void save()}>
            {saving ? '正在保存…' : '保存配置'}
          </Button>
        </div>
      </div>
    </div>
  )
}
