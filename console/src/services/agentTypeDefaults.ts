import type { AgentPermissions } from '../localTypes'
import { request } from './localService'

export const BUILTIN_AGENT_TYPES = ['codex', 'claude', 'pi', 'antigravity'] as const

export const AGENT_PROVIDER_META: Record<string, { label: string; icon: string }> = {
  codex: { label: 'Codex', icon: '/providers/codex.svg' },
  claude: { label: 'Claude Code', icon: '/providers/claude.svg' },
  pi: { label: 'Pi', icon: '/providers/pi.svg' },
  antigravity: { label: 'Antigravity', icon: '/providers/antigravity.svg' },
}

export type AgentTimeouts = {
  startup_seconds: number
  turn_seconds: number
  cancel_grace_seconds: number
  idle_ttl_seconds: number
}

export const DEFAULT_AGENT_TIMEOUTS: AgentTimeouts = {
  startup_seconds: 30,
  turn_seconds: 1800,
  cancel_grace_seconds: 10,
  idle_ttl_seconds: 1800,
}

export const BUILTIN_AGENT_TYPE_DEFAULTS: Record<string, AgentTypeDefault> = {
  codex: { command: 'codex-acp', timeouts: { ...DEFAULT_AGENT_TIMEOUTS } },
  claude: { command: 'claude-code-acp', timeouts: { ...DEFAULT_AGENT_TIMEOUTS } },
  pi: { command: 'pi-acp', timeouts: { ...DEFAULT_AGENT_TIMEOUTS } },
  antigravity: { command: 'agy', args: ['acp'], timeouts: { ...DEFAULT_AGENT_TIMEOUTS } },
}

export type PermissionModeMapping = {
  policy: AgentPermissions
  supported: boolean
  native_mode?: string | null
  note?: string | null
}

export type AgentTypeDefault = {
  command?: string | null
  args?: string[]
  env?: Record<string, string>
  env_passthrough?: string[]
  model?: string | null
  reasoning_effort?: string | null
  mode?: string | null
  permissions?: AgentPermissions | null
  bypass_sandbox?: boolean
  bypass_sandbox_args?: string[]
  timeouts?: AgentTimeouts | null
  discovered_models?: DiscoveredChoice[]
  discovered_thought_levels?: DiscoveredChoice[]
  permission_modes?: PermissionModeMapping[]
  catalog_synced_at?: string | null
}

export type DiscoveredChoice = {
  value: string
  name: string
}

export type DiscoveredProviderOptions = {
  models: DiscoveredChoice[]
  thought_levels: DiscoveredChoice[]
  modes: DiscoveredChoice[]
}

export type AgentTypeDefaultsResponse = {
  builtin_types: string[]
  defaults: Record<string, AgentTypeDefault>
  configured_agents: Record<string, string[]>
  discovered_options: Record<string, DiscoveredProviderOptions>
}

export const agentTypeDefaultsService = {
  get: (signal?: AbortSignal) =>
    request<AgentTypeDefaultsResponse>('/api/agent-type-defaults', { signal }),
  save: (defaults: Record<string, AgentTypeDefault>) =>
    request<AgentTypeDefaultsResponse>('/api/agent-type-defaults', {
      method: 'PUT',
      body: JSON.stringify({ defaults }),
    }),
  refresh: (provider: string) =>
    request<AgentTypeDefaultsResponse>(
      `/api/agent-type-defaults/${encodeURIComponent(provider)}/refresh`,
      { method: 'POST' },
    ),
}
