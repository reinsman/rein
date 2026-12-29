import type { AgentPermissions } from '../localTypes'
import { request } from './localService'

export type ConfigValue = { value: string } | { type: 'boolean'; value: boolean }
export type ConfigOverrides = {
  model?: string | null
  thought_level?: string | null
  mode?: string | null
  permissions?: AgentPermissions | null
  require_file_isolation?: boolean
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
export type PermissionChoices = Record<AgentPermissions, {
  mode: string | null
  bypass: boolean
  reason: string | null
}>
export type ExecutionPlan = {
  requested: AgentPermissions
  approval: AgentPermissions
  source: string
  native_mode: string | null
  mode_source: string
  bypass: boolean
  isolation: 'unverified'
  lock: 'exclusive'
  blocked_reason: string | null
}
export type AgentDiagnostic = {
  stage: 'registered' | 'command' | 'initialize' | 'session_new' | 'first_reply'
  failure_stage?: string
  reason?: string
  next_step: string
  protocol?: number
  sampled_at?: string
  command: string
  directory: string
  argument_count: number
  inherits_type_defaults: boolean
}
export type Capabilities = {
  diagnostic: AgentDiagnostic
  config_options: ConfigOption[]
  initialized: unknown
  capabilities: { known: boolean; steer: boolean | null; resume: boolean | null; quota: boolean | null; model: boolean; thought_level: boolean; mode: boolean; queue: boolean; notify: boolean }
  baseline?: ConfigOverrides
  permissions?: AgentPermissions
  read_only_mode?: string | null
  execution_plan: ExecutionPlan
  permission_choices: PermissionChoices
  stale: boolean
  last_error?: string
}
export type SessionConfiguration = {
  catalog_stale?: boolean
  session_state?: { live_worker: unknown }
  revision: number
  desired: ConfigOverrides
  effective: ConfigOption[]
  available: ConfigOption[]
  permissions?: AgentPermissions
  read_only_mode?: string | null
  execution_plan: ExecutionPlan
  permission_choices: PermissionChoices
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
