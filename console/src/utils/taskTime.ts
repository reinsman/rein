import type { QueueTask } from '../services/workflow'

function pad2(value: number) {
  return String(value).padStart(2, '0')
}

export function formatNaturalTime(ms: number, now = new Date()): string {
  const target = new Date(ms)
  if (Number.isNaN(target.getTime())) return ''
  const hhmm = `${pad2(target.getHours())}:${pad2(target.getMinutes())}`
  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime()
  const startOfTarget = new Date(target.getFullYear(), target.getMonth(), target.getDate()).getTime()
  const diffDays = Math.round((startOfToday - startOfTarget) / 86_400_000)

  if (diffDays <= 0) return hhmm
  if (diffDays === 1) return `昨日 ${hhmm}`
  if (diffDays < 30) return `${diffDays}天前`
  if (diffDays < 365) return `${Math.max(1, Math.floor(diffDays / 30))}月前`
  return `${Math.max(1, Math.floor(diffDays / 365))}年前`
}

export function formatFullDateTime(ms: number): string {
  const d = new Date(ms)
  if (Number.isNaN(d.getTime())) return ''
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${pad2(d.getHours())}:${pad2(d.getMinutes())}:${pad2(d.getSeconds())}`
}

export function formatDuration(ms: number): string {
  if (!Number.isFinite(ms) || ms < 0) return ''
  if (ms < 1000) return '<1s'
  const totalSeconds = Math.round(ms / 1000)
  if (totalSeconds < 60) return `${totalSeconds}s`
  const minutes = Math.floor(totalSeconds / 60)
  const seconds = totalSeconds % 60
  if (minutes < 60) return seconds > 0 ? `${minutes}m ${seconds}s` : `${minutes}m`
  const hours = Math.floor(minutes / 60)
  const remMinutes = minutes % 60
  return remMinutes > 0 ? `${hours}h ${remMinutes}m` : `${hours}h`
}

export function taskTimeInfo(
  queue: QueueTask | undefined,
  now = new Date(),
): { label: string; tooltip: string; durationLabel: string; fullTime: string } | null {
  if (!queue) return null
  if (queue.completed_at) {
    const label = formatNaturalTime(queue.completed_at, now)
    const fullTime = formatFullDateTime(queue.completed_at)
    const durationLabel = queue.duration_ms != null ? formatDuration(queue.duration_ms) : ''
    const tooltip = durationLabel ? `${fullTime} · ${durationLabel}` : fullTime
    return { label, tooltip, durationLabel, fullTime }
  }
  if (queue.started_at) {
    const label = formatNaturalTime(queue.started_at, now)
    const fullTime = formatFullDateTime(queue.started_at)
    const elapsed = Math.max(0, now.getTime() - queue.started_at)
    const durationLabel = formatDuration(elapsed)
    const tooltip = `${fullTime} · ${durationLabel}`
    return { label, tooltip, durationLabel, fullTime }
  }
  return null
}
