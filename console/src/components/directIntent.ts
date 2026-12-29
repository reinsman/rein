import { useEffect, useRef } from 'react'
import { HttpError, request } from '../services/localService'
import type { ConfigOverrides } from '../services/acpConfig'
import { useRequestSlot, type Receipt, type RequestAction } from './requestSlot'

type DirectIntent = {
  id: string
  body: string
  config?: ConfigOverrides
  target?: string
  revision?: string
}

export function useDirectIntent(
  scope: string,
  restore: (body: string) => void,
  draft: string,
  specId?: string,
) {
  const { pending, open, key } = useRequestSlot<DirectIntent>(`rein:direct:{instance}:${scope}`)
  const editKey = pending ? `${key}:edit:${pending.id}` : ''
  const initialized = useRef('')
  useEffect(() => {
    if (!editKey || !pending) {
      initialized.current = ''
      return
    }
    if (initialized.current !== editKey) {
      initialized.current = editKey
      const saved = sessionStorage.getItem(editKey) ?? pending.body
      if (!draft) {
        if (saved) restore(saved)
        return
      }
    }
    sessionStorage.setItem(editKey, draft)
  }, [editKey, pending, draft, restore])

  async function send(
    body: string,
    target: string | undefined,
    config: ConfigOverrides | undefined,
    route: () => Promise<'chat' | 'confirmed' | 'preserved'>,
    post: (intent: DirectIntent) => Promise<string | undefined>,
    action?: RequestAction,
    recover?: (run: { id: string; session: string }) => Promise<string | undefined>,
  ): Promise<{ confirmed: boolean; submitted?: string; nextKey?: string; notice?: string }> {
    const slot = await open()
    const previous = slot.saved
    const clear = (id: string) => {
      if (!slot.clear(id)) return false
      sessionStorage.removeItem(`${key}:edit:${id}`)
      return true
    }
    if (action && (!previous || previous.id !== pending?.id)) return { confirmed: false }
    if (previous) {
      const result = await request<Receipt & { run?: { id: string; session: string } }>(
        `/api/run-requests/${previous.id}`,
        {
          method: action === 'discard' ? 'DELETE' : 'GET',
        },
      )
      if (result.state === 'discarded' || result.state === 'deleted' || result.state === 'legacy') {
        clear(previous.id)
        return {
          confirmed: false,
          notice:
            result.state === 'discarded'
              ? '已放弃未提交消息，当前草稿已保留。'
              : '旧执行无法重新验证，请核对历史。',
        }
      }
      if (result.state === 'accepted') {
        // Selecting a recovered first turn must not issue another POST.
        if (!result.run) throw new Error('缺少执行记录，请稍后再查。')
        const nextKey = previous.target ? undefined : await recover?.(result.run)
        return {
          confirmed: clear(previous.id),
          submitted: previous.body === body ? draft : previous.body,
          nextKey,
          notice: '已确认原消息已受理。',
        }
      }
      if (result.state !== 'missing' || action === 'discard')
        throw new Error('无法确认原请求，请稍后查询。')
      if (action === 'check') return { confirmed: false, notice: '尚未查到原消息。可重试或放弃。' }
      if (action !== 'retry' && previous.body !== body)
        throw new Error('上次提交待确认，当前输入已保留。请选择重试原消息或放弃。')
      if (specId && !previous.revision) throw new Error('原稿缺少 Spec 版本，请放弃后重新核对。')
    } else {
      const result = await route()
      if (result !== 'chat') return { confirmed: result === 'confirmed' }
    }
    const intent = previous ?? {
      id: crypto.randomUUID(),
      body,
      target,
      config,
      revision: specId
        ? (await request<{ revision: string }>(`/api/specs/${specId}/chat`)).revision
        : undefined,
    }
    if (!slot.save(intent)) return { confirmed: false }
    try {
      const nextKey = await post(intent)
      return {
        confirmed: clear(intent.id),
        submitted: body === intent.body ? draft : intent.body,
        nextKey,
      }
    } catch (error) {
      if (error instanceof HttpError && error.status >= 400 && error.status < 500 && !previous)
        clear(intent.id)
      throw error
    }
  }
  return { send, pending }
}
