import type { AgentPermissions } from '../localTypes'
import { request } from './localService'

export type ConfigValue = { value: string } | { type: 'boolean'; value: boolean }
export type ConfigOverrides = {
  model?: string | null
  thought_level?: string | null
  mode?: string | null
  permissions?: AgentPermissions | null
  options?: Record<string, ConfigValue>
}
type Choice = { value: string; name: string; description?: string }
type ChoiceGroup = { group: string; name: string; options: Choice[] }
export type ConfigOption = {
  id: string
  name: string
  description?: string
  category?: string
} & (
  | { type: 'select'; currentValue: string; options: (Choice | ChoiceGroup)[] }
  | { type: 'boolean'; currentValue: boolean }
)
export type Capabilities = {
  config_options: ConfigOption[]
  initialized: unknown
  capabilities: { known: boolean; steer: boolean | null; resume: boolean | null; quota: boolean | null; model: boolean; thought_level: boolean; mode: boolean; queue: boolean; notify: boolean }
  baseline?: ConfigOverrides
  permissions?: AgentPermissions
  read_only_mode?: string | null
  stale: boolean
  last_error?: string
}
export type SessionConfiguration = {
  revision: number
  desired: ConfigOverrides
  effective: ConfigOption[]
  available: ConfigOption[]
  permissions?: AgentPermissions
  read_only_mode?: string | null
}
export const acpConfig = {
  capabilities: (agent: string, signal?: AbortSignal) =>
    request<Capabilities>(`/api/agents/${encodeURIComponent(agent)}/capabilities`, { signal }),
  probe: (agent: string) =>
    request<Capabilities>(`/api/agents/${encodeURIComponent(agent)}/probe`, { method: 'POST', signal: AbortSignal.timeout(90000) }),
  session: (session: string, signal?: AbortSignal) =>
    request<SessionConfiguration>(`/api/sessions/${encodeURIComponent(session)}/config`, { signal }),
  update: (session: string, config: ConfigOverrides, revision: number, reset = false) =>
    request<SessionConfiguration>(`/api/sessions/${encodeURIComponent(session)}/config`, {
      method: 'PUT',
      body: JSON.stringify({ config, revision, reset }),
    }),
}


export function snapshotConfig(state: SessionConfiguration): ConfigOverrides {
  const result: ConfigOverrides = { options: {} }
  if (state.permissions) result.permissions = state.permissions
  for (const option of state.effective) {
    if (option.category === 'model' || option.category === 'thought_level' || option.category === 'mode') {
      if (typeof option.currentValue === 'string') result[option.category] = option.currentValue
    } else {
      result.options![option.id] = typeof option.currentValue === 'boolean'
        ? { type: 'boolean', value: option.currentValue }
        : { value: option.currentValue }
    }
  }
  if (state.desired.model && state.desired.model !== result.model && !state.desired.thought_level) delete result.thought_level
  const desired = Object.fromEntries(Object.entries(state.desired).filter(([, value]) => value != null)) as ConfigOverrides
  return { ...result, ...desired, options: { ...result.options, ...desired.options } }
}
