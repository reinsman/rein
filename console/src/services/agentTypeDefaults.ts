import type { AgentPermissions } from '../localTypes'
import { request } from './localService'

export type AgentTypeDefault = {
  model?: string | null
  reasoning_effort?: string | null
  mode?: string | null
  permissions?: AgentPermissions | null
  bypass_sandbox?: boolean
  bypass_sandbox_args?: string[]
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
}
