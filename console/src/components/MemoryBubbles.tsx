import { useEffect, useEffectEvent, useRef, useState } from 'react'

export type MemoryBubble = {
  id: string
  cardId: string
  category: string
  tone: string
  title: string
  summary: string
  source?: string
  score?: number
}

export type BubbleSelection = { cardId: string; fragmentId?: string }

function isSelected(selection: BubbleSelection | undefined, cardId?: string, fragmentId?: string) {
  return (
    selection !== undefined &&
    selection.cardId === cardId &&
    (!selection.fragmentId || selection.fragmentId === fragmentId)
  )
}

function fitLabel(button: HTMLButtonElement, label: HTMLSpanElement) {
  if (label.scrollWidth <= label.clientWidth) return

  button.style.width = 'var(--memory-bubble-max)'
  const characters = Array.from(label.textContent ?? '')
  let start = 0
  let end = characters.length
  while (start < end) {
    const length = Math.ceil((start + end) / 2)
    label.textContent = characters.slice(0, length).join('').trimEnd() + '...'
    if (label.scrollWidth <= label.clientWidth) start = length
    else end = length - 1
  }
  label.textContent = characters.slice(0, start).join('').trimEnd() + '...'
}

export function MemoryBubbles({
  items,
  selection,
  suspended,
  onSelect,
  onClear,
}: {
  items: readonly MemoryBubble[]
  selection?: BubbleSelection
  suspended: boolean
  onSelect: (item: MemoryBubble) => void
  onClear: () => void
}) {
  const fieldRef = useRef<HTMLDivElement>(null)
  const [inspection, setInspection] = useState<{
    items: readonly MemoryBubble[]
    item: MemoryBubble
    nearBottom: boolean
  }>()
  const select = useEffectEvent(onSelect)
  const matches = useEffectEvent((item: MemoryBubble) =>
    isSelected(selection, item.cardId, item.id),
  )
  const suspend = useRef<() => void>(undefined)
  const shouldSuspend = useEffectEvent(() => suspended)

  useEffect(() => {
    if (!fieldRef.current || !items.length) return
    const field: HTMLDivElement = fieldRef.current
    const reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)')
    const particles = new Map<HTMLButtonElement, Animation>()
    let onScreen = false
    let pending = [...items]
    let timer: number | undefined
    let hovered: HTMLButtonElement | undefined

    const canPlay = () =>
      onScreen &&
      !document.hidden &&
      !reducedMotion.matches &&
      !shouldSuspend() &&
      field.clientWidth > 0

    function schedule() {
      if (!canPlay() || timer !== undefined) return
      if (pending.length) {
        timer = window.setTimeout(
          () => {
            timer = undefined
            if (!canPlay()) return
            const preferred = pending.findIndex((item) => matches(item))
            const [next] = pending.splice(Math.max(0, preferred), 1)
            spawn(next)
            schedule()
          },
          pending.length === items.length ? 0 : 330,
        )
      } else if (!particles.size) {
        timer = window.setTimeout(() => {
          timer = undefined
          pending = [...items]
          schedule()
        }, 450)
      }
    }

    function release() {
      if (!hovered) return
      hovered.removeAttribute('data-hovered')
      if (canPlay()) particles.get(hovered)?.play()
      hovered = undefined
      setInspection(undefined)
    }

    function spawn(item: MemoryBubble) {
      const button = document.createElement('button')
      const dot = document.createElement('span')
      const label = document.createElement('span')
      button.type = 'button'
      button.tabIndex = -1
      button.className = 'memory-bubble'
      button.dataset.tone = item.tone
      button.dataset.card = item.cardId
      button.dataset.fragment = item.id
      button.setAttribute('aria-pressed', String(matches(item)))
      dot.className = 'memory-dot'
      label.className = 'memory-bubble-label'
      label.textContent = `${item.category}：${item.title}`
      button.setAttribute('aria-label', label.textContent)
      button.append(dot, label)
      field.append(button)
      fitLabel(button, label)

      const margin = 8
      const maxX = Math.max(margin, field.clientWidth - button.offsetWidth - margin)
      const startX = margin + Math.random() * (maxX - margin)
      const drift = Math.random() * 36 - 18
      const bottom = field.clientHeight + 6
      const distance = bottom + button.offsetHeight + 6
      const frame = (offset: number, sway: number, opacity: number) => ({
        offset,
        opacity,
        transform: `translate3d(${Math.max(margin, Math.min(maxX, startX + sway))}px, ${bottom - distance * offset}px, 0)`,
      })
      const animation = button.animate(
        [
          frame(0, 0, 0),
          frame(0.13, drift * 0.4, 1),
          frame(0.5, drift, 1),
          frame(0.76, drift * 0.3, 1),
          frame(1, -drift * 0.4, 0),
        ],
        { duration: 4900 + Math.random() * 900, fill: 'both', easing: 'linear' },
      )
      particles.set(button, animation)

      button.onpointerenter = (event) => {
        if (event.pointerType === 'touch') return
        release()
        hovered = button
        button.setAttribute('data-hovered', '')
        animation.pause()
        const nearBottom =
          field.getBoundingClientRect().bottom - button.getBoundingClientRect().bottom < 78
        setInspection({ items, item, nearBottom })
      }
      button.onpointerleave = () => {
        if (hovered === button) release()
      }
      button.onclick = () => {
        release()
        select(item)
      }
      animation.onfinish = () => {
        if (hovered === button) release()
        particles.delete(button)
        button.remove()
        schedule()
      }
    }

    function clearParticles() {
      window.clearTimeout(timer)
      timer = undefined
      release()
      for (const [button, animation] of particles) {
        animation.onfinish = null
        animation.cancel()
        button.remove()
      }
      particles.clear()
      pending = [...items]
    }

    function sync() {
      if (reducedMotion.matches) {
        clearParticles()
        field.dataset.reducedMotion = ''
        return
      }
      delete field.dataset.reducedMotion
      if (canPlay()) {
        for (const [button, animation] of particles) {
          if (button !== hovered && animation.playState === 'paused') animation.play()
        }
        schedule()
      } else {
        window.clearTimeout(timer)
        timer = undefined
        release()
        for (const animation of particles.values()) {
          if (animation.playState === 'running') animation.pause()
        }
      }
    }

    const observer = new IntersectionObserver(([entry]) => {
      onScreen = entry.isIntersecting
      sync()
    })
    observer.observe(field)
    let width = field.clientWidth
    let height = field.clientHeight
    const resize = new ResizeObserver(() => {
      const nextWidth = field.clientWidth
      const nextHeight = field.clientHeight
      if (!nextWidth || !nextHeight || (nextWidth === width && nextHeight === height)) return
      width = nextWidth
      height = nextHeight
      clearParticles()
      sync()
    })
    resize.observe(field)
    reducedMotion.addEventListener('change', sync)
    document.addEventListener('visibilitychange', sync)
    suspend.current = sync
    sync()
    return () => {
      window.clearTimeout(timer)
      observer.disconnect()
      resize.disconnect()
      reducedMotion.removeEventListener('change', sync)
      document.removeEventListener('visibilitychange', sync)
      for (const [button, animation] of particles) {
        animation.onfinish = null
        animation.cancel()
        button.remove()
      }
      delete field.dataset.reducedMotion
      suspend.current = undefined
    }
  }, [items])

  useEffect(() => suspend.current?.(), [suspended])

  useEffect(() => {
    for (const button of fieldRef.current?.querySelectorAll('button') ?? []) {
      const active = isSelected(selection, button.dataset.card, button.dataset.fragment)
      button.setAttribute('aria-pressed', String(active))
    }
  }, [selection])

  const hovered = inspection?.items === items ? inspection : undefined
  const selectedItems = selection
    ? items.filter((item) => isSelected(selection, item.cardId, item.id))
    : []
  const active = hovered?.item ?? (selectedItems.length === 1 ? selectedItems[0] : undefined)
  return (
    <div
      className="memory-canvas"
      role="region"
      aria-label="记忆碎片"
      onClick={(event) => {
        if (event.target instanceof Element && !event.target.closest('.memory-bubble')) onClear()
      }}
    >
      <div className="memory-bubble-field" ref={fieldRef} />
      <div className="memory-bubbles-static">
        {items.map((item) => (
          <button
            className="memory-bubble"
            key={item.id}
            type="button"
            data-tone={item.tone}
            aria-pressed={isSelected(selection, item.cardId, item.id)}
            onClick={() => onSelect(item)}
            onPointerEnter={(event) => {
              if (event.pointerType === 'touch') return
              const nearBottom =
                (fieldRef.current?.getBoundingClientRect().bottom ?? 0) -
                  event.currentTarget.getBoundingClientRect().bottom <
                78
              setInspection({ items, item, nearBottom })
            }}
            onPointerLeave={() => setInspection(undefined)}
          >
            <span className="memory-dot" />
            <span className="memory-bubble-label">
              {item.category}：{item.title}
            </span>
          </button>
        ))}
      </div>
      {active && (
        <div
          className="memory-bubble-inspection"
          role="region"
          aria-label="碎片摘要"
          data-tone={active.tone}
          data-above={hovered?.nearBottom || undefined}
        >
          <div className="memory-bubble-inspection-meta">
            <span className="memory-category">
              <span className="memory-dot" />
              {active.category}
            </span>
            {active.source && <span className="memory-bubble-source">{active.source}</span>}
            {active.score !== undefined && (
              <span className="memory-score">相关性 {active.score.toFixed(2)}</span>
            )}
          </div>
          <strong>{active.summary}</strong>
        </div>
      )}
    </div>
  )
}
