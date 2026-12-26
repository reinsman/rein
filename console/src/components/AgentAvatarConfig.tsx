import { useEffect, useState } from 'react'
import { Popover, Tooltip } from '@mui/material'
import type { Agent } from '../types'
import {
  fetchRunCached,
  formatConfigOptions,
  runConfigSummary,
  type AgentRun,
} from '../services/localService'
import type { ConfigOverrides } from '../services/acpConfig'
import { ComposerConfig } from './ComposerConfig'
import { AgentAvatar } from './shared'

function agentFallbackSummary(agent?: Agent) {
  if (!agent) return ''
  const perm = agent.permissions
    ? {
        workspace_write: '请求审批',
        approve_for_me: '自动审批',
        full_access: '允许全部',
        read_only: '仅只读',
      }[agent.permissions]
    : agent.mode
  return [agent.model, agent.reasoning_effort, perm]
    .filter((value): value is string => !!value?.trim())
    .join(' · ')
}

export function AgentAvatarConfig({
  agent,
  run,
  runId,
  runtime = false,
  active = false,
  sourceLabel,
}: {
  agent?: Agent
  run?: AgentRun
  runId?: string | null
  runtime?: boolean
  active?: boolean
  sourceLabel?: string
}) {
  const [anchor, setAnchor] = useState<HTMLElement | null>(null)
  const [loadedRun, setLoadedRun] = useState<AgentRun>()
  const [liveSummary, setLiveSummary] = useState('')
  const [draft, setDraft] = useState<ConfigOverrides>({})

  useEffect(() => {
    if (run || !runId) return
    let cancelled = false
    void fetchRunCached(runId)
      .then((record) => {
        if (!cancelled) setLoadedRun(record.run)
      })
      .catch(() => {
        // Fall back to Agent defaults when run record is unavailable.
      })
    return () => {
      cancelled = true
    }
  }, [run, runId])

  const effectiveRun = run ?? loadedRun
  const sessionId = effectiveRun?.sessionId ?? ''
  const summary =
    liveSummary || (effectiveRun ? runConfigSummary(effectiveRun) : '') || agentFallbackSummary(agent)
  const tooltipTitle = agent
    ? summary
      ? `${summary}（点击调整配置）`
      : `${agent.name}（点击调整配置）`
    : summary
  const avatar = <AgentAvatar agent={agent} runtime={runtime} />

  if (!agent) return avatar

  return (
    <>
      <Tooltip title={tooltipTitle} placement="top" arrow>
        <button
          type="button"
          className="agent-avatar-hover agent-avatar-trigger"
          aria-label={`${agent.name} 会话配置`}
          onClick={(event) => {
            event.stopPropagation()
            setAnchor(event.currentTarget)
          }}
        >
          {avatar}
        </button>
      </Tooltip>
      <Popover
        open={!!anchor}
        anchorEl={anchor}
        onClose={() => setAnchor(null)}
        anchorOrigin={{ vertical: 'bottom', horizontal: 'left' }}
        transformOrigin={{ vertical: 'top', horizontal: 'left' }}
        slotProps={{
          paper: {
            className: 'avatar-config-popover',
          },
        }}
      >
        <div className="avatar-config-header">
          <AgentAvatar agent={agent} size={20} />
          <strong>{agent.name}</strong>
          <span className="avatar-config-scope">
            {sourceLabel ?? (sessionId ? '当前会话' : '默认配置')}
          </span>
        </div>
        <div className="avatar-config-body">
          <ComposerConfig
            agent={agent.id}
            session={sessionId}
            active={active}
            draft={draft}
            onDraft={setDraft}
            onUpdated={(nextState) => {
              const updated = formatConfigOptions(nextState.effective, true)
              if (updated) setLiveSummary(updated)
            }}
          />
          {!sessionId && (
            <p className="avatar-config-hint">该消息暂无独立会话，修改仅作预览。</p>
          )}
        </div>
      </Popover>
    </>
  )
}
