import { useState } from 'react'
import { Alert, Button, InputBase, Stack, Typography } from '@mui/material'
import type { InboxMessageRecord, SessionRuntimeState } from '../services/localService'

function stateLabel(message: InboxMessageRecord): string {
  switch (message.state) {
    case 'queued':
      return '已排队，本轮执行结束后发送'
    case 'delivering':
      return message.delivery_mode === 'steer' ? '正在投递指导…' : '正在投递排队消息…'
    case 'uncertain':
      return '投递结果不明，请确认后再恢复'
    default:
      return message.state
  }
}

const foregroundLabel: Record<string, string> = {
  running: '运行中', requires_action: '等待操作', idle: '空闲', unknown: '未知',
}
const backgroundLabel: Record<string, string> = {
  active: '执行中', anomalous: '状态异常', empty: '无活动', unreported: '未上报',
  timed_out: '已超时', stopped: '已停止',
}

export function SessionInboxPanel({
  pendingMessages,
  notifications,
  sessionState,
  stopping,
  onStopBackground,
  onReadNotification,
  paused,
  pauseReason,
  busyId,
  resuming,
  inboxError,
  onEdit,
  onWithdraw,
  onResolve,
  onResume,
}: {
  pendingMessages: InboxMessageRecord[]
  notifications: InboxMessageRecord[]
  sessionState: SessionRuntimeState | null
  stopping: boolean
  onStopBackground: () => Promise<void>
  onReadNotification: (id: string) => Promise<void>
  paused: boolean
  pauseReason: string | null
  busyId: string | null
  resuming: boolean
  inboxError: string
  onEdit: (id: string, body: string) => Promise<void>
  onWithdraw: (id: string) => Promise<void>
  onResolve: (id: string, action: 'confirmed' | 'discard') => Promise<void>
  onResume: () => Promise<void>
}) {
  const [editingId, setEditingId] = useState<string | null>(null)
  const [editDraft, setEditDraft] = useState('')
  const hasUncertain = pendingMessages.some((m) => m.state === 'uncertain')
  const showPausedBanner = paused
  const backgroundRunning = sessionState?.background_state === 'active' || sessionState?.background_state === 'anomalous'

  if (!inboxError && !showPausedBanner && pendingMessages.length === 0 && notifications.length === 0 && !sessionState?.protocol_version) return null

  return (
    <Stack spacing={0.75} sx={{ mb: 1 }} className="session-inbox-panel">
      {sessionState?.protocol_version && (
        <Stack direction="row" spacing={1} sx={{ alignItems: 'center', flexWrap: 'wrap' }}>
          <Typography variant="caption" color="text.secondary" role="status" aria-label="ACP 会话状态">
            ACP v{sessionState.protocol_version} · 前台 {foregroundLabel[sessionState.foreground_state] ?? sessionState.foreground_state}
            {' · 后台 '}{backgroundLabel[sessionState.background_state] ?? sessionState.background_state}
            {sessionState.replaying ? ' · 恢复历史中' : ''}
          </Typography>
          {backgroundRunning && !sessionState.live_worker?.active && (
            <Button size="small" color="error" disabled={stopping} onClick={() => void onStopBackground()}>
              停止后台工作
            </Button>
          )}
        </Stack>
      )}
      {notifications.map((message) => (
        <Alert key={message.id} severity="info" variant="outlined" icon={false} sx={{ py: 0 }}
          action={<Button size="small" disabled={busyId === message.id} onClick={() => void onReadNotification(message.id)}>标为已读</Button>}>
          <Typography variant="body2" sx={{ overflowWrap: 'anywhere' }}>
            通知{message.sender_id ? ` · ${message.sender_id}` : ''}：{message.body}
          </Typography>
        </Alert>
      ))}
      {inboxError && (
        <Alert severity="error" variant="outlined" sx={{ py: 0 }}>
          {inboxError}
        </Alert>
      )}
      {showPausedBanner && (
        <Alert
          severity="warning"
          variant="outlined"
          icon={false}
          role="status"
          sx={{ py: 0, '& .MuiAlert-message': { minWidth: 0 } }}
          action={
            <Button
              size="small"
              color="inherit"
              disabled={resuming || hasUncertain}
              onClick={() => void onResume()}
            >
              恢复投递
            </Button>
          }
        >
          <Typography variant="body2">
            自动投递已暂停（{pauseReason || '已停止'}），保留 {pendingMessages.length} 条未发消息
          </Typography>
        </Alert>
      )}
      {pendingMessages.map((msg) => {
        const isEditing = editingId === msg.id
        const isBusy = busyId === msg.id
        return (
          <Alert
            key={msg.id}
            severity={msg.state === 'uncertain' ? 'warning' : 'info'}
            variant="outlined"
            icon={false}
            role={msg.state === 'uncertain' ? 'alert' : 'status'}
            sx={{ py: 0, '& .MuiAlert-message': { minWidth: 0, width: '100%' } }}
            action={
              msg.state === 'queued' && !isEditing ? (
                <Stack direction="row" spacing={0.5}>
                  <Button
                    size="small"
                    color="inherit"
                    disabled={isBusy}
                    onClick={() => {
                      setEditingId(msg.id)
                      setEditDraft(msg.body)
                    }}
                  >
                    编辑
                  </Button>
                  <Button
                    size="small"
                    color="inherit"
                    disabled={isBusy}
                    onClick={() => void onWithdraw(msg.id)}
                  >
                    撤回
                  </Button>
                </Stack>
              ) : msg.state === 'uncertain' ? (
                <Stack direction="row" spacing={0.5}>
                  <Button
                    size="small"
                    color="inherit"
                    disabled={isBusy}
                    onClick={() => void onResolve(msg.id, 'confirmed')}
                  >
                    确认已送达
                  </Button>
                  <Button
                    size="small"
                    color="inherit"
                    disabled={isBusy}
                    onClick={() => void onResolve(msg.id, 'discard')}
                  >
                    放弃
                  </Button>
                </Stack>
              ) : undefined
            }
          >
            <Typography variant="body2">{stateLabel(msg)}</Typography>
            {isEditing ? (
              <Stack direction="row" spacing={0.5} sx={{ mt: 0.5, alignItems: 'center' }}>
                <InputBase
                  fullWidth
                  size="small"
                  value={editDraft}
                  inputProps={{ 'aria-label': '编辑排队消息' }}
                  onChange={(e) => setEditDraft(e.target.value)}
                  sx={{ border: 1, borderColor: 'divider', borderRadius: 1, px: 1 }}
                />
                <Button
                  size="small"
                  disabled={isBusy || !editDraft.trim()}
                  onClick={async () => {
                    await onEdit(msg.id, editDraft.trim())
                    setEditingId(null)
                  }}
                >
                  保存
                </Button>
                <Button size="small" color="inherit" onClick={() => setEditingId(null)}>
                  取消
                </Button>
              </Stack>
            ) : (
              <Typography variant="body2" noWrap title={msg.body} color="text.secondary">
                {msg.body}
              </Typography>
            )}
          </Alert>
        )
      })}
    </Stack>
  )
}
