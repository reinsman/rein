import { useEffect, useEffectEvent, useRef, useState } from 'react'
import type ForceGraph from 'force-graph'
import { Maximize, Minus, Plus } from 'lucide-react'
import { Action } from './shared'

export type MemoryLink = [branch: string, id: string]

export type MemoryBranch = {
  id: string
  label: string
  items?: {
    id: string
    title: string
    related?: MemoryLink[]
  }[]
}

type GraphNode = {
  id: string
  label: string
  group: string
  kind: 'agent' | 'branch' | 'item'
  target?: string
  x?: number
  y?: number
  bounds?: [number, number, number, number]
}

const maxLabelWidth = 128
const branchColors: Record<string, string> = {
  projects: '#206854',
  sessions: '#5c4b91',
  requirements: '#7b5413',
  tasks: '#5c4b91',
  specs: '#205b96',
}

function recordId(branch: string, id: string) {
  return `record:${branch}:${id}`
}

function graphData(agent: string, branches: MemoryBranch[]) {
  const nodes: GraphNode[] = [{ id: 'agent', label: agent, group: 'agent', kind: 'agent' }]
  const links: { source: string; target: string }[] = []
  branches.forEach(({ id, label, items }) => {
    const branchId = `branch:${id}`
    nodes.push({
      id: branchId,
      label,
      group: id,
      kind: 'branch',
      target: id,
    })
    links.push({ source: 'agent', target: branchId })
    items?.forEach(({ id: itemId, title, related }) => {
      const nodeId = recordId(id, itemId)
      nodes.push({
        id: nodeId,
        label: title,
        group: id,
        kind: 'item',
        target: itemId,
      })
      links.push({ source: branchId, target: nodeId })
      for (const [branch, target] of related ?? []) {
        links.push({ source: nodeId, target: recordId(branch, target) })
      }
    })
  })
  const nodeIds = new Set(nodes.map(({ id }) => id))
  return {
    nodes,
    links: links.filter(({ source, target }) => nodeIds.has(source) && nodeIds.has(target)),
  }
}

function drawNode(node: GraphNode, ctx: CanvasRenderingContext2D, scale: number) {
  const { x = 0, y = 0 } = node
  const root = node.kind === 'agent'
  const fontSize = (root ? 15 : 12) / scale
  ctx.font = `${root ? '700 ' : ''}${fontSize}px sans-serif`

  const chars = Array.from(node.label.replace(/\s+/g, ' '))
  let label = chars.join('')
  if (ctx.measureText(label).width > maxLabelWidth / scale) {
    do {
      chars.pop()
      label = `${chars.join('')}…`
    } while (ctx.measureText(label).width > maxLabelWidth / scale)
  }
  const width = ctx.measureText(label).width + (root ? 18 / scale : fontSize * 0.2)
  const height = root ? 28 / scale : fontSize * 1.2
  node.bounds = [x - width / 2, y - height / 2, width, height]
  ctx.save()
  if (root) {
    ctx.shadowColor = 'rgba(8, 102, 255, 0.25)'
    ctx.shadowBlur = 9 * window.devicePixelRatio
    ctx.shadowOffsetY = 2 * window.devicePixelRatio
    ctx.fillStyle = '#eaf2ff'
    ctx.beginPath()
    ctx.roundRect(...node.bounds, 6 / scale)
    ctx.fill()
    ctx.shadowColor = 'transparent'
  } else {
    ctx.fillStyle = 'rgba(255, 255, 255, 0.8)'
    ctx.fillRect(...node.bounds)
  }
  ctx.textAlign = 'center'
  ctx.textBaseline = 'middle'
  ctx.fillStyle = root ? '#064caf' : (branchColors[node.group] ?? '#202632')
  ctx.fillText(label, x, y)
  ctx.restore()
}

function fitMemoryGraph(graph: ForceGraph<GraphNode>) {
  const bounds = graph.getGraphBbox()
  if (!bounds) return false
  const [left, right] = bounds.x
  const [top, bottom] = bounds.y
  const x = (left + right) / 2
  const y = (top + bottom) / 2
  const width = graph.width()
  const height = graph.height()
  // Labels stay the same size on screen, so leave room for them in viewport pixels.
  const availableWidth = width - 2 * Math.min(maxLabelWidth / 2 + 8, width / 4)
  const availableHeight = height - 2 * Math.min(48, height / 4)
  const zoom = Math.max(
    graph.minZoom(),
    Math.min(graph.maxZoom(), availableWidth / (right - left), availableHeight / (bottom - top)),
  )
  const oldZoom = graph.zoom()
  const center = graph.centerAt()
  const zoomChanged = Math.abs(zoom - oldZoom) > oldZoom * 0.004
  const centerChanged = Math.hypot(x - center.x, y - center.y) * zoom > 0.25
  if (zoomChanged) graph.zoom(zoom)
  if (centerChanged) graph.centerAt(x, y)
  return zoomChanged || centerChanged
}

export function MemoryGraph({
  agent,
  branches,
  ready,
  zoomable = true,
  onBranch,
  onItem,
}: {
  agent: string
  branches: MemoryBranch[]
  ready: boolean
  zoomable?: boolean
  onBranch: (id?: string) => void
  onItem: (branch: string, id: string) => void
}) {
  const canvasHost = useRef<HTMLDivElement>(null)
  const renderedModel = useRef<string>(undefined)
  const fittedFrames = useRef<number | null>(0)
  const [graph, setGraph] = useState<ForceGraph<GraphNode>>()
  const [failed, setFailed] = useState(false)
  const model = JSON.stringify(graphData(agent, branches))
  const clickNode = useEffectEvent((node: GraphNode) => {
    if (node.kind === 'item' && node.target) onItem(node.group, node.target)
    else onBranch(node.target)
  })
  const updateData = useEffectEvent((instance: ForceGraph<GraphNode>) => {
    if (renderedModel.current === model) return
    instance.graphData(JSON.parse(model))
    renderedModel.current = model
    if (fittedFrames.current !== null) fittedFrames.current = 0
  })
  const updateCamera = useEffectEvent((instance: ForceGraph<GraphNode>) => {
    if (!canvasHost.current?.clientWidth) return
    const frames = fittedFrames.current
    if (!ready || frames === null || frames >= 6) return
    fittedFrames.current = fitMemoryGraph(instance) ? 0 : frames + 1
  })

  function releaseCamera() {
    fittedFrames.current = null
  }

  useEffect(() => {
    const host = canvasHost.current!
    let disposed = false
    let instance: ForceGraph<GraphNode> | undefined
    let observer: ResizeObserver | undefined
    void import('force-graph')
      .then(({ default: ForceGraph }) => {
        if (disposed) return
        const resize = () => {
          const { clientWidth, clientHeight } = host
          if (!clientWidth || !clientHeight) return
          if (!instance) {
            const current = new ForceGraph<GraphNode>(host)
              .nodeId('id')
              .linkColor(() => 'rgba(0, 0, 0, 0.15)')
              .nodeCanvasObject(drawNode)
              .nodePointerAreaPaint((node, color, ctx) => {
                if (!node.bounds) return
                ctx.fillStyle = color
                ctx.fillRect(...node.bounds)
              })
              .onNodeClick((node) => clickNode(node))
            current.onRenderFramePost(() => updateCamera(current))
            instance = current
            setGraph(() => instance)
          }
          if (clientWidth !== instance.width() || clientHeight !== instance.height()) {
            instance.width(clientWidth).height(clientHeight)
            if (fittedFrames.current !== null) fittedFrames.current = 0
          }
          updateData(instance)
        }
        observer = new ResizeObserver(resize)
        observer.observe(host)
        resize()
      })
      .catch(() => {
        if (!disposed) setFailed(true)
      })
    return () => {
      disposed = true
      observer?.disconnect()
      instance?._destructor()
      renderedModel.current = undefined
      host.replaceChildren()
    }
  }, [])

  useEffect(() => {
    if (graph && canvasHost.current?.clientWidth) {
      updateData(graph)
      updateCamera(graph)
    }
  }, [graph, model, ready])

  useEffect(() => {
    graph?.enableZoomInteraction(zoomable)
  }, [graph, zoomable])

  return (
    <div
      className="memory-canvas memory-graph"
      onPointerMoveCapture={(event) => {
        if (event.buttons) releaseCamera()
      }}
      onWheelCapture={zoomable ? releaseCamera : undefined}
    >
      <div
        className="memory-canvas-host"
        ref={canvasHost}
        role="img"
        aria-label={`${agent} 的记忆图谱`}
      />
      {failed && (
        <p className="memory-status" role="status">
          图谱加载失败，可通过下方分类查看记录。
        </p>
      )}
      {graph && zoomable && (
        <div className="memory-zoom" role="group" aria-label="图谱视图">
          <Action
            label="放大图谱"
            onClick={() => {
              releaseCamera()
              graph.zoom(graph.zoom() * 1.25)
            }}
          >
            <Plus size={16} />
          </Action>
          <Action
            label="缩小图谱"
            onClick={() => {
              releaseCamera()
              graph.zoom(graph.zoom() / 1.25)
            }}
          >
            <Minus size={16} />
          </Action>
          <Action
            label="适应视图"
            onClick={() => {
              fittedFrames.current = 0
              fitMemoryGraph(graph)
            }}
          >
            <Maximize size={15} />
          </Action>
        </div>
      )}
    </div>
  )
}
