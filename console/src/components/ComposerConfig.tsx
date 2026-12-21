import { useCallback, useEffect, useRef, useState } from 'react'
import { Button, Stack, Tooltip } from '@mui/material'
import { ChevronDown, Cpu, Shield, Sparkles } from 'lucide-react'
import {
  acpConfig,
  type ConfigOption,
  type ConfigOverrides,
  type SessionConfiguration,
} from '../services/acpConfig'

const semantic = (option: ConfigOption) =>
  option.category as 'model' | 'thought_level' | 'mode' | undefined
const isSemantic = (option: ConfigOption) =>
  option.category === 'model' || option.category === 'thought_level' || option.category === 'mode'

const categoryOrder: Record<string, number> = {
  model: 0,
  thought_level: 1,
  mode: 2,
}

function optionLabel(option: ConfigOption): string {
  if (option.category === 'model') return '模型'
  if (option.category === 'thought_level') return '思考强度'
  if (option.category === 'mode') return option.name || '模式'
  return option.name
}

function CategoryIcon({ category }: { category?: string }) {
  if (category === 'model') return <Cpu size={13} aria-hidden="true" />
  if (category === 'thought_level') return <Sparkles size={13} aria-hidden="true" />
  return <Shield size={13} aria-hidden="true" />
}

function cleanChoiceName(option: ConfigOption, name: string): string {
  if (option.category === 'thought_level') {
    return name.replace(/^Thinking:\s*/i, '')
  }
  return name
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
}: {
  agent: string
  session: string
  active: boolean
  draft: ConfigOverrides
  onDraft: (value: ConfigOverrides) => void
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
  const probedScopes = useRef(new Set<string>())

  const current = loaded.scope === scope ? loaded : emptyState(true)
  const { options, state, loading, error, uncreated } = current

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
            loading: false,
            error: '',
            uncreated: markUncreated,
          })
        } catch (probeErr) {
          if (cancelled) return
          setLoaded({
            scope,
            options: result.config_options,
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
        loading: false,
        error: '',
        uncreated: false,
      })
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : String(failure))
    } finally {
      setBusy(false)
    }
  }

  const desired = session && !uncreated ? (state?.desired ?? {}) : draft
  const toolbarOptions = options
    .filter((option) => isSemantic(option))
    .sort((a, b) => (categoryOrder[a.category ?? ''] ?? 9) - (categoryOrder[b.category ?? ''] ?? 9))

  const invalidSelections = toolbarOptions
    .filter((option) => {
      if (option.type !== 'select') return false
      const explicit = explicitDesired(option, desired)
      if (explicit === undefined) return false
      return !flatChoices(option).some((c) => c.value === String(explicit))
    })
    .map((option) => `${optionLabel(option)}=${String(explicitDesired(option, desired))}`)

  const waiting = toolbarOptions.some((option) => selected(option, desired) !== option.currentValue)

  function renderSelect(option: ConfigOption) {
    const label = optionLabel(option)
    const currentValue = String(selected(option, desired))
    const choices = flatChoices(option)
    const invalid = option.type === 'select' && !choices.some((item) => item.value === currentValue)
    const disabled = busy || (!!session && !state && !uncreated)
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
            <CategoryIcon category={option.category} />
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

  return (
    <div className="composer-config" aria-label="ACP 会话配置">
      {loading && toolbarOptions.length === 0 && (
        <small className="composer-config-note" role="status">
          加载配置…
        </small>
      )}
      {toolbarOptions.map(renderSelect)}
      {waiting && (
        <small className="composer-config-note" role="status">
          下一轮生效
        </small>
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
