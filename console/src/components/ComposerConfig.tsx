import { useEffect, useState } from 'react'
import { Button, FormControl, Select, Tooltip } from '@mui/material'
import { acpConfig, type ConfigOption, type ConfigOverrides, type SessionConfiguration } from '../services/acpConfig'

const labels: Record<string, string> = { model: '模型', thought_level: '思考强度', mode: '模式' }
const semantic = (option: ConfigOption) => option.category as 'model' | 'thought_level' | 'mode' | undefined
const isSemantic = (option: ConfigOption) => Boolean(option.category && labels[option.category])
function selected(option: ConfigOption, value: ConfigOverrides) {
  return (isSemantic(option) ? value[semantic(option)!] : value.options?.[option.id]?.value) ?? option.currentValue
}
function patch(option: ConfigOption, choice: string | boolean): ConfigOverrides {
  if (isSemantic(option) && typeof choice === 'string') return { [semantic(option)!]: choice }
  return { options: { [option.id]: typeof choice === 'boolean' ? { type: 'boolean', value: choice } : { value: choice } } }
}
export function ComposerConfig({
  agent, session, active, draft, onDraft,
}: {
  agent: string
  session: string
  active: boolean
  draft: ConfigOverrides
  onDraft: (value: ConfigOverrides) => void
}) {
  const scope = `${agent}:${session}:${active}`
  const [loaded, setLoaded] = useState<{
    scope: string
    options: ConfigOption[]
    state?: SessionConfiguration
    error: string
    unknown: boolean
    uncreated: boolean
  }>({ scope, options: [], error: '', unknown: false, uncreated: false })
  const current =
    loaded.scope === scope
      ? loaded
      : { scope, options: [], error: '', unknown: false, uncreated: false }
  const { options, state, error, unknown, uncreated } = current
  const [busy, setBusy] = useState(false)
  const [expanded, setExpanded] = useState(false)
  const setError = (message: string) =>
    setLoaded((previous) => ({
      ...(previous.scope === scope
        ? previous
        : { scope, options: [], error: '', unknown: false, uncreated: false }),
      error: message,
    }))
  useEffect(() => {
    const controller = new AbortController()
    const capabilities = () =>
      acpConfig.capabilities(agent, controller.signal).then((result) => {
        if (!controller.signal.aborted) {
          setLoaded({
            scope,
            options: result.config_options,
            error: '',
            unknown: !result.initialized || result.stale,
            uncreated: Boolean(session),
          })
        }
      })
    const query = session
      ? acpConfig
          .session(session, controller.signal)
          .then((result) => {
            if (!controller.signal.aborted) {
              setLoaded({
                scope,
                state: result,
                options: result.available,
                error: '',
                unknown: false,
                uncreated: false,
              })
            }
          })
          .catch((failure) => {
            if (controller.signal.aborted || !String(failure).includes('session not found'))
              throw failure
            return capabilities()
          })
      : capabilities()
    void query.catch((failure) => {
      if (!controller.signal.aborted) {
        setLoaded({
          scope,
          options: [],
          error: String(failure),
          unknown: false,
          uncreated: false,
        })
      }
    })
    return () => controller.abort()
  }, [agent, session, active, scope])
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
        error: '',
        unknown: false,
        uncreated: false,
      })
    } catch (failure) {
      setError(String(failure))
    } finally {
      setBusy(false)
    }
  }
  const desired = session && !uncreated ? state?.desired ?? {} : draft
  const waiting = options.some((option) => selected(option, desired) !== option.currentValue)
  const visible = options.filter((option) => expanded || isSemantic(option))
  return (
    <div className="composer-config" aria-label="ACP 会话配置">
      {unknown && (!session || uncreated) && <Button size="small" disabled={busy} onClick={async () => {
        setBusy(true)
        try {
          const result = await acpConfig.probe(agent)
          setLoaded({
            scope,
            options: result.config_options,
            error: '',
            unknown: false,
            uncreated: Boolean(session),
          })
        } catch (failure) { setError(String(failure)) } finally { setBusy(false) }
      }}>探测 Agent</Button>}
      {visible.map((option) => {
        const label = labels[option.category ?? ''] ?? option.name
        const current = String(selected(option, desired))
        const choices = option.type === 'select' ? option.options.flatMap((item) => 'options' in item ? item.options : [item]) : []
        return <Tooltip key={option.id} title={option.description ?? `实际值：${option.currentValue}`}>
          <FormControl size="small">
            <Select native value={current} disabled={busy || (!!session && !state && !uncreated)} inputProps={{ 'aria-label': label }}
              onChange={(event) => void update(patch(option, option.type === 'boolean' ? event.target.value === 'true' : event.target.value))}>
              {option.type === 'boolean' ? <><option value="true">{label} · 开</option><option value="false">{label} · 关</option></> : <>
                {!choices.some((item) => item.value === current) && <option value={current}>{label} · {current}</option>}
                {option.options.map((item) => 'options' in item
                  ? <optgroup label={item.name} key={item.group}>{item.options.map((choice) => <option key={choice.value} value={choice.value}>{label} · {choice.name}</option>)}</optgroup>
                  : <option key={item.value} value={item.value}>{label} · {item.name}</option>)}
              </>}
            </Select>
          </FormControl>
        </Tooltip>
      })}
      {options.some((option) => !isSemantic(option)) && <Button size="small" onClick={() => setExpanded(!expanded)}>{expanded ? '收起' : '更多配置'}</Button>}
      {options.length > 0 && <Button size="small" disabled={busy} onClick={() => void update({}, true)}>恢复默认</Button>}
      {waiting && (
        <small role="status">
          当前生效：
          {options
            .filter((option) => isSemantic(option))
            .map((option) => String(option.currentValue))
            .join(' · ')}{' '}
          · 下一轮生效
        </small>
      )}
      {error && <small role="alert">{error}</small>}
    </div>
  )
}
