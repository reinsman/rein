import { useEffect, useEffectEvent, useRef, useState } from 'react'
import type ForceGraph from 'force-graph'
import type { CanvasCustomRenderFn } from 'force-graph'
import { Maximize, Minus, Plus } from 'lucide-react'
import { Action } from './shared'

export type MemoryBranch = {
  id: string
  label: string
  path?: string
  textColor?: string
  items?: {
    id: string
    title: string
    parentId?: string
    related?: [branch: string, id: string][]
  }[]
}

type GraphNode = {
  id: string
  label: string
  group: string
  color?: string
  textColor?: string
  kind: 'agent' | 'branch' | 'item'
  target?: string
  path?: string
  parent?: string
  x?: number
  y?: number
  bounds?: [number, number, number, number]
}

const maxLabelWidth = 128

function recordId(branch: string, id: string) {
  return `record:${branch}:${id}`
}

function graphData(agent: string, branches: MemoryBranch[]) {
  const nodes: GraphNode[] = [
    { id: 'agent', label: agent, group: 'agent', kind: 'agent', path: '' },
  ]
  const links: { source: string; target: string }[] = []
  branches.forEach(({ id, label, path, textColor, items }) => {
    const branchId = `branch:${id}`
    nodes.push({
      id: branchId,
      label,
      textColor,
      group: id,
      kind: 'branch',
      target: id,
      path,
      parent: 'agent',
    })
    links.push({ source: 'agent', target: branchId })
    items?.forEach(({ id: itemId, title, parentId, related }) => {
      const nodeId = recordId(id, itemId)
      const parent = parentId ? recordId(id, parentId) : branchId
      nodes.push({
        id: nodeId,
        label: title,
        textColor,
        group: id,
        kind: 'item',
        target: itemId,
        path: itemId,
        parent,
      })
      links.push({ source: parent, target: nodeId })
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

function drawNode(
  node: GraphNode,
  ctx: CanvasRenderingContext2D,
  scale: number,
  tone?: 'dim' | 'match' | 'selected',
) {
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
  const highlighted = tone === 'match' || tone === 'selected'
  const width = ctx.measureText(label).width + (root || highlighted ? 18 / scale : fontSize * 0.2)
  const height = root || highlighted ? (root ? 28 : 24) / scale : fontSize * 1.2
  node.bounds = [x - width / 2, y - height / 2, width, height]
  ctx.save()
  if (tone === 'dim') ctx.globalAlpha = 0.42
  if (root || highlighted) {
    if (root && !highlighted) {
      ctx.shadowColor = 'rgba(8, 102, 255, 0.25)'
      ctx.shadowBlur = 9 * window.devicePixelRatio
      ctx.shadowOffsetY = 2 * window.devicePixelRatio
    }
    ctx.fillStyle = tone === 'selected' ? '#064caf' : '#eaf2ff'
    ctx.beginPath()
    ctx.roundRect(...node.bounds, 6 / scale)
    ctx.fill()
    ctx.shadowColor = 'transparent'
    if (tone === 'match') {
      ctx.strokeStyle = '#6b9be2'
      ctx.lineWidth = 1 / scale
      ctx.stroke()
    }
  } else {
    ctx.fillStyle = 'rgba(255, 255, 255, 0.8)'
    ctx.fillRect(...node.bounds)
  }
  ctx.textAlign = 'center'
  ctx.textBaseline = 'middle'
  ctx.fillStyle =
    tone === 'selected'
      ? '#fff'
      : root || highlighted
        ? '#064caf'
        : (node.textColor ?? node.color ?? '#202632')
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
  matches,
  focus,
  onMatch,
  onBranch,
  onItem,
}: {
  agent: string
  branches: MemoryBranch[]
  ready: boolean
  matches?: ReadonlySet<string>
  focus?: { path: string }
  onMatch?: (path: string) => void
  onBranch: (id?: string) => void
  onItem: (branch: string, id: string) => void
}) {
  const canvasHost = useRef<HTMLDivElement>(null)
  const renderedModel = useRef<string>(undefined)
  const fittedFrames = useRef<number | null>(0)
  const cameraTarget = useRef<string>(undefined)
  const hadMatches = useRef(false)
  const [graph, setGraph] = useState<ForceGraph<GraphNode>>()
  const [failed, setFailed] = useState(false)
  const model = JSON.stringify(graphData(agent, branches))
  const clickNode = useEffectEvent((node: GraphNode) => {
    if (matches) {
      if (node.path !== undefined && matches.has(node.path)) onMatch?.(node.path)
      return
    }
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
    if (cameraTarget.current !== undefined) {
      const node = instance.graphData().nodes.find(({ path }) => path === cameraTarget.current)
      if (typeof node?.x === 'number' && typeof node.y === 'number') {
        const center = instance.centerAt()
        if (Math.hypot(center.x - node.x, center.y - node.y) * instance.zoom() > 0.25) {
          instance.centerAt(node.x, node.y)
        }
      }
      return
    }
    const frames = fittedFrames.current
    if (!ready || frames === null || frames >= 6) return
    fittedFrames.current = fitMemoryGraph(instance) ? 0 : frames + 1
  })

  function releaseCamera() {
    fittedFrames.current = null
    cameraTarget.current = undefined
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
              .nodeAutoColorBy('group')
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

  const focusedPath = focus?.path
  useEffect(() => {
    if (!graph) return
    const nodes = new Map(graph.graphData().nodes.map((node) => [node.id, node]))
    const lineage = new Set<string>()
    for (const node of nodes.values()) {
      if (node.path === undefined || !matches?.has(node.path)) continue
      for (
        let parent = node.parent;
        parent && !lineage.has(parent);
        parent = nodes.get(parent)?.parent
      ) {
        lineage.add(parent)
      }
    }
    const draw: CanvasCustomRenderFn<GraphNode> = (node, ctx, scale) => {
      const matched = node.path !== undefined && matches?.has(node.path)
      const tone = matched
        ? node.path === focusedPath
          ? 'selected'
          : 'match'
        : matches?.size && !lineage.has(node.id)
          ? 'dim'
          : undefined
      drawNode(node, ctx, scale, tone)
    }
    graph.nodeCanvasObject(draw).linkColor(({ target }) => {
      const node = typeof target === 'object' ? target : nodes.get(String(target))
      if (!matches?.size) return 'rgba(0, 0, 0, 0.15)'
      return node && (lineage.has(node.id) || (node.path !== undefined && matches.has(node.path)))
        ? '#83a9e3'
        : 'rgba(0, 0, 0, 0.08)'
    })
  }, [graph, model, matches, focusedPath])

  useEffect(() => {
    if (!graph || !focus) return
    fittedFrames.current = null
    cameraTarget.current = focus.path
    updateCamera(graph)
    return () => {
      cameraTarget.current = undefined
    }
  }, [graph, model, focus])

  useEffect(() => {
    if (hadMatches.current && !matches && graph) {
      fittedFrames.current = 0
      updateCamera(graph)
    }
    hadMatches.current = Boolean(matches)
  }, [graph, matches])

  return (
    <div
      className="memory-canvas"
      onPointerMoveCapture={(event) => {
        if (event.buttons) releaseCamera()
      }}
      onWheelCapture={releaseCamera}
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
      {graph && (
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
              cameraTarget.current = undefined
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
