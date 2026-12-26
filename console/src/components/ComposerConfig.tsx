import { useCallback, useEffect, useRef, useState } from 'react'
import { Button, Popover, Stack, Tooltip } from '@mui/material'
import { Check, ChevronDown, ChevronRight, Clock, Cpu, Shield, Sparkles } from 'lucide-react'
import type { AgentPermissions } from '../localTypes'
import { permissionLabels } from '../services/agentConfigService'
import {
  acpConfig,
  type ConfigOption,
  type ConfigOverrides,
  type SessionConfiguration,
} from '../services/acpConfig'

const compactPermissionLabels: Record<AgentPermissions, string> = {
  workspace_write: '请求审批',
  approve_for_me: '自动审批',
  full_access: '允许全部',
  read_only: '仅只读',
}

const nativeModeCandidates: Record<AgentPermissions, string[]> = {
  workspace_write: ['workspace-write', 'default'],
  approve_for_me: ['agent', 'accept-edits'],
  full_access: ['agent-full-access', 'full-access', 'bypassPermissions', 'auto'],
  read_only: ['read-only'],
}

const semantic = (option: ConfigOption) =>
  option.category as 'model' | 'thought_level' | 'mode' | undefined
const isSemantic = (option: ConfigOption) =>
  option.category === 'model' || option.category === 'thought_level' || option.category === 'mode'

function optionLabel(option: ConfigOption): string {
  if (option.category === 'model') return '模型'
  if (option.category === 'thought_level') return '思考强度'
  if (option.category === 'mode') return option.name || '模式'
  return option.name
}

function cleanChoiceName(option: ConfigOption, name: string): string {
  if (option.category === 'thought_level') {
    return name.replace(/^Thinking:\s*/i, '')
  }
  return name
}

function shortModelName(name: string): string {
  // Strip redundant provider prefix like "yicloud/" and matching trailing "(YiCloud)" for compact pill display
  const prefixMatch = name.match(/^([a-z0-9_-]+)\//i)
  let trimmed = prefixMatch ? name.slice(prefixMatch[0].length) : name
  if (prefixMatch) {
    const provider = prefixMatch[1].toLowerCase()
    const suffixMatch = trimmed.match(/\s*\(([^)]+)\)\s*$/)
    if (suffixMatch && suffixMatch[1].trim().toLowerCase() === provider) {
      trimmed = trimmed.slice(0, -suffixMatch[0].length)
    }
  }
  return trimmed.trim() || name
}

function explicitDesired(option: ConfigOption, value: ConfigOverrides): string | boolean | undefined {
  if (isSemantic(option)) return value[semantic(option)!] ?? undefined
  return value.options?.[option.id]?.value
}

function selected(option: ConfigOption, value: ConfigOverrides): string | boolean {
  return explicitDesired(option, value) ?? option.currentValue
}

function patch(option: ConfigOption, choice: string | boolean): ConfigOverrides {
  if (isSemantic(option) && typeof choice === 'string') return { [semantic(option)!]: choice }
  return {
    options: {
      [option.id]:
        typeof choice === 'boolean' ? { type: 'boolean', value: choice } : { value: choice },
    },
  }
}

function flatChoices(option: ConfigOption) {
  if (option.type !== 'select') return []
  return option.options.flatMap((item) => ('options' in item ? item.options : [item]))
}

type LoadState = {
  scope: string
  options: ConfigOption[]
  baseline?: ConfigOverrides
  agentPermissions?: AgentPermissions
  agentReadOnlyMode?: string | null
  state?: SessionConfiguration
  loading: boolean
  error: string
  uncreated: boolean
}

export function ComposerConfig({
  agent,
  session,
  active,
  draft,
  onDraft,
  onUpdated,
}: {
  agent: string
  session: string
  active: boolean
  draft: ConfigOverrides
  onDraft: (value: ConfigOverrides) => void
  onUpdated?: (state: SessionConfiguration) => void
}) {
  const scope = `${agent}:${session}:${active}`
  const emptyState = (loading: boolean): LoadState => ({
    scope,
    options: [],
    loading,
    error: '',
    uncreated: false,
  })
  const [loaded, setLoaded] = useState<LoadState>(() => emptyState(true))
  const [reloadNonce, setReloadNonce] = useState(0)
  const [busy, setBusy] = useState(false)
  const [menuAnchor, setMenuAnchor] = useState<HTMLElement | null>(null)
  const [hoveredModel, setHoveredModel] = useState<{ value: string; top: number } | null>(null)
  const [permAnchor, setPermAnchor] = useState<HTMLElement | null>(null)
  const [hoveredPerm, setHoveredPerm] = useState<{ value: AgentPermissions; top: number } | null>(null)
  const modelsRef = useRef<HTMLDivElement | null>(null)
  const permsRef = useRef<HTMLDivElement | null>(null)
  const probedScopes = useRef(new Set<string>())

  const current = loaded.scope === scope ? loaded : emptyState(true)
  const { options, baseline, agentPermissions, agentReadOnlyMode, state, loading, error, uncreated } = current

  const setError = useCallback(
    (message: string) =>
      setLoaded((previous) => ({
        ...(previous.scope === scope
          ? previous
          : { scope, options: [], loading: false, error: '', uncreated: false }),
        loading: false,
        error: message,
      })),
    [scope],
  )

  useEffect(() => {
    const controller = new AbortController()
    let cancelled = false

    const loadCapabilities = async (markUncreated: boolean) => {
      const result = await acpConfig.capabilities(agent, controller.signal)
      if (cancelled) return
      const needsProbe = !result.capabilities?.known || result.stale
      if (needsProbe) {
        setLoaded({
          scope,
          options: result.config_options,
          baseline: result.baseline,
          agentPermissions: result.permissions,
          agentReadOnlyMode: result.read_only_mode,
          loading: true,
          error: '',
          uncreated: markUncreated,
        })
        try {
          const probed = await acpConfig.probe(agent)
          if (cancelled) return
          probedScopes.current.add(agent)
          setLoaded({
            scope,
            options: probed.config_options,
            baseline: probed.baseline ?? result.baseline,
            agentPermissions: probed.permissions ?? result.permissions,
            agentReadOnlyMode: probed.read_only_mode ?? result.read_only_mode,
            loading: false,
            error: '',
            uncreated: markUncreated,
          })
        } catch (probeErr) {
          if (cancelled) return
          setLoaded({
            scope,
            options: result.config_options,
            baseline: result.baseline,
            agentPermissions: result.permissions,
            agentReadOnlyMode: result.read_only_mode,
            loading: false,
            error: probeErr instanceof Error ? probeErr.message : String(probeErr),
            uncreated: markUncreated,
          })
        }
        return
      }
      setLoaded({
        scope,
        options: result.config_options,
        baseline: result.baseline,
        agentPermissions: result.permissions,
        agentReadOnlyMode: result.read_only_mode,
        loading: false,
        error: '',
        uncreated: markUncreated,
      })
    }

    const run = async () => {
      try {
        if (session) {
          try {
            const result = await acpConfig.session(session, controller.signal)
            if (cancelled) return
            if (result.available.length === 0) {
              const caps = await acpConfig.capabilities(agent, controller.signal)
              if (cancelled) return
              if (!caps.capabilities?.known || caps.stale) {
                setLoaded({
                  scope,
                  state: result,
                  options: [],
                  agentPermissions: result.permissions ?? caps.permissions,
                  agentReadOnlyMode: result.read_only_mode ?? caps.read_only_mode,
                  loading: true,
                  error: '',
                  uncreated: false,
                })
                const probed = await acpConfig.probe(agent)
                if (cancelled) return
                setLoaded({
                  scope,
                  state: result,
                  options: probed.config_options,
                  agentPermissions: probed.permissions ?? result.permissions ?? caps.permissions,
                  agentReadOnlyMode: probed.read_only_mode ?? result.read_only_mode ?? caps.read_only_mode,
                  loading: false,
                  error: '',
                  uncreated: false,
                })
                return
              }
            }
            setLoaded({
              scope,
              state: result,
              options: result.available,
              agentPermissions: result.permissions,
              agentReadOnlyMode: result.read_only_mode,
              loading: false,
              error: '',
              uncreated: false,
            })
            return
          } catch (failure) {
            if (cancelled || !String(failure).includes('session not found')) throw failure
            await loadCapabilities(true)
            return
          }
        }
        await loadCapabilities(false)
      } catch (failure) {
        if (!cancelled) {
          setLoaded({
            scope,
            options: [],
            loading: false,
            error: failure instanceof Error ? failure.message : String(failure),
            uncreated: false,
          })
        }
      }
    }

    void run()
    return () => {
      cancelled = true
      controller.abort()
    }
  }, [agent, session, active, scope, reloadNonce])

  async function update(value: ConfigOverrides) {
    setError('')
    if (!session || uncreated) {
      const next: ConfigOverrides = {
        ...draft,
        ...value,
        options: { ...draft.options, ...value.options },
      }
      if (value.model && value.model !== draft.model && !value.thought_level) {
        delete next.thought_level
      }
      onDraft(next)
      return
    }
    if (!state) return
    setBusy(true)
    try {
      const result = await acpConfig.update(session, value, state.revision, false)
      setLoaded({
        scope,
        state: result,
        options: result.available,
        agentPermissions: result.permissions,
        agentReadOnlyMode: result.read_only_mode,
        loading: false,
        error: '',
        uncreated: false,
      })
      onUpdated?.(result)
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : String(failure))
    } finally {
      setBusy(false)
    }
  }

  const isExistingSession = Boolean(session && !uncreated)
  const newSessionDesired: ConfigOverrides = {
    ...baseline,
    ...draft,
    options: { ...baseline?.options, ...draft.options },
  }
  if (draft.model && draft.model !== baseline?.model && !draft.thought_level) {
    delete newSessionDesired.thought_level
  }
  const desired = isExistingSession ? (state?.desired ?? {}) : newSessionDesired
  const modelOption = options.find((o) => o.category === 'model')
  const thoughtOption = options.find((o) => o.category === 'thought_level')
  const modeOption = options.find((o) => o.category === 'mode')
  const toolbarOptions = [modelOption, thoughtOption].filter(
    (o): o is ConfigOption => Boolean(o),
  )

  const invalidSelections = toolbarOptions
    .filter((option) => {
      if (option.type !== 'select') return false
      const explicit = explicitDesired(option, desired)
      if (explicit === undefined) return false
      return !flatChoices(option).some((c) => c.value === String(explicit))
    })
    .map((option) => `${optionLabel(option)}=${String(explicitDesired(option, desired))}`)

  const waiting =
    isExistingSession &&
    toolbarOptions.some((option) => selected(option, desired) !== option.currentValue)
  const disabled = busy || (!!session && !state && !uncreated)

  function renderNativePill(option: ConfigOption) {
    const label = optionLabel(option)
    const currentValue = String(selected(option, desired))
    const choices = flatChoices(option)
    const invalid = option.type === 'select' && !choices.some((item) => item.value === currentValue)
    const currentChoice = choices.find((item) => item.value === currentValue)
    const tooltipText = currentChoice?.description
      ? `${label}：${currentChoice.name} — ${currentChoice.description}`
      : `${label}：${currentChoice?.name ?? currentValue}`
    const displayText =
      option.type === 'boolean'
        ? `${label} · ${currentValue === 'true' ? '开' : '关'}`
        : invalid
          ? `${currentValue}（已失效）`
          : cleanChoiceName(option, currentChoice?.name ?? currentValue)

    return (
      <Tooltip key={option.id} title={tooltipText} enterDelay={350}>
        <label
          className={`composer-pill composer-pill-${option.category ?? 'other'}${disabled ? ' is-disabled' : ''}${invalid ? ' is-invalid' : ''}`}
        >
          <span className="composer-pill-icon">
            {option.category === 'thought_level' ? (
              <Sparkles size={13} aria-hidden="true" />
            ) : (
              <Shield size={13} aria-hidden="true" />
            )}
          </span>
          <span className="composer-pill-label">{displayText}</span>
          <ChevronDown size={12} className="composer-pill-chevron" aria-hidden="true" />
          <select
            className="composer-pill-select"
            aria-label={label}
            value={currentValue}
            disabled={disabled}
            onChange={(event) =>
              void update(
                patch(
                  option,
                  option.type === 'boolean' ? event.target.value === 'true' : event.target.value,
                ),
              )
            }
          >
            {option.type === 'boolean' ? (
              <>
                <option value="true">{label} · 开</option>
                <option value="false">{label} · 关</option>
              </>
            ) : (
              <>
                {invalid && <option value={currentValue}>{currentValue}（已失效）</option>}
                {option.options.map((item) =>
                  'options' in item ? (
                    <optgroup label={item.name} key={item.group}>
                      {item.options.map((choice) => (
                        <option key={choice.value} value={choice.value}>
                          {cleanChoiceName(option, choice.name)}
                        </option>
                      ))}
                    </optgroup>
                  ) : (
                    <option key={item.value} value={item.value}>
                      {cleanChoiceName(option, item.name)}
                    </option>
                  ),
                )}
              </>
            )}
          </select>
        </label>
      </Tooltip>
    )
  }

  function renderModelThoughtControl() {
    if (!modelOption || modelOption.type !== 'select') {
      return thoughtOption ? renderNativePill(thoughtOption) : null
    }
    const modelValue = String(selected(modelOption, desired))
    const modelChoices = flatChoices(modelOption)
    const modelInvalid = !modelChoices.some((c) => c.value === modelValue)
    const currentModelChoice = modelChoices.find((c) => c.value === modelValue)
    const modelShort = modelInvalid
      ? `${modelValue}（已失效）`
      : shortModelName(currentModelChoice?.name ?? modelValue)

    const thoughtChoices =
      thoughtOption && thoughtOption.type === 'select' ? flatChoices(thoughtOption) : []
    const thoughtValue = thoughtOption ? String(selected(thoughtOption, desired)) : undefined
    const currentThoughtChoice = thoughtChoices.find((c) => c.value === thoughtValue)
    const thoughtLabel =
      thoughtOption && thoughtValue
        ? cleanChoiceName(thoughtOption, currentThoughtChoice?.name ?? thoughtValue)
        : ''

    const tooltipText = [
      `模型：${currentModelChoice?.name ?? modelValue}`,
      thoughtLabel ? `思考强度：${thoughtLabel}` : '',
    ]
      .filter(Boolean)
      .join(' · ')

    const showThoughtPanel = thoughtChoices.length > 0 && hoveredModel !== null

    function closeMenu() {
      setMenuAnchor(null)
      setHoveredModel(null)
    }

    function openThoughtFor(value: string, element: HTMLElement) {
      const list = modelsRef.current
      const top = list
        ? Math.max(0, element.getBoundingClientRect().top - list.getBoundingClientRect().top)
        : 0
      setHoveredModel({ value, top })
    }

    return (
      <>
        <Tooltip title={tooltipText} enterDelay={350}>
          <button
            type="button"
            className={`composer-pill composer-pill-model${menuAnchor ? ' is-open' : ''}${disabled ? ' is-disabled' : ''}${modelInvalid ? ' is-invalid' : ''}`}
            aria-label="模型与思考强度"
            aria-haspopup="menu"
            aria-expanded={Boolean(menuAnchor)}
            disabled={disabled}
            onClick={(event) => {
              setHoveredModel(null)
              setMenuAnchor(event.currentTarget)
            }}
          >
            <span className="composer-pill-icon">
              <Cpu size={13} aria-hidden="true" />
            </span>
            <span className="composer-pill-label">{modelShort}</span>
            {thoughtLabel && <span className="composer-pill-thought">{thoughtLabel}</span>}
            <ChevronDown size={12} className="composer-pill-chevron" aria-hidden="true" />
          </button>
        </Tooltip>

        <Popover
          open={Boolean(menuAnchor)}
          anchorEl={menuAnchor}
          onClose={closeMenu}
          anchorOrigin={{ vertical: 'top', horizontal: 'left' }}
          transformOrigin={{ vertical: 'bottom', horizontal: 'left' }}
          slotProps={{
            paper: {
              className: 'composer-cascade-popover',
              elevation: 3,
            },
          }}
        >
          <div
            className="composer-cascade"
            role="menu"
            aria-label="选择模型与思考强度"
            onMouseLeave={() => setHoveredModel(null)}
          >
            <div className="composer-cascade-models" ref={modelsRef}>
              <div className="composer-cascade-header">模型</div>
              {modelOption.options.map((item) =>
                'options' in item ? (
                  <div key={item.group} className="composer-cascade-group">
                    <div className="composer-cascade-group-label">{item.name}</div>
                    {item.options.map((choice) => {
                      const isCurrent = choice.value === modelValue
                      const isHovered = hoveredModel?.value === choice.value
                      return (
                        <button
                          key={choice.value}
                          type="button"
                          role="menuitemradio"
                          aria-checked={isCurrent}
                          className={`composer-cascade-item${isCurrent ? ' is-selected' : ''}${isHovered ? ' is-hovered' : ''}`}
                          onMouseEnter={(e) => openThoughtFor(choice.value, e.currentTarget)}
                          onFocus={(e) => openThoughtFor(choice.value, e.currentTarget)}
                          onClick={() => {
                            void update({ model: choice.value })
                            closeMenu()
                          }}
                        >
                          <span className="composer-cascade-check">
                            {isCurrent && <Check size={13} aria-hidden="true" />}
                          </span>
                          <span className="composer-cascade-name" title={choice.name}>
                            {shortModelName(choice.name)}
                          </span>
                          {thoughtChoices.length > 0 && (
                            <ChevronRight size={12} className="composer-cascade-arrow" aria-hidden="true" />
                          )}
                        </button>
                      )
                    })}
                  </div>
                ) : (
                  (() => {
                    const isCurrent = item.value === modelValue
                    const isHovered = hoveredModel?.value === item.value
                    return (
                      <button
                        key={item.value}
                        type="button"
                        role="menuitemradio"
                        aria-checked={isCurrent}
                        className={`composer-cascade-item${isCurrent ? ' is-selected' : ''}${isHovered ? ' is-hovered' : ''}`}
                        onMouseEnter={(e) => openThoughtFor(item.value, e.currentTarget)}
                        onFocus={(e) => openThoughtFor(item.value, e.currentTarget)}
                        onClick={() => {
                          void update({ model: item.value })
                          closeMenu()
                        }}
                      >
                        <span className="composer-cascade-check">
                          {isCurrent && <Check size={13} aria-hidden="true" />}
                        </span>
                        <span className="composer-cascade-name" title={item.name}>
                          {shortModelName(item.name)}
                        </span>
                        {thoughtChoices.length > 0 && (
                          <ChevronRight size={12} className="composer-cascade-arrow" aria-hidden="true" />
                        )}
                      </button>
                    )
                  })()
                ),
              )}
            </div>

            {showThoughtPanel && thoughtOption && hoveredModel && (
              <div
                className="composer-cascade-thoughts-wrap"
                style={{ top: `${Math.max(0, Math.min(hoveredModel.top, 96))}px` }}
              >
                <div className="composer-cascade-thoughts" aria-label="思考强度">
                  <div className="composer-cascade-header">
                    <Sparkles size={11} aria-hidden="true" />
                    <span>思考强度</span>
                  </div>
                  {thoughtChoices.map((choice) => {
                    const isSelected =
                      hoveredModel.value === modelValue && choice.value === thoughtValue
                    return (
                      <button
                        key={choice.value}
                        type="button"
                        role="menuitemradio"
                        aria-checked={isSelected}
                        className={`composer-cascade-item${isSelected ? ' is-selected' : ''}`}
                        title={choice.description}
                        onClick={() => {
                          void update({
                            model: hoveredModel.value,
                            thought_level: choice.value,
                          })
                          closeMenu()
                        }}
                      >
                        <span className="composer-cascade-check">
                          {isSelected && <Check size={13} aria-hidden="true" />}
                        </span>
                        <span className="composer-cascade-name">
                          {cleanChoiceName(thoughtOption, choice.name)}
                        </span>
                      </button>
                    )
                  })}
                </div>
              </div>
            )}
          </div>
        </Popover>
      </>
    )
  }

  function availablePermissions(): {
    id: AgentPermissions
    label: string
    nativeName: string
    detail: string
  }[] {
    const modeChoices = modeOption && modeOption.type === 'select' ? flatChoices(modeOption) : []
    if (!modeOption || modeChoices.length === 0) {
      return [
        {
          id: 'full_access',
          label: permissionLabels.full_access,
          nativeName: 'Full access',
          detail: '原生无权限模式',
        },
      ]
    }
    const items: {
      id: AgentPermissions
      label: string
      nativeName: string
      detail: string
    }[] = []
    for (const [id, label] of Object.entries(permissionLabels) as [AgentPermissions, string][]) {
      const candidates =
        id === 'read_only' && agentReadOnlyMode?.trim()
          ? [agentReadOnlyMode.trim(), ...nativeModeCandidates.read_only]
          : nativeModeCandidates[id]
      const matched = candidates
        .map((candidate) => modeChoices.find((c) => c.value === candidate))
        .find((c): c is NonNullable<typeof c> => Boolean(c))
      if (matched) {
        const detail =
          id === 'full_access' && matched.value === 'auto'
            ? '原生 Auto 仍会弹窗确认的操作也会由 Rein 自动回复允许（AllowOnce），整体效果等价于全自动 Turbo，同时保留随时在 Rein 里收紧权限的能力。'
            : matched.description || matched.value
        items.push({
          id,
          label,
          nativeName: matched.name,
          detail,
        })
      }
    }
    return items
  }

  function renderPermissionsPill() {
    if (loading && options.length === 0) return null
    const permItems = availablePermissions()
    if (permItems.length === 0) return null
    const defaultPermission: AgentPermissions = agentPermissions ?? 'workspace_write'
    const requestedPermission: AgentPermissions = desired.permissions ?? defaultPermission
    const activeItem =
      permItems.find((item) => item.id === requestedPermission) ?? permItems[0]
    const currentPermission = activeItem.id
    const shortLabel = compactPermissionLabels[currentPermission] ?? activeItem.label
    const buttonTooltip = `${activeItem.label} · 原生：${activeItem.nativeName}`

    function closePermMenu() {
      setPermAnchor(null)
      setHoveredPerm(null)
    }

    function openPermHint(value: AgentPermissions, element: HTMLElement) {
      const list = permsRef.current
      const top = list
        ? Math.max(0, element.getBoundingClientRect().top - list.getBoundingClientRect().top)
        : 0
      setHoveredPerm({ value, top })
    }

    const hoveredItem = hoveredPerm
      ? permItems.find((item) => item.id === hoveredPerm.value)
      : null

    return (
      <>
        <Tooltip title={buttonTooltip} enterDelay={350}>
          <button
            type="button"
            className={`composer-pill composer-pill-mode${permAnchor ? ' is-open' : ''}${disabled ? ' is-disabled' : ''}`}
            aria-label="权限模式"
            aria-haspopup="menu"
            aria-expanded={Boolean(permAnchor)}
            disabled={disabled}
            onClick={(event) => {
              setHoveredPerm(null)
              setPermAnchor(event.currentTarget)
            }}
          >
            <span className="composer-pill-icon">
              <Shield size={13} aria-hidden="true" />
            </span>
            <span className="composer-pill-label">{shortLabel}</span>
            <ChevronDown size={12} className="composer-pill-chevron" aria-hidden="true" />
          </button>
        </Tooltip>

        <Popover
          open={Boolean(permAnchor)}
          anchorEl={permAnchor}
          onClose={closePermMenu}
          anchorOrigin={{ vertical: 'top', horizontal: 'left' }}
          transformOrigin={{ vertical: 'bottom', horizontal: 'left' }}
          slotProps={{
            paper: {
              className: 'composer-cascade-popover',
              elevation: 3,
            },
          }}
        >
          <div
            className="composer-cascade"
            role="menu"
            aria-label="选择权限模式"
            onMouseLeave={() => setHoveredPerm(null)}
          >
            <div className="composer-cascade-permissions" ref={permsRef}>
              <div className="composer-cascade-header">
                <Shield size={11} aria-hidden="true" />
                <span>权限模式</span>
              </div>
              {permItems.map((item) => {
                const isCurrent = item.id === currentPermission
                const isHovered = hoveredPerm?.value === item.id
                return (
                  <button
                    key={item.id}
                    type="button"
                    role="menuitemradio"
                    aria-checked={isCurrent}
                    className={`composer-cascade-item${isCurrent ? ' is-selected' : ''}${isHovered ? ' is-hovered' : ''}`}
                    onMouseEnter={(e) => openPermHint(item.id, e.currentTarget)}
                    onFocus={(e) => openPermHint(item.id, e.currentTarget)}
                    onClick={() => {
                      void update({ permissions: item.id })
                      closePermMenu()
                    }}
                  >
                    <span className="composer-cascade-check">
                      {isCurrent && <Check size={13} aria-hidden="true" />}
                    </span>
                    <span className="composer-cascade-name">{item.label}</span>
                    <ChevronRight
                      size={12}
                      className="composer-cascade-arrow"
                      aria-hidden="true"
                    />
                  </button>
                )
              })}
            </div>

            {hoveredPerm && hoveredItem && (
              <div
                className="composer-perm-hint-wrap"
                style={{ top: `${Math.max(0, Math.min(hoveredPerm.top, 88))}px` }}
              >
                <div className="composer-perm-hint" role="tooltip">
                  <div className="composer-perm-hint-native">原生：{hoveredItem.nativeName}</div>
                  {hoveredItem.detail && (
                    <p className="composer-perm-hint-desc">{hoveredItem.detail}</p>
                  )}
                </div>
              </div>
            )}
          </div>
        </Popover>
      </>
    )
  }

  return (
    <div className="composer-config" aria-label="ACP 会话配置">
      {loading && toolbarOptions.length === 0 && (
        <small className="composer-config-note" role="status">
          加载配置…
        </small>
      )}
      {renderModelThoughtControl()}
      {renderPermissionsPill()}
      {waiting && (
        <Tooltip title="配置已修改，将在下一轮生效" enterDelay={150}>
          <span
            className="composer-pending-indicator"
            role="status"
            aria-label="下一轮生效"
          >
            <Clock size={13} aria-hidden="true" />
          </span>
        </Tooltip>
      )}
      {invalidSelections.length > 0 && (
        <small role="alert">配置已失效（{invalidSelections.join('，')}），请重新选择</small>
      )}
      {error && (
        <Stack direction="row" spacing={0.5} sx={{ alignItems: 'center' }}>
          <small role="alert" className="composer-config-error" title={error}>
            配置加载失败
          </small>
          <Button
            size="small"
            disabled={busy || loading}
            onClick={() => setReloadNonce((n) => n + 1)}
            sx={{ minWidth: 0, px: 0.75, py: 0, fontSize: '11px', lineHeight: 1.5 }}
          >
            重试
          </Button>
        </Stack>
      )}
    </div>
  )
}
