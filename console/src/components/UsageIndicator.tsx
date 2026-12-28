import { useEffect, useRef, useState } from 'react'
import { Alert, Button, Divider, Popover, Stack, Typography } from '@mui/material'
import {
  localService,
  type AgentQuotaSnapshot,
  type SessionUsageSummary,
  type TaskUsageSummary,
} from '../services/localService'

function formatCompact(n: number | null | undefined): string {
  if (n === null || n === undefined) return '未知'
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}k`
  return String(n)
}

function formatCostMap(map: Record<string, number>): string {
  const entries = Object.entries(map)
  if (entries.length === 0) return '未知'
  return entries.map(([currency, amount]) => `${currency} ${amount.toFixed(4)}`).join(' · ')
}

function quotaStatusText(status: string): string {
  switch (status) {
    case 'ok':
      return '已上报'
    case 'exhausted':
      return '额度已耗尽'
    case 'unsupported':
      return '不支持额度查询'
    case 'unreported':
      return '未上报额度数据'
    case 'query_failed':
      return '额度查询失败'
    case 'stale':
      return '凭证范围已变更，需刷新'
    default:
      return '未知（尚未查询）'
  }
}

export function AgentQuotaPanel({ agentName }: { agentName: string }) {
  const [quota, setQuota] = useState<AgentQuotaSnapshot | null>(null)
  const [refreshing, setRefreshing] = useState(false)
  const [error, setError] = useState('')
  const requestVersion = useRef(0)

  useEffect(() => {
    const controller = new AbortController()
    let cancelled = false
    const version = ++requestVersion.current
    void localService
      .agentQuota(agentName, controller.signal)
      .then((res) => {
        if (!cancelled && requestVersion.current === version) {
          setQuota(res)
          setError('')
        }
      })
      .catch((err: unknown) => {
        if (!cancelled && requestVersion.current === version) setError(err instanceof Error ? err.message : '读取额度失败')
      })
    return () => {
      cancelled = true
      controller.abort()
    }
  }, [agentName])

  async function refresh() {
    const version = ++requestVersion.current
    setRefreshing(true)
    setError('')
    try {
      const next = await localService.refreshAgentQuota(agentName)
      if (requestVersion.current === version) setQuota(next)
    } catch (err) {
      setError(err instanceof Error ? err.message : '刷新额度失败')
    } finally {
      setRefreshing(false)
    }
  }

  return (
    <Stack spacing={0.75} className="agent-quota-panel" aria-label="账户额度">
      <Stack direction="row" spacing={1} sx={{ alignItems: 'center', flexWrap: 'wrap' }}>
        <Typography variant="body2">
          账户额度：{quota ? quotaStatusText(quota.status) : '加载中…'}
        </Typography>
        <Button size="small" disabled={refreshing} onClick={() => void refresh()}>
          {refreshing ? '刷新中…' : '刷新额度'}
        </Button>
      </Stack>
      {error && (
        <Alert severity="error" variant="outlined" sx={{ py: 0 }}>
          {error}
        </Alert>
      )}
      {quota?.last_error && (
        <Alert severity="warning" variant="outlined" sx={{ py: 0 }}>
          {quota.last_error}
        </Alert>
      )}
      {quota && quota.pools.length > 0 && (
        <Stack spacing={0.5}>
          {quota.pools.map((pool) => (
            <Stack
              key={pool.poolId}
              spacing={0.25}
              sx={{ p: 1, border: 1, borderColor: 'divider', borderRadius: 1 }}
            >
              <Typography variant="caption" sx={{ fontWeight: 600 }}>
                {pool.label || pool.poolId}
                {pool.state ? ` · ${pool.state}` : ''}
              </Typography>
              {pool.meters.map((meter) => (
                <Typography key={meter.meterId} variant="caption" color="text.secondary">
                  {meter.label || meter.meterId}
                  {meter.window ? ` (${meter.window})` : ''}：
                  {meter.usedPercent !== null && meter.usedPercent !== undefined
                    ? `已用 ${meter.usedPercent}%`
                    : meter.used !== null && meter.used !== undefined
                      ? `已用 ${meter.used}${meter.unit ? ` ${meter.unit}` : ''}`
                      : ''}
                  {meter.remaining !== null && meter.remaining !== undefined
                    ? ` · 剩余 ${meter.remaining}${meter.unit ? ` ${meter.unit}` : ''}`
                    : ''}
                  {meter.resetsAt ? ` · 重置 ${meter.resetsAt}` : ''}
                </Typography>
              ))}
            </Stack>
          ))}
        </Stack>
      )}
      {quota?.updated_at && (
        <Typography variant="caption" color="text.secondary">
          更新时间：{quota.updated_at}
        </Typography>
      )}
    </Stack>
  )
}

export function SessionUsageBadge({
  sessionId,
  taskId,
  tick,
}: {
  sessionId?: string
  taskId?: string
  tick: string | number
}) {
  const [usage, setUsage] = useState<SessionUsageSummary | null>(null)
  const [taskSummary, setTaskSummary] = useState<TaskUsageSummary | null>(null)
  const [anchor, setAnchor] = useState<HTMLElement | null>(null)

  useEffect(() => {
    if (!sessionId) return
    const controller = new AbortController()
    let cancelled = false
    void localService
      .sessionUsage(sessionId, controller.signal)
      .then((res) => {
        if (!cancelled) setUsage(res)
      })
      .catch(() => {})
    if (taskId) {
      void localService
        .taskUsage(taskId, controller.signal)
        .then((res) => {
          if (!cancelled) setTaskSummary(res)
        })
        .catch(() => {})
    }
    return () => {
      cancelled = true
      controller.abort()
    }
  }, [sessionId, taskId, tick])

  const effective = sessionId && usage?.session_id === sessionId ? usage : null
  const effectiveTask = taskId && taskSummary?.task_id === taskId ? taskSummary : null
  const ctx = effective?.context
  if (!effective || !ctx || ctx.used === null || ctx.size === null || ctx.size <= 0) return null

  const ratio = Math.min(1, Math.max(0, ctx.used / ctx.size))
  const percent = Math.round(ratio * 100)
  const tone = percent >= 90 ? 'danger' : percent >= 75 ? 'warn' : 'normal'
  const contextLabel = `${formatCompact(ctx.used)} / ${formatCompact(ctx.size)}`

  return (
    <>
      <button
        type="button"
        className={`session-usage-trigger tone-${tone}`}
        aria-label="会话上下文与用量"
        title={`当前上下文占用 ${contextLabel}（${percent}%），点击查看用量详情`}
        onClick={(e) => setAnchor(e.currentTarget)}
      >
        <span className="session-usage-bar" aria-hidden="true">
          <span className="session-usage-fill" style={{ width: `${Math.max(4, percent)}%` }} />
        </span>
        <span className="session-usage-text">上下文 {contextLabel}</span>
      </button>
      <Popover
        open={Boolean(anchor)}
        anchorEl={anchor}
        onClose={() => setAnchor(null)}
        anchorOrigin={{ vertical: 'top', horizontal: 'right' }}
        transformOrigin={{ vertical: 'bottom', horizontal: 'right' }}
      >
        <Stack spacing={0.75} sx={{ p: 1.5, minWidth: 260, maxWidth: 340 }}>
          <Typography variant="subtitle2">上下文与执行用量</Typography>
          <Typography variant="caption" color="text.secondary">
            当前上下文占用：
            {effective.context
              ? `${formatCompact(effective.context.used)} / ${formatCompact(effective.context.size)}`
              : '未知'}
          </Typography>
          <Divider />
          <Typography variant="caption">
            会话累计 Token：
            {effective.totals.total_tokens !== null
              ? `${formatCompact(effective.totals.total_tokens)}（输入 ${formatCompact(effective.totals.input_tokens)} / 输出 ${formatCompact(effective.totals.output_tokens)}）`
              : '未知'}
          </Typography>
          {effective.incomplete && (
            <Typography variant="caption" color="warning.main">
              部分轮次未上报用量（{effective.reported_turn_count}/{effective.turn_count}），汇总不完整
            </Typography>
          )}
          <Typography variant="caption" color="text.secondary">
            会话费用：
            {effective.session_cost
              ? `${effective.session_cost.currency} ${effective.session_cost.amount.toFixed(4)}`
              : formatCostMap(effective.cost_by_currency)}
          </Typography>
          {effective.turns.length > 0 && (
            <>
              <Divider />
              <Typography variant="caption" sx={{ fontWeight: 600 }}>
                执行明细（{effective.turns.length} 轮）
              </Typography>
              <Stack spacing={0.25} sx={{ maxHeight: 140, overflowY: 'auto' }}>
                {effective.turns.map((turn, idx) => (
                  <Typography key={turn.turn_id} variant="caption" color="text.secondary">
                    #{idx + 1} {turn.model || '默认模型'} ·{' '}
                    {turn.total_tokens !== null ? `${formatCompact(turn.total_tokens)} tok` : '用量未知'}
                    {turn.cost_delta !== null && turn.cost_currency
                      ? ` · ${turn.cost_currency} ${turn.cost_delta.toFixed(4)}`
                      : ''}
                  </Typography>
                ))}
              </Stack>
            </>
          )}
          {effectiveTask && effectiveTask.turn_count > 0 && (
            <>
              <Divider />
              <Typography variant="caption">
                任务累计 Token：{formatCompact(effectiveTask.totals.total_tokens)}
                {effectiveTask.incomplete ? '（不完整）' : ''}
              </Typography>
              <Typography variant="caption" color="text.secondary">
                任务费用：{formatCostMap(effectiveTask.cost_by_currency)}
              </Typography>
            </>
          )}
        </Stack>
      </Popover>
    </>
  )
}
