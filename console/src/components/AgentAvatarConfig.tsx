import { useCallback, useEffect, useRef, useState } from 'react'
import { Popover, Tooltip } from '@mui/material'
import type { Agent } from '../types'
import {
  fetchRunCached,
  formatConfigOptions,
  runConfigSummary,
  terminalRun,
  type AgentRun,
} from '../services/localService'
import {
  acpConfig,
  type Capabilities,
  type ConfigOverrides,
} from '../services/acpConfig'
import { ComposerConfig } from './ComposerConfig'
import { AgentAvatar } from './shared'

const PERMISSION_LABELS: Record<string, string> = {
  workspace_write: '请求审批',
  approve_for_me: '自动审批',
  full_access: '允许全部',
  read_only: '仅只读',
}

const cachedCaps = new Map<string, Promise<Capabilities>>()

function fetchCapabilitiesCached(agentId: string): Promise<Capabilities> {
  let pending = cachedCaps.get(agentId)
  if (!pending) {
    pending = acpConfig.capabilities(agentId).then(
      (caps) => {
        if (!caps.config_options?.length) cachedCaps.delete(agentId)
        return caps
      },
      (err) => {
        cachedCaps.delete(agentId)
        throw err
      },
    )
    cachedCaps.set(agentId, pending)
  }
  return pending
}

function agentFallbackSummary(
  agent?: Agent,
  requested?: ConfigOverrides,
  caps?: Capabilities,
) {
  if (!agent) return ''
  const permKey =
    requested?.permissions ??
    agent.permissions ??
    caps?.baseline?.permissions ??
    caps?.permissions ??
    'full_access'
  const capsSummary = caps?.config_options?.length
    ? formatConfigOptions(caps.config_options, true, permKey)
    : ''
  if (capsSummary) return capsSummary
  const model = requested?.model ?? agent.model ?? caps?.baseline?.model
  const thought =
    requested?.thought_level ?? agent.reasoning_effort ?? caps?.baseline?.thought_level
  const perm = PERMISSION_LABELS[permKey] ?? requested?.mode ?? agent.mode ?? caps?.baseline?.mode
  return [model, thought, perm].filter((value): value is string => !!value?.trim()).join(' · ')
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
  const [loadedCaps, setLoadedCaps] = useState<Capabilities>()
  const [liveSummary, setLiveSummary] = useState('')
  const [draft, setDraft] = useState<ConfigOverrides>({})
  const fetchingRun = useRef(false)
  const fetchingCaps = useRef(false)

  const refreshRun = useCallback(() => {
    if (run || !runId || fetchingRun.current) return
    fetchingRun.current = true
    void fetchRunCached(runId)
      .then((record) => {
        setLoadedRun(record.run)
      })
      .catch(() => {
        // Fall back to Agent defaults / capabilities when run record is unavailable.
      })
      .finally(() => {
        fetchingRun.current = false
      })
  }, [run, runId])

  useEffect(() => {
    if (run || !runId) return
    let cancelled = false
    void fetchRunCached(runId)
      .then((record) => {
        if (!cancelled) setLoadedRun(record.run)
      })
      .catch(() => {
        // Fall back to Agent defaults / capabilities when run record is unavailable.
      })
    return () => {
      cancelled = true
    }
  }, [run, runId, active])

  const effectiveRun = run ?? loadedRun
  const sessionId = effectiveRun?.sessionId ?? ''
  const runSummary = effectiveRun ? runConfigSummary(effectiveRun, agent) : ''
  const summary =
    liveSummary || runSummary || agentFallbackSummary(agent, effectiveRun?.requestedConfig, loadedCaps)

  const ensureTooltipInfo = useCallback(() => {
    if (!run && runId && (!loadedRun || !loadedRun.effectiveConfig?.length || !terminalRun(loadedRun))) {
      refreshRun()
    }
    if (agent && !runSummary && !loadedCaps && !fetchingCaps.current) {
      fetchingCaps.current = true
      void fetchCapabilitiesCached(agent.id)
        .then((caps) => {
          setLoadedCaps(caps)
        })
        .catch(() => {
          // Ignore capability lookup errors on hover.
        })
        .finally(() => {
          fetchingCaps.current = false
        })
    }
  }, [run, runId, loadedRun, refreshRun, agent, runSummary, loadedCaps])

  const tooltipTitle = summary || agent?.name || ''
  const avatar = <AgentAvatar agent={agent} runtime={runtime} />

  if (!agent) return avatar

  return (
    <>
      <Tooltip title={tooltipTitle} placement="top" arrow>
        <button
          type="button"
          className="agent-avatar-hover agent-avatar-trigger"
          aria-label={`${agent.name} 会话配置`}
          onMouseEnter={ensureTooltipInfo}
          onFocus={ensureTooltipInfo}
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
              const updated = formatConfigOptions(
                nextState.effective,
                true,
                nextState.desired?.permissions ?? agent.permissions ?? 'full_access',
              )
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
