import { useRef, useState } from 'react'
import { Alert, Button, InputBase, Stack, Typography } from '@mui/material'
import type { InboxMessageRecord, SessionRuntimeState } from '../services/localService'

function pauseLabel(reason: string | null): string {
  switch (reason) {
    case 'execution_failed': return '上一轮执行失败'
    case 'stopped_by_user': return '已停止执行'
    case 'task_stopped_or_failed': return '任务已停止或执行失败'
    case 'task_receipt_settled': return '任务已提交结果'
    case 'execution_interrupted_after_restart': return '服务重启中断了执行'
    case 'delivery_uncertain':
    case 'delivery_uncertain_after_restart':
    case 'delivery_reservation_expired': return '投递结果待确认'
    default:
      return reason && !/^[a-z_]+$/.test(reason)
        ? reason.replace(/^failed to dispatch queued message: /, '')
        : '请检查会话状态'
  }
}

function stateLabel(message: InboxMessageRecord, paused: boolean): string {
  switch (message.state) {
    case 'queued':
      return paused ? '已排队，等待恢复投递' : '已排队，本轮执行结束后发送'
    case 'delivering':
      return message.delivery_mode === 'steer' ? '正在投递指导…' : '正在投递排队消息…'
    case 'uncertain':
      return '投递结果不明，请确认后再恢复'
    default:
      return message.state
  }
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
  pendingIntent,
  intentNotice,
  checking,
  onDiscardPending,
  onEdit,
  onWithdraw,
  withdrawn,
  onDismiss,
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
  pendingIntent: boolean
  intentNotice: string
  checking: boolean
  onDiscardPending: () => Promise<void>
  onEdit: (id: string, revision: number, body: string) => Promise<boolean>
  onWithdraw: (id: string, revision: number) => Promise<void>
  withdrawn: InboxMessageRecord[]
  onDismiss: (id: string) => void
  onResolve: (id: string, action: 'confirmed' | 'discard') => Promise<void>
  onResume: () => Promise<void>
}) {
  const editInput = useRef<HTMLInputElement>(null)
  const [editingId, setEditingId] = useState<string | null>(null)
  const [editRevision, setEditRevision] = useState(0)
  const [editDraft, setEditDraft] = useState('')
  const queuedCount = pendingMessages.filter((m) => m.state === 'queued').length
  const uncertain = pendingMessages.some((m) => m.state === 'uncertain')
  const showPausedBanner = paused
  const showStopBackground = Boolean(sessionState?.available_actions?.stop_background.enabled)
  const showReplaying = Boolean(sessionState?.replaying)

  const showBackground =
    sessionState?.protocol_version === 2 && sessionState.background_state !== 'unreported'
  const backgroundLabel =
    sessionState?.background_state === 'active'
      ? '执行中'
      : sessionState?.background_state === 'stopped'
        ? '已停止'
        : sessionState?.background_state === 'anomalous'
          ? '异常'
          : sessionState?.background_state === 'timed_out'
            ? '已超时'
            : '空闲'
  if (
    !editingId &&
    !withdrawn.length &&
    !pendingIntent &&
    !intentNotice &&
    !inboxError &&
    !showPausedBanner &&
    pendingMessages.length === 0 &&
    notifications.length === 0 &&
    !showBackground &&
    !showStopBackground &&
    !showReplaying
  )
    return null

  return (
    <Stack spacing={0.75} sx={{ mb: 1 }} className="session-inbox-panel">
      {pendingIntent ? (
        <Alert
          severity="warning"
          variant="outlined"
          icon={false}
          sx={{ py: 0 }}
          action={
            <Button size="small" disabled={checking} onClick={() => void onDiscardPending()}>
              放弃待确认消息
            </Button>
          }
        >
          提交待确认。{intentNotice || '放弃前会再次查询原消息。'}
        </Alert>
      ) : (
        intentNotice && (
          <Typography variant="body2" role="status">
            {intentNotice}
          </Typography>
        )
      )}
      {showBackground && (
        <Typography
          variant="caption"
          color="text.secondary"
          role="status"
          aria-label="ACP 会话状态"
        >
          ACP v2 · 前台{' '}
          {sessionState?.foreground_state === 'idle'
            ? '空闲'
            : sessionState?.foreground_state === 'requires_action'
              ? '等待回复'
              : '执行中'}{' '}
          · 后台 {backgroundLabel}
        </Typography>
      )}
      {(showReplaying || showStopBackground) && (
        <Stack direction="row" spacing={1} sx={{ alignItems: 'center', flexWrap: 'wrap' }}>
          {showReplaying && (
            <Typography variant="caption" color="text.secondary" role="status">
              正在恢复历史…
            </Typography>
          )}
          {showStopBackground && (
            <Button
              size="small"
              color="error"
              disabled={stopping}
              onClick={() => void onStopBackground()}
            >
              停止后台工作
            </Button>
          )}
        </Stack>
      )}
      {notifications.map((message) => (
        <Alert
          key={message.id}
          severity="info"
          variant="outlined"
          icon={false}
          sx={{ py: 0 }}
          action={
            <Button
              size="small"
              disabled={busyId === message.id}
              onClick={() => void onReadNotification(message.id)}
            >
              标为已读
            </Button>
          }
        >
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
              disabled={resuming || !sessionState?.available_actions?.resume_dispatch.enabled}
              onClick={() => void onResume()}
            >
              恢复投递
            </Button>
          }
        >
          <Typography variant="body2">
            自动投递已暂停。{uncertain ? '请先确认投递结果' : pauseLabel(pauseReason)}
            {queuedCount > 0 && `，已保留 ${queuedCount} 条排队消息`}
          </Typography>
        </Alert>
      )}
      {withdrawn.map((m) => (
        <Alert
          key={m.id}
          severity="info"
          action={<Button onClick={() => onDismiss(m.id)}>关闭</Button>}
        >
          已撤回，当前输入已保留。可复制原文
          <Typography sx={{ whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' }}>
            {m.body}
          </Typography>
          <Button onClick={() => void navigator.clipboard.writeText(m.body)}>复制撤回内容</Button>
        </Alert>
      ))}
      {editingId && !pendingMessages.some((m) => m.id === editingId) && (
        <Alert severity="warning" action={<Button onClick={() => setEditingId(null)}>关闭</Button>}>
          消息已离开队列。保留的修改
          <Typography sx={{ overflowWrap: 'anywhere' }}>{editDraft}</Typography>
          <Button onClick={() => void navigator.clipboard.writeText(editDraft)}>复制修改</Button>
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
                    disabled={isBusy || !!editingId}
                    onClick={() => {
                      setEditingId(msg.id)
                      setEditRevision(msg.revision)
                      setEditDraft(msg.body)
                    }}
                  >
                    编辑
                  </Button>
                  <Button
                    size="small"
                    color="inherit"
                    disabled={isBusy}
                    onClick={() => void onWithdraw(msg.id, msg.revision)}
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
            <Typography variant="body2">{stateLabel(msg, paused)}</Typography>
            {isEditing ? (
              <Stack spacing={0.5} sx={{ mt: 0.5 }}>
                {msg.revision !== editRevision && (
                  <Typography sx={{ overflowWrap: 'anywhere' }}>
                    当前版本 {msg.revision} · {msg.body}
                    <Button onClick={() => setEditRevision(msg.revision)}>
                      已核对，保留我的修改
                    </Button>
                  </Typography>
                )}
                <InputBase
                  fullWidth
                  size="small"
                  autoFocus
                  inputRef={editInput}
                  readOnly={isBusy}
                  value={editDraft}
                  inputProps={{ 'aria-label': '编辑排队消息' }}
                  onChange={(e) => setEditDraft(e.target.value)}
                  sx={{ border: 1, borderColor: 'divider', borderRadius: 1, px: 1 }}
                />
                <Button
                  size="small"
                  disabled={
                    isBusy ||
                    !editDraft.trim() ||
                    editRevision !== msg.revision ||
                    msg.state !== 'queued'
                  }
                  onClick={async () => {
                    const input = editInput.current
                    if (await onEdit(msg.id, editRevision, editDraft.trim())) setEditingId(null)
                    else if (input?.isConnected && document.activeElement === document.body)
                      input.focus()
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
