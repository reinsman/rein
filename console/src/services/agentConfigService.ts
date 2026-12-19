import type { AgentPermissions } from '../localTypes'
import type { Agent, AgentConfiguration } from '../types'

export const permissionLabels: Record<AgentPermissions, string> = {
  workspace_write: '请求审批',
  approve_for_me: '自动处理审批',
  full_access: '允许 Agent 请求的操作',
  read_only: '拒绝写入请求',
}

export const agentConfigService = {
  get(agent?: Agent): AgentConfiguration {
    return {
      name: agent?.name ?? '',
      provider: agent?.provider ?? 'codex',
      enabled: agent?.enabled ?? false,
      directory: agent?.directory ?? null,
      command: agent?.command ?? "codex-acp",
      args: agent?.args ?? [],
      env: agent?.env ?? {},
      env_passthrough: agent?.env_passthrough ?? [],
      secret_refs: agent?.secret_refs ?? {},
      mode: agent?.mode ?? null,
      read_only_mode: agent?.read_only_mode ?? null,
      model: agent?.model ?? null,
      personalization: agent?.personalization,
      memory: agent?.memory,
      permissions: agent?.permissions ?? null,
      reasoning_effort: agent?.reasoning_effort ?? null,
    }
  },
}
