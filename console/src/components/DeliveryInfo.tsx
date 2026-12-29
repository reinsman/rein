import { ClickAwayListener, IconButton, Tooltip } from '@mui/material'
import { Send } from 'lucide-react'
import { useEffect, useState } from 'react'
import { request } from '../services/localService'

type Receipt = {
  rule: string
  status: string
  action?: string
  fallback?: string
  discussion?: string
  members: string[]
  deliveries: {
    agent_id: string
    state: 'queued' | 'running' | 'replied' | 'failed'
    summary: boolean
  }[]
}

const progress = { queued: '等待执行', running: '处理中', replied: '已回复', failed: '未完成' }
const rules: Record<string, string> = {
  all: '全员邀请，范围为发送时所有已启用的成员。',
  named: '消息开头直接点名，按名字匹配群成员。',
  mention: '按消息中 @ 选中的成员投递。',
  task: '消息发往关联任务的执行会话。',
  reply: '引用回复优先发给原消息的作者。',
  main: '没有明确收件人，默认交给群聊主 Agent。',
  direct: '按指定的会话或唯一可用成员投递。',
}
const actions: Record<string, string> = {
  continue: '根据上下文判断为追问，继续交给上一位回答者。',
  direct: '根据问题选择匹配的成员。',
  plan: '规划请求交给主 Agent。',
  task_status: '查询任务状态，无需唤醒成员。',
  choose_task: '存在多个匹配任务，需要先指定任务。',
  open_task: '打开对应任务的会话。',
  stop_task: '执行停止任务操作。',
  create_task: '已识别为创建任务请求。',
  retry_task: '已识别为重试任务请求。',
  reassign_task: '已识别为改派任务请求。',
  discussion_continue: '继续已有讨论。',
  discussion_summary: '请成员总结本次讨论。',
}
function Details({ data }: { data: Receipt }) {
  const waiting = data.members.filter(
    (id) => !data.deliveries.some((d) => d.agent_id === id && !d.summary),
  )
  const pending = data.status === 'pending' || data.status === 'awaiting_confirmation'
  const explanation = actions[data.action ?? ''] ?? rules[data.rule]
  return (
    <div className="group-delivery-details">
      <strong>
        {pending
          ? '尚未投递'
          : data.status === 'cancelled'
            ? '已取消投递'
            : data.discussion
              ? '讨论发言顺序'
              : data.deliveries.length
                ? '投递给'
                : '未派发给成员'}
      </strong>
      {data.deliveries.map((item, i) => (
        <div className="group-delivery-row" key={i}>
          <b>
            {item.agent_id}
            {item.summary && ' · 总结'}
          </b>
          <span>{progress[item.state]}</span>
        </div>
      ))}
      {waiting.map((id) => (
        <div key={id} className="group-delivery-row">
          <b>{id}</b>
          <span>{['done', 'stopped'].includes(data.discussion ?? '') ? '未发言' : '等待发言'}</span>
        </div>
      ))}
      <div className="group-delivery-rule">
        <strong>路由规则</strong>
        {pending ? (
          data.status === 'pending' ? (
            '正在判断消息去向。'
          ) : (
            '等待你确认后再执行。'
          )
        ) : data.status === 'cancelled' ? (
          '投递前已取消。'
        ) : (
          <>
            {data.fallback &&
              (data.fallback === 'unavailable_or_invalid'
                ? '智能路由不可用，已按默认规则处理。'
                : '智能路由未确定目标，已按默认规则处理。')}
            {data.discussion && '成员轮流发言，再由主 Agent 或可用成员总结。'}
            {data.deliveries.length || data.action ? explanation : '只记录消息，没有成员投递记录。'}
          </>
        )}
      </div>
    </div>
  )
}

export function DeliveryInfo({ requirement, message }: { requirement: string; message: string }) {
  const [open, setOpen] = useState(false)
  const [pinned, setPinned] = useState(false)
  const [data, setData] = useState<Receipt>()
  const [error, setError] = useState(false)
  function show() {
    if (open) return
    setData(undefined)
    setError(false)
    setOpen(true)
  }
  useEffect(() => {
    if (!open) return
    const controller = new AbortController()
    let timer: ReturnType<typeof setTimeout>
    async function load() {
      try {
        const result = await request<Receipt>(
          `/api/requirements/${requirement}/chat/delivery/${message}`,
          { signal: controller.signal },
        )
        if (controller.signal.aborted) return
        setData(result)
        if (
          ['pending', 'stopping'].includes(result.status) ||
          ['active', 'summarizing'].includes(result.discussion ?? '') ||
          result.deliveries.some((item) => ['queued', 'running'].includes(item.state))
        )
          timer = setTimeout(load, 2000)
      } catch {
        if (!controller.signal.aborted) setError(true)
      }
    }
    void load()
    return () => {
      controller.abort()
      clearTimeout(timer)
    }
  }, [open, requirement, message])
  function close() {
    setPinned(false)
    setOpen(false)
  }
  return (
    <ClickAwayListener
      onClickAway={close}
      mouseEvent={pinned ? 'onClick' : false}
      touchEvent={pinned ? 'onTouchEnd' : false}
    >
      <span className="group-receipt-anchor" data-open={open}>
        <Tooltip
          describeChild
          open={open}
          onOpen={show}
          onClose={(event) => {
            if (!pinned || event.type === 'keydown') close()
          }}
          placement="top-end"
          enterDelay={150}
          slotProps={{ tooltip: { className: 'group-delivery-tooltip' } }}
          title={
            error ? (
              '投递信息读取失败，请重试'
            ) : data ? (
              <Details data={data} />
            ) : (
              '正在读取投递信息…'
            )
          }
        >
          <IconButton
            aria-label="查看投递信息"
            size="small"
            aria-pressed={pinned}
            onClick={() => {
              if (pinned) close()
              else {
                show()
                setPinned(true)
              }
            }}
          >
            <Send size={14} />
          </IconButton>
        </Tooltip>
      </span>
    </ClickAwayListener>
  )
}
