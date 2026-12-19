import { useCallback, useEffect, useRef, useState } from 'react'
import { Button, FormControl, InputBase, Popover, Select, Stack, Tooltip, Typography } from '@mui/material'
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

function optionLabel(option: ConfigOption): string {
  if (option.category === 'model') return '模型'
  if (option.category === 'thought_level') return '思考强度'
  if (option.category === 'mode') return option.name || '模式'
  return option.name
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
  const [moreAnchor, setMoreAnchor] = useState<HTMLElement | null>(null)
  const [moreSearch, setMoreSearch] = useState('')
  const probedScopes = useRef(new Set<string>())

  const current = loaded.scope === scope ? loaded : emptyState(true)
  const { options, state, loading, error, uncreated } = current

  const setError = useCallback(
    (message: string) =>
      setLoaded((previous) => ({
        ...(previous.scope === scope ? previous : { scope, options: [], loading: false, error: '', uncreated: false }),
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
      const needsProbe = !result.initialized || result.stale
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
              if (!caps.initialized || caps.stale) {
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

  async function update(value: ConfigOverrides, reset = false) {
    setError('')
    if (!session || uncreated) {
      const next: ConfigOverrides = reset
        ? {}
        : { ...draft, ...value, options: { ...draft.options, ...value.options } }
      if (!reset && value.model && value.model !== draft.model && !value.thought_level) {
        delete next.thought_level
      }
      onDraft(next)
      return
    }
    if (!state) return
    setBusy(true)
    try {
      const result = await acpConfig.update(session, value, state.revision, reset)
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
  const invalidSelections = options
    .filter((option) => {
      if (option.type !== 'select') return false
      const explicit = explicitDesired(option, desired)
      if (explicit === undefined) return false
      return !flatChoices(option).some((c) => c.value === String(explicit))
    })
    .map((option) => `${optionLabel(option)}=${String(explicitDesired(option, desired))}`)

  const waiting = options.some((option) => selected(option, desired) !== option.currentValue)
  const toolbarOptions = options.filter((option) => isSemantic(option))
  const extraOptions = options.filter((option) => !isSemantic(option))
  const query = moreSearch.trim().toLowerCase()
  const filteredExtra = extraOptions.filter((option) => {
    if (!query) return true
    const haystack = [
      option.id,
      option.name,
      option.description ?? '',
      ...flatChoices(option).map((c) => `${c.value} ${c.name} ${c.description ?? ''}`),
    ]
      .join(' ')
      .toLowerCase()
    return haystack.includes(query)
  })

  function renderSelect(option: ConfigOption) {
    const label = optionLabel(option)
    const currentValue = String(selected(option, desired))
    const choices = flatChoices(option)
    const invalid = option.type === 'select' && !choices.some((item) => item.value === currentValue)
    return (
      <Tooltip
        key={option.id}
        title={option.description ?? `当前生效：${String(option.currentValue)}`}
      >
        <FormControl size="small">
          <Select
            native
            value={currentValue}
            disabled={busy || (!!session && !state && !uncreated)}
            inputProps={{ 'aria-label': label }}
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
                {invalid && (
                  <option value={currentValue}>
                    {label} · {currentValue}（已失效）
                  </option>
                )}
                {option.options.map((item) =>
                  'options' in item ? (
                    <optgroup label={item.name} key={item.group}>
                      {item.options.map((choice) => (
                        <option key={choice.value} value={choice.value}>
                          {label} · {choice.name}
                        </option>
                      ))}
                    </optgroup>
                  ) : (
                    <option key={item.value} value={item.value}>
                      {label} · {item.name}
                    </option>
                  ),
                )}
              </>
            )}
          </Select>
        </FormControl>
      </Tooltip>
    )
  }

  return (
    <div className="composer-config" aria-label="ACP 会话配置">
      {loading && options.length === 0 && (
        <small role="status">正在加载配置能力…</small>
      )}
      {toolbarOptions.map(renderSelect)}
      {extraOptions.length > 0 && (
        <>
          <Button
            size="small"
            onClick={(event) => setMoreAnchor(event.currentTarget)}
          >
            更多配置
          </Button>
          <Popover
            open={Boolean(moreAnchor)}
            anchorEl={moreAnchor}
            onClose={() => {
              setMoreAnchor(null)
              setMoreSearch('')
            }}
            anchorOrigin={{ vertical: 'top', horizontal: 'left' }}
            transformOrigin={{ vertical: 'bottom', horizontal: 'left' }}
          >
            <Stack spacing={1} sx={{ p: 1.5, minWidth: 260, maxWidth: 340 }}>
              <InputBase
                size="small"
                fullWidth
                placeholder="搜索配置项…"
                value={moreSearch}
                inputProps={{ 'aria-label': '搜索更多配置' }}
                onChange={(event) => setMoreSearch(event.target.value)}
                sx={{ border: 1, borderColor: 'divider', borderRadius: 1, px: 1, py: 0.25 }}
              />
              {filteredExtra.length === 0 ? (
                <Typography variant="caption" color="text.secondary">
                  无匹配配置项
                </Typography>
              ) : (
                filteredExtra.map((option) => (
                  <Stack key={option.id} spacing={0.25}>
                    {renderSelect(option)}
                    {option.description && (
                      <Typography variant="caption" color="text.secondary">
                        {option.description}
                      </Typography>
                    )}
                  </Stack>
                ))
              )}
              <Button
                size="small"
                disabled={busy}
                onClick={() => {
                  void update({}, true)
                  setMoreAnchor(null)
                  setMoreSearch('')
                }}
              >
                恢复默认
              </Button>
            </Stack>
          </Popover>
        </>
      )}
      {options.length > 0 && (
        <Button size="small" disabled={busy} onClick={() => void update({}, true)}>
          恢复默认
        </Button>
      )}
      {waiting && (
        <small role="status">
          当前生效：
          {toolbarOptions.map((option) => String(option.currentValue)).join(' · ')} · 下一轮生效
        </small>
      )}
      {invalidSelections.length > 0 && (
        <small role="alert">
          所选配置已失效（{invalidSelections.join('，')}），请重新选择
        </small>
      )}
      {error && (
        <Stack direction="row" spacing={0.5} sx={{ alignItems: 'center' }}>
          <small role="alert">{error}</small>
          <Button
            size="small"
            disabled={busy || loading}
            onClick={() => setReloadNonce((n) => n + 1)}
          >
            重试
          </Button>
        </Stack>
      )}
    </div>
  )
}
