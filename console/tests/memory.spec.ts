import { randomUUID } from 'node:crypto'
import { readFile } from 'node:fs/promises'
import { dirname, join } from 'node:path'
import { expect, test } from '@playwright/test'

type Point = { x: number; y: number }
type MemoryCanvas = HTMLCanvasElement & {
  drawnLabels?: Map<string, Point & { font: string; scale: number }>
  drawnLinks?: number
}

test('Agent settings sync OpenViking memory, persist it, and switch back to the project index', async ({
  page,
  request,
}, testInfo) => {
  const { agents } = await (await request.get('/api/agents')).json()
  const { skills: _skills, ...base } = agents.find((agent: { name: string }) => agent.name === 'pi')
  const name = 'memory-agent'
  const basePath = `viking://user/default/peers/${name}`
  const agentUrl = `/api/agents/${name}`
  expect((await request.post('/api/agents', { data: { ...base, name } })).ok()).toBeTruthy()

  await page.goto('/')
  await page.getByRole('button', { name: `与${name}对话` }).click()
  const memory = page.getByRole('region', { name: 'Memory 栏' })
  const categories = memory.getByRole('group', { name: '记忆分类' })
  await expect(categories.getByRole('button', { name: /^项目/ })).toBeVisible()
  const settings = page.getByRole('button', { name: `${name}设置` })
  const dialog = page.getByRole('dialog', { name: `Agent 设置 · ${name}` })
  const source = dialog.getByRole('combobox', { name: '接入记忆' })
  const sync = dialog.getByRole('button', { name: '同步记忆', exact: true })
  async function openMemorySettings() {
    await settings.click()
    await dialog.getByRole('button', { name: '记忆', exact: true }).click()
  }

  await openMemorySettings()
  await expect(source).toHaveText('关闭记忆')
  await source.click()
  const options = page.getByRole('listbox')
  await expect(options.getByRole('option', { name: '关闭记忆' }).locator('svg')).toBeVisible()
  const openViking = options.getByRole('option', { name: 'OpenViking 托管' })
  await expect(openViking.locator('svg')).toBeVisible()
  await openViking.click()
  await expect(dialog.getByRole('textbox', { name: 'OV 基础路径' })).toHaveValue(basePath)
  await expect(dialog.getByText('连接正常')).toBeVisible()
  await expect(sync).toBeDisabled()
  await dialog.getByRole('button', { name: '保存配置' }).click()
  await expect(dialog).toBeHidden()
  await expect(memory.getByText('请在 Agent 设置中同步 OpenViking 记忆。')).toBeVisible()

  await openMemorySettings()
  await sync.click()
  await expect(dialog.getByText('最近同步')).toBeVisible()
  const { memory: disk } = JSON.parse(
    await readFile(join(dirname(base.directory), 'agents', `${name}.json`), 'utf8'),
  )
  expect(disk).toEqual({
    provider: 'openviking',
    base_path: basePath,
    last_synced_at: expect.any(Number),
  })
  await expect(sync).toBeEnabled()
  await dialog.screenshot({
    path: testInfo.outputPath('openviking-settings-desktop.png'),
    animations: 'disabled',
  })
  await page.screenshot({
    path: testInfo.outputPath('openviking-settings-full-desktop.png'),
    fullPage: true,
    animations: 'disabled',
  })
  await dialog.getByRole('button', { name: '关闭 Agent 设置' }).click()
  await categories.getByRole('button', { name: 'preferences 2' }).click()
  const records = memory.getByRole('region', { name: 'preferences节点' })
  await records.getByRole('button', { name: 'shortcuts.md' }).click()
  await expect(records.getByText('保留编辑器快捷键。')).toBeVisible()
  await expect(categories.getByRole('button', { name: /^项目/ })).toHaveCount(0)
  await expect(memory.locator('canvas').first()).toBeVisible()
  await memory.screenshot({
    path: testInfo.outputPath('openviking-graph-desktop.png'),
    animations: 'disabled',
  })

  const invalid = await request.put(agentUrl, {
    data: { ...base, name, memory: { provider: 'openviking', base_path: `${basePath}/../other` } },
  })
  expect(invalid.status()).toBe(400)
  expect((await (await request.get(`${agentUrl}/memory`)).json()).entries).toHaveLength(3)

  await page.reload()
  await page.getByRole('button', { name: `与${name}对话` }).click()
  await expect(categories.getByRole('button', { name: 'preferences 2' })).toBeVisible()
  await openMemorySettings()
  await page.setViewportSize({ width: 390, height: 844 })
  await expect(dialog.getByText('最近同步')).toBeVisible()
  await expect(page.locator('.agent-config-dialog .MuiDialog-container')).toHaveCSS('opacity', '1')
  await dialog.screenshot({
    path: testInfo.outputPath('openviking-settings-mobile.png'),
    animations: 'disabled',
  })
  await page.screenshot({
    path: testInfo.outputPath('openviking-settings-full-mobile.png'),
    fullPage: true,
    animations: 'disabled',
  })
  await source.click()
  await options.getByRole('option', { name: '关闭记忆' }).click()
  await dialog.getByRole('button', { name: '保存配置' }).click()
  await expect(dialog).toBeHidden()
  await page.getByRole('button', { name: 'Memory', exact: true }).click()
  await expect(categories.getByRole('button', { name: /^项目/ })).toBeVisible()
  await expect(categories.getByRole('button', { name: /^preferences/ })).toHaveCount(0)
})

test('Agent Memory draws expandable branches for its own activity on desktop and mobile', async ({
  page,
  request,
}, testInfo) => {
  const { agents } = await (await request.get('/api/agents')).json()
  const directory = agents.find((agent: { name: string }) => agent.name === 'pi').directory
  const requirement = { id: randomUUID(), title: '发布检查', description: '' }
  const project = {
    id: randomUUID(),
    name: '图谱项目',
    directories: [directory],
    preferred_directory: directory,
    requirements: [requirement],
  }
  expect(
    (await request.post('/api/projects', { data: { project, previous: null } })).ok(),
  ).toBeTruthy()
  expect(
    (
      await request.post('/api/workflow/settings', {
        data: { main_agent: 'pi', coding_agents: ['pi'], automatic: false },
      })
    ).ok(),
  ).toBeTruthy()
  const specResponse = await request.post('/api/specs', {
    data: { requirement_id: requirement.id, title: '发布流程 Spec', description: '' },
  })
  expect(specResponse.ok()).toBeTruthy()
  const { spec } = await specResponse.json()
  const chatResponse = await request.post(`/api/specs/${spec.id}/chat`, {
    data: { prompt: '检查发布顺序', request_id: randomUUID() },
  })
  expect(chatResponse.ok()).toBeTruthy()
  const { run } = await chatResponse.json()
  await expect
    .poll(async () => (await (await request.get(`/api/runs/${run.run_id}`)).json()).run.state)
    .toBe('completed')
  const taskResponse = await request.post('/api/tasks', {
    data: { requirement_id: requirement.id, title: '验证发布流程', role: 'coding' },
  })
  expect(taskResponse.ok()).toBeTruthy()
  const { task } = await taskResponse.json()
  expect(
    (await request.post(`/api/tasks/${task.id}/action`, { data: { action: 'start' } })).ok(),
  ).toBeTruthy()
  await expect
    .poll(async () => {
      const { tasks } = await (await request.get('/api/workflow')).json()
      return tasks.find((entry: { id: string }) => entry.id === task.id)?.status
    })
    .toBe('done')

  const errors: string[] = []
  page.on('pageerror', (error) => errors.push(error.message))
  await page.addInitScript(() => {
    const { clearRect, lineTo } = CanvasRenderingContext2D.prototype
    CanvasRenderingContext2D.prototype.clearRect = function (
      ...args: Parameters<typeof clearRect>
    ) {
      const canvas = this.canvas as MemoryCanvas
      if (canvas.closest('.memory-canvas-host')) {
        canvas.drawnLabels?.clear()
        canvas.drawnLinks = 0
      }
      clearRect.apply(this, args)
    }
    CanvasRenderingContext2D.prototype.lineTo = function (...args: Parameters<typeof lineTo>) {
      const canvas = this.canvas as MemoryCanvas
      if (canvas.drawnLinks !== undefined) canvas.drawnLinks++
      lineTo.apply(this, args)
    }
    const fillText = CanvasRenderingContext2D.prototype.fillText
    CanvasRenderingContext2D.prototype.fillText = function (
      this: CanvasRenderingContext2D,
      ...args: Parameters<typeof fillText>
    ) {
      const canvas = this.canvas as MemoryCanvas
      if (canvas.closest('.memory-canvas-host')) {
        const [label, x, y] = args
        const transform = this.getTransform()
        const point = transform.transformPoint({ x, y })
        const labels = (canvas.drawnLabels ??= new Map())
        labels.set(label, {
          x: (point.x * canvas.clientWidth) / canvas.width,
          y: (point.y * canvas.clientHeight) / canvas.height,
          font: this.font,
          scale: (transform.a * canvas.clientWidth) / canvas.width,
        })
      }
      fillText.apply(this, args)
    }
  })
  await page.goto('/')
  await page.getByRole('button', { name: '与pi对话', exact: true }).click()
  const memory = page.getByRole('region', { name: 'Memory 栏' })
  const memoryTab = memory.getByRole('tab', { name: '记忆', exact: true })
  const activityTab = memory.getByRole('tab', { name: '活动', exact: true })
  const activityPanel = memory.getByRole('tabpanel', { name: '活动' })
  const taskTitle = '验证发布流程'
  const categories = memory.getByRole('group', { name: '记忆分类' })
  const canvas = memory.locator('canvas').first()
  await expect(memoryTab).toHaveAttribute('aria-selected', 'true')
  const header = await memory.locator('header.panel-header').boundingBox()
  const tabs = await memory.getByRole('tablist', { name: 'Agent 信息页签' }).boundingBox()
  expect(tabs!.y).toBeGreaterThanOrEqual(header!.y + header!.height)
  await expect(categories.getByRole('button')).toHaveCount(6)
  await expect(categories.getByRole('button', { name: /^项目 [1-9]/ })).toBeVisible()
  await expect(canvas).toBeVisible()

  const nodePosition = (label: string) =>
    canvas.evaluate((element: MemoryCanvas, name) => element.drawnLabels?.get(name), label)
  async function expectFittedGraph() {
    await expect
      .poll(() =>
        canvas.evaluate((element: MemoryCanvas) => {
          const root = element.drawnLabels?.get('pi')
          const nodes = Array.from(element.drawnLabels?.values() ?? [])
          const left = Math.min(...nodes.map(({ x }) => x))
          const right = Math.max(...nodes.map(({ x }) => x))
          const top = Math.min(...nodes.map(({ y }) => y))
          const bottom = Math.max(...nodes.map(({ y }) => y))
          return (
            !!root &&
            /^(bold|700) /.test(root.font) &&
            nodes.length > 7 &&
            left >= 0 &&
            top >= 0 &&
            right <= element.clientWidth &&
            bottom <= element.clientHeight &&
            Math.hypot(
              (left + right - element.clientWidth) / 2,
              (top + bottom - element.clientHeight) / 2,
            ) < 3
          )
        }),
      )
      .toBe(true)
  }
  await expect
    .poll(async () =>
      canvas.evaluate(
        (element: MemoryCanvas, labels) => {
          const nodes = element.drawnLabels
          return (
            !!nodes &&
            labels.every((label) => nodes.has(label)) &&
            (element.drawnLinks ?? 0) >= nodes.size + 4
          )
        },
        [project.name, requirement.title, '验证发布流程', '发布流程 Spec', '发布流程 Spec · 会话'],
      ),
    )
    .toBe(true)
  const stableNodePosition = async (label: string) => {
    await expect
      .poll(() =>
        canvas.evaluate(async (element: MemoryCanvas, name) => {
          const from = element.drawnLabels?.get(name)
          await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()))
          const to = element.drawnLabels?.get(name)
          return from && to ? Math.hypot(to.x - from.x, to.y - from.y) : Infinity
        }, label),
      )
      .toBeLessThan(0.2)
    return (await nodePosition(label))!
  }

  await expectFittedGraph()
  await expect
    .poll(() =>
      canvas.evaluate((element: MemoryCanvas) => {
        const root = element.drawnLabels?.get('pi')
        return root
          ? Math.hypot(root.x - element.clientWidth / 2, root.y - element.clientHeight / 2)
          : 0
      }),
    )
    .toBeGreaterThan(10)
  const separator = page.getByRole('separator', { name: '调整聊天与任务栏宽度' })
  const canvasWidth = () => canvas.evaluate((element) => element.clientWidth)
  const originalWidth = await canvasWidth()
  const originalZoom = (await stableNodePosition('项目')).scale
  for (let i = 0; i < 6; i++) await separator.press('ArrowRight')
  await expect.poll(canvasWidth).toBeLessThan(originalWidth - 100)
  await expect.poll(async () => (await nodePosition('pi'))?.scale).toBeLessThan(originalZoom * 0.9)
  await expectFittedGraph()
  const narrowZoom = (await stableNodePosition('项目')).scale
  for (let i = 0; i < 6; i++) await separator.press('ArrowLeft')
  await expect.poll(canvasWidth).toBe(originalWidth)
  await expect.poll(async () => (await nodePosition('pi'))?.scale).toBeGreaterThan(narrowZoom * 1.1)
  await expectFittedGraph()
  if (process.env.REIN_MEMORY_SCREENSHOTS)
    await memory.screenshot({ path: testInfo.outputPath('memory-desktop.png') })

  await expect(memory.getByRole('region', { name: '项目节点' })).toHaveCount(0)
  const projectNode = await stableNodePosition('项目')
  await canvas.hover({ position: projectNode })
  await expect(canvas).toHaveClass(/clickable/)
  await canvas.click({ position: projectNode })
  await expect(memory.getByRole('region', { name: '项目节点' })).toContainText(project.name)

  const leaf = await stableNodePosition(project.name)
  const box = (await canvas.boundingBox())!
  const direct = (await nodePosition('项目'))!
  const indirect = (await nodePosition('需求'))!
  const agentBeforeDrag = (await nodePosition('pi'))!
  const movedBy = async (label: string, start: Point) => {
    const position = (await nodePosition(label))!
    return Math.hypot(position.x - start.x, position.y - start.y)
  }
  await page.mouse.move(box.x + leaf.x, box.y + leaf.y)
  await expect(canvas).toHaveClass(/clickable/)
  await page.mouse.down()
  try {
    await page.mouse.move(box.x + leaf.x + 100, box.y + leaf.y + 80, { steps: 12 })
    await expect.poll(() => movedBy('项目', direct)).toBeGreaterThan(10)
    await expect.poll(() => movedBy('需求', indirect)).toBeGreaterThan(5)
    await expect.poll(() => movedBy('pi', agentBeforeDrag)).toBeGreaterThan(5)
  } finally {
    await page.mouse.up()
  }
  const released = (await nodePosition(project.name))!
  await expect.poll(() => movedBy(project.name, released)).toBeGreaterThan(2)

  for (const [branch, title] of [
    ['需求', requirement.title],
    ['任务', '验证发布流程'],
    ['Spec', '发布流程 Spec'],
    ['会话', '发布流程 Spec'],
  ]) {
    await categories.getByRole('button', { name: new RegExp(`^${branch} `) }).press('Enter')
    await expect(memory.getByRole('region', { name: `${branch}节点` })).toContainText(title)
  }
  await expect(memory.getByRole('region', { name: '会话节点' })).toContainText('验证发布流程')
  await memory.getByRole('button', { name: '放大图谱' }).click()
  const manualZoom = (await stableNodePosition('pi')).scale
  await separator.press('ArrowRight')
  await expect.poll(canvasWidth).toBeLessThan(originalWidth)
  await expect.poll(async () => (await nodePosition('pi'))?.scale).toBeCloseTo(manualZoom, 2)
  await separator.press('ArrowLeft')
  await memory.getByRole('button', { name: '适应视图' }).click()
  await expectFittedGraph()

  await memoryTab.press('ArrowRight')
  await expect(activityTab).toBeFocused()
  await activityTab.press('Enter')
  await expect(canvas).toBeHidden()
  const taskCards = activityPanel
    .getByRole('list', { name: '任务活动时间线' })
    .getByRole('listitem')
    .filter({ has: page.getByRole('button', { name: `查看任务 ${taskTitle}` }) })
  await expect(taskCards).toHaveCount(2)
  await expect(taskCards.first()).toContainText('已完成')
  await expect(taskCards.first()).toContainText('Fixture task completed.')
  await expect(taskCards.last()).toContainText('开始执行')
  const [finishedAt, startedAt] = await taskCards
    .locator('time')
    .evaluateAll((times: HTMLTimeElement[]) => times.map((time) => Date.parse(time.dateTime)))
  expect(finishedAt).toBeGreaterThanOrEqual(startedAt)
  if (process.env.REIN_MEMORY_SCREENSHOTS)
    await memory.screenshot({
      path: testInfo.outputPath('activity-desktop.png'),
      animations: 'disabled',
    })
  await taskCards
    .first()
    .getByRole('button', { name: `查看任务 ${taskTitle}` })
    .click()
  const detail = page.getByRole('region', { name: '任务详情' })
  await expect(detail.getByRole('heading', { name: taskTitle })).toBeVisible()
  await page.keyboard.press('Escape')
  await expect(detail).toBeHidden()
  await memoryTab.click()
  await expect(canvas).toBeVisible()
  await expect(memory.getByRole('region', { name: '会话节点' })).toBeVisible()

  await page.getByRole('button', { name: '与codex对话', exact: true }).click()
  await categories.getByRole('button', { name: /^项目 / }).click()
  await expect(memory.getByRole('region', { name: '项目节点' })).not.toContainText(project.name)
  await categories.getByRole('button', { name: /^会话 \d/ }).click()
  await expect(memory.getByRole('region', { name: '会话节点' })).not.toContainText('发布流程 Spec')
  await activityTab.click()
  await expect(activityPanel).not.toContainText(taskTitle)

  await page.getByRole('button', { name: '与pi对话', exact: true }).click()
  await page.setViewportSize({ width: 390, height: 844 })
  await page.getByRole('button', { name: 'Memory', exact: true }).click()
  const directChat = page.getByRole('button', { name: '私聊', exact: true })
  await expect(directChat).toBeVisible()
  await expectFittedGraph()
  await categories.getByRole('button', { name: /^Spec [1-9]/ }).click()
  await expect(memory.getByRole('region', { name: 'Spec节点' })).toContainText('发布流程 Spec')
  await expect(canvas).toBeVisible()
  const mobileSpec = await stableNodePosition('发布流程 Spec')
  const mobileBox = (await canvas.boundingBox())!
  expect(mobileSpec.x).toBeGreaterThan(0)
  expect(mobileSpec.x).toBeLessThan(mobileBox.width)
  expect(mobileSpec.y).toBeGreaterThan(0)
  expect(mobileSpec.y).toBeLessThan(mobileBox.height)
  if (process.env.REIN_MEMORY_SCREENSHOTS)
    await page.screenshot({ path: testInfo.outputPath('memory-mobile.png') })
  await activityTab.click()
  await expect(taskCards.first()).toBeVisible()
  if (process.env.REIN_MEMORY_SCREENSHOTS)
    await page.screenshot({
      path: testInfo.outputPath('activity-mobile.png'),
      animations: 'disabled',
    })
  await directChat.click()
  await expect(page.getByRole('heading', { name: 'pi', exact: true })).toBeVisible()
  await expect(memory).toBeHidden()
  expect(errors).toEqual([])
})
