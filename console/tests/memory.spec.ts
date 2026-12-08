import { randomUUID } from 'node:crypto'
import { readFile, rm, stat, unlink } from 'node:fs/promises'
import { dirname, join } from 'node:path'
import { expect, test, type Locator, type Page } from '@playwright/test'

type Point = { x: number; y: number }
type MemoryCanvas = HTMLCanvasElement & {
  drawnLabels?: Map<string, Point & { font: string; scale: number; color: string }>
  drawnLinks?: number
}

async function captureGraphLabels(page: Page) {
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
          color: String(this.fillStyle),
          scale: (transform.a * canvas.clientWidth) / canvas.width,
        })
      }
      fillText.apply(this, args)
    }
  })
}

test('Agent settings sync OpenViking memory, persist it, and switch back to the project index', async ({
  page,
  request,
}, testInfo) => {
  const { agents } = await (await request.get('/api/agents')).json()
  const { skills: _skills, ...base } = agents.find((agent: { name: string }) => agent.name === 'pi')
  const runtime = dirname(base.directory)
  const oldConnection = join(runtime, 'ov-connection.json')
  const { url: apiUrl, api_key: apiKey } = JSON.parse(await readFile(oldConnection, 'utf8'))
  const name = 'memory-agent'
  const basePath = `viking://user/default/peers/${name}`
  const agentUrl = `/api/agents/${name}`
  expect((await request.post('/api/agents', { data: { ...base, name } })).ok()).toBeTruthy()

  await captureGraphLabels(page)
  await page.goto('/')
  await page.getByRole('button', { name: '个人菜单' }).click()
  await page.getByRole('menuitem', { name: '设置', exact: true }).click()
  const system = page.getByRole('navigation', { name: '配置分类' })
  await system.getByRole('button', { name: '记忆', exact: true }).click()
  const connection = page.getByRole('region', { name: '记忆', exact: true })
  const providerSettings = connection.getByRole('region', { name: 'OpenViking', exact: true })
  const urlInput = providerSettings.getByRole('textbox', { name: 'API URL' })
  const keyInput = providerSettings.getByLabel('API Key', { exact: true })
  const connectionTest = providerSettings.getByRole('region', { name: '连接测试', exact: true })
  const testConnection = connectionTest.getByRole('button', { name: '测试连接', exact: true })
  const showDetails = connectionTest.getByRole('button', { name: '查看状态详情', exact: true })
  const hideDetails = connectionTest.getByRole('button', { name: '收起状态详情', exact: true })
  const testOutput = connectionTest.getByRole('region', { name: '连接测试输出' })
  await expect(providerSettings.getByRole('heading', { name: 'OpenViking' })).toBeVisible()
  await expect(providerSettings).toHaveCSS('border-left-width', '0px')
  await expect(providerSettings).toHaveCSS('border-bottom-width', '1px')
  await expect(urlInput).toHaveValue('')
  await expect(keyInput).toHaveAttribute('placeholder', '输入 API Key')
  await urlInput.fill(apiUrl)
  await keyInput.fill('wrong-test-key')
  await expect(keyInput).toHaveAttribute('type', 'password')
  await testConnection.click()
  await expect(connectionTest.getByRole('alert')).toContainText('API 拒绝访问')
  await expect(connection.getByText('连接异常').locator('svg')).toHaveCSS(
    'color',
    'rgb(174, 36, 48)',
  )
  await expect(testOutput).toBeHidden()
  await expect(showDetails).toHaveAttribute('aria-expanded', 'false')
  await showDetails.click()
  await expect(hideDetails).toHaveAttribute('aria-expanded', 'true')
  await expect(testOutput).toContainText(`GET ${apiUrl}/health`)
  await expect(testOutput).toContainText('HTTP 401')
  await expect(testOutput).toContainText('UNAUTHENTICATED')
  await expect(testOutput).not.toContainText('wrong-test-key')
  await urlInput.fill(`${apiUrl}/`)
  await keyInput.fill(apiKey)
  await testConnection.click()
  await expect(connection.getByText('连接正常')).toBeVisible()
  await expect(connection.getByText('连接正常').locator('svg')).toHaveCSS(
    'color',
    'rgb(20, 115, 78)',
  )
  await expect(testOutput).toBeHidden()
  await showDetails.press('Enter')
  await expect(testOutput).toContainText(`GET ${apiUrl}/api/v1/fs/ls`)
  await expect(testOutput.getByText('HTTP 200', { exact: true })).toHaveCount(2)
  await expect(testOutput).toContainText('"healthy": true')
  await expect(testOutput).toContainText('[已隐藏]')
  await expect(testOutput).not.toContainText(apiKey)
  await hideDetails.click()
  await expect(testOutput).toBeHidden()
  await providerSettings.getByRole('button', { name: '保存配置', exact: true }).click()
  await expect(keyInput).toHaveValue('')
  await expect(keyInput).toHaveAttribute('placeholder', '••••1234')
  const configFile = join(runtime, 'memory.json')
  expect(JSON.parse(await readFile(configFile, 'utf8'))).toEqual({ url: apiUrl, api_key: apiKey })
  expect((await stat(configFile)).mode & 0o777).toBe(0o600)
  expect(await (await request.get('/api/openviking/settings')).json()).toEqual({
    url: apiUrl,
    api_key_hint: '••••1234',
  })
  await unlink(oldConnection)
  await rm(join(runtime, 'openviking'), { recursive: true })
  await testConnection.click()
  await expect(connection.getByText('连接正常')).toBeVisible()
  await expect(testOutput).toBeHidden()
  await page.screenshot({
    path: testInfo.outputPath('openviking-system-desktop.png'),
    animations: 'disabled',
  })
  await page.setViewportSize({ width: 390, height: 844 })
  await expect(testConnection).toBeInViewport()
  await page.screenshot({
    path: testInfo.outputPath('openviking-system-mobile.png'),
    animations: 'disabled',
  })
  await showDetails.click()
  await expect(testOutput).toBeVisible()
  await testOutput.scrollIntoViewIfNeeded()
  await page.screenshot({
    path: testInfo.outputPath('openviking-system-mobile-details.png'),
    animations: 'disabled',
  })
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.getByRole('button', { name: '关闭配置' }).click()

  await page.getByRole('button', { name: `与${name}对话` }).click()
  const memory = page.getByRole('region', { name: 'Memory 栏' })
  const categories = memory.getByRole('group', { name: '记忆分类' })
  await expect(categories.getByRole('button', { name: /^项目/ })).toBeVisible()
  const searchBox = memory.getByRole('searchbox', { name: '搜索记忆' })
  await expect(searchBox).toHaveCount(0)
  expect(
    (await request.post(`${agentUrl}/memory/search`, { data: { query: '编辑器' } })).status(),
  ).toBe(400)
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
  await expect(dialog.getByRole('button', { name: '测试连接' })).toHaveCount(0)
  await expect(dialog.getByLabel('API Key', { exact: true })).toHaveCount(0)
  await expect(sync).toBeDisabled()
  await dialog.getByRole('button', { name: '保存配置' }).click()
  await expect(dialog).toBeHidden()
  await expect(memory.getByText('请在 Agent 设置中同步 OpenViking 记忆。')).toBeVisible()

  const results = memory.getByRole('region', { name: '搜索结果' })
  await searchBox.fill('编辑器')
  await expect(results).toBeHidden()
  await searchBox.press('Enter')
  const unsyncedHit = results.getByRole('button', { name: /^编辑器搜索经验/ })
  const unsyncedRow = results
    .getByRole('listitem')
    .filter({ has: page.getByRole('button', { name: /^编辑器搜索经验/ }) })
  const unsyncedActions = unsyncedRow.getByRole('group', { name: '记忆文件操作' })
  await expect(unsyncedRow).toContainText('未同步到图谱')
  await expect(unsyncedHit).toHaveAttribute('aria-expanded', 'false')
  await expect(unsyncedActions).toHaveCSS('opacity', '0')
  await unsyncedHit.hover()
  await expect(unsyncedActions).toHaveCSS('opacity', '1')
  await expect(unsyncedHit).toHaveAttribute('aria-expanded', 'false')
  await unsyncedHit.click()
  const unsyncedPreview = results.getByRole('region', { name: '编辑器搜索经验的内容' })
  await expect(unsyncedPreview).toContainText('尚未同步的远程完整正文。')
  await memory.getByRole('button', { name: '清除搜索' }).click()
  await expect(searchBox).toBeFocused()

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
  const shortcutTitle = records.getByRole('button', { name: 'shortcuts.md' })
  const shortcutRow = records
    .getByRole('listitem')
    .filter({ has: page.getByRole('button', { name: 'shortcuts.md' }) })
  const shortcutActions = shortcutRow.getByRole('group', { name: '记忆文件操作' })
  const editShortcut = shortcutActions.getByRole('button', { name: '编辑', exact: true })
  await expect(shortcutTitle).toHaveAttribute('aria-expanded', 'false')
  await expect(shortcutActions).toHaveCSS('opacity', '0')
  await shortcutTitle.hover()
  await expect(shortcutActions).toHaveCSS('opacity', '1')
  await expect(shortcutTitle).toHaveAttribute('aria-expanded', 'false')
  await records.screenshot({
    path: testInfo.outputPath('memory-file-title-desktop.png'),
    animations: 'disabled',
  })
  await records.getByRole('heading', { name: 'preferences' }).hover()
  await expect(shortcutActions).toHaveCSS('opacity', '0')
  await shortcutTitle.focus()
  await page.keyboard.press('Tab')
  await expect(editShortcut).toBeFocused()
  await expect(shortcutActions).toHaveCSS('opacity', '1')
  await shortcutTitle.click()
  await expect(records.getByText('保留编辑器快捷键。')).toBeVisible()
  await expect(categories.getByRole('button', { name: /^项目/ })).toHaveCount(0)
  await expect(memory.locator('canvas').first()).toBeVisible()
  await memory.screenshot({
    path: testInfo.outputPath('openviking-graph-desktop.png'),
    animations: 'disabled',
  })
  await shortcutTitle.click()

  const canvas = memory.locator('canvas').first()
  const shortcutNode = () =>
    canvas.evaluate((element: MemoryCanvas) => element.drawnLabels?.get('shortcuts.md'))
  await searchBox.fill('编辑器')
  await memory.getByRole('button', { name: '搜索', exact: true }).click()
  await expect(results.getByRole('listitem')).toHaveCount(3)
  await expect(results.getByRole('status')).toContainText('3 条 · 图谱命中 2 个节点')
  await expect(results).not.toContainText('目录外记录')
  await expect(results).not.toContainText('其他 Agent 的记录')
  const syncedHit = results.getByRole('button', { name: /^编辑器快捷键/ })
  await expect(
    results
      .getByRole('listitem')
      .filter({ has: page.getByRole('button', { name: /^编辑器快捷键/ }) }),
  ).not.toContainText('未同步到图谱')
  await expect.poll(async () => (await shortcutNode())?.color).toBe('#064caf')
  await syncedHit.click()
  await expect(results.getByRole('region', { name: '编辑器快捷键的内容' })).toContainText(
    '保留编辑器快捷键。',
  )
  await expect.poll(async () => (await shortcutNode())?.color).toBe('#ffffff')
  await expect
    .poll(() =>
      canvas.evaluate((element: MemoryCanvas) => {
        const node = element.drawnLabels?.get('shortcuts.md')
        return node
          ? Math.hypot(node.x - element.clientWidth / 2, node.y - element.clientHeight / 2)
          : Infinity
      }),
    )
    .toBeLessThan(5)
  await memory.screenshot({
    path: testInfo.outputPath('openviking-search-desktop.png'),
    animations: 'disabled',
  })
  const overviewHit = results.getByRole('button', { name: /^偏好概览/ })
  await overviewHit.click()
  await expect(results.getByRole('region', { name: '偏好概览的内容' })).toContainText(
    '目录的完整摘要。',
  )
  await expect(
    results
      .getByRole('listitem')
      .filter({ has: page.getByRole('button', { name: /^偏好概览/ }) })
      .getByRole('button', { name: '编辑' }),
  ).toHaveCount(0)
  await memory.getByRole('button', { name: '适应视图' }).click()
  await expect
    .poll(() =>
      canvas.evaluate(async (element: MemoryCanvas) => {
        const from = element.drawnLabels?.get('shortcuts.md')
        await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()))
        const node = element.drawnLabels?.get('shortcuts.md')
        return (
          !!from &&
          !!node &&
          node.x > 0 &&
          node.x < element.clientWidth &&
          node.y > 0 &&
          node.y < element.clientHeight &&
          Math.hypot(node.x - from.x, node.y - from.y) < 0.2
        )
      }),
    )
    .toBe(true)
  const shortcut = await shortcutNode()
  await canvas.hover({ position: shortcut! })
  await expect(canvas).toHaveClass(/clickable/)
  await canvas.click({ position: shortcut! })
  await expect(syncedHit).toHaveAttribute('aria-expanded', 'true')

  await page.setViewportSize({ width: 390, height: 844 })
  await page.getByRole('button', { name: 'Memory', exact: true }).click()
  await unsyncedHit.click()
  await expect(unsyncedPreview).toContainText('尚未同步的远程完整正文。')
  await memory.screenshot({
    path: testInfo.outputPath('openviking-search-mobile.png'),
    animations: 'disabled',
  })
  await page.setViewportSize({ width: 1440, height: 900 })
  await searchBox.fill('无关')
  await searchBox.press('Enter')
  await expect(results.getByRole('status')).toContainText('未找到')
  await searchBox.fill('检索失败')
  await searchBox.press('Enter')
  await expect(results.getByRole('alert')).toContainText('语义检索失败')
  await memory.getByRole('button', { name: '清除搜索' }).click()
  await expect(categories.getByRole('button', { name: 'preferences 2' })).toBeVisible()

  for (const uri of [
    `${basePath}/memories-other/secret.md`,
    `${basePath}/memories/%2e%2e/secret.md`,
    `${basePath}-other/memories/secret.md`,
  ]) {
    const rejected = await request.post(`${agentUrl}/memory/read`, { data: { uri } })
    expect(rejected.status()).toBe(400)
    expect((await rejected.json()).error).toContain('不在此 Agent 的记忆目录内')
  }
  const alias = await request.post('/api/agents', {
    data: {
      ...base,
      name: 'memory-alias',
      memory: { provider: 'openviking', base_path: `viking://~/peers/${name}/memories` },
    },
  })
  expect(alias.ok()).toBeTruthy()
  const aliasSearch = await request.post('/api/agents/memory-alias/memory/search', {
    data: { query: '编辑器' },
  })
  expect(aliasSearch.ok()).toBeTruthy()
  expect((await aliasSearch.json()).hits).toHaveLength(3)

  const invalid = await request.put(agentUrl, {
    data: { ...base, name, memory: { provider: 'openviking', base_path: `${basePath}/../other` } },
  })
  expect(invalid.status()).toBe(400)
  expect((await (await request.get(`${agentUrl}/memory`)).json()).entries).toHaveLength(3)

  const shortcutPath = 'preferences/editor/shortcuts.md'
  const draftResponse = await request.get(`${agentUrl}/memory/file`, {
    params: { path: shortcutPath },
  })
  expect(draftResponse.ok()).toBeTruthy()
  expect(draftResponse.headers()['cache-control']).toBe('no-store')
  const staleDraft = await draftResponse.json()
  expect(staleDraft.content).toBe('保留编辑器快捷键。')
  const editor = page.getByRole('dialog', { name: '编辑记忆' })
  const markdown = editor.getByRole('textbox', { name: 'Markdown 正文' })
  const codeLines = markdown.locator('.cm-line')
  const sourceMode = editor.getByRole('button', { name: '源码', exact: true })
  const previewMode = editor.getByRole('button', { name: '预览', exact: true })
  const renderedMarkdown = editor.getByRole('region', { name: 'Markdown 预览' })
  async function replaceMarkdown(content: string) {
    await markdown.press('ControlOrMeta+a')
    await markdown.press('Backspace')
    await page.keyboard.insertText(content)
    await expect(codeLines).toHaveText(content.split('\n'))
  }
  async function expectLineSelected(line: Locator, text: string) {
    await line.click({ clickCount: 3, position: { x: 32, y: 10 } })
    await expect
      .poll(() =>
        line.evaluate((element) => {
          const selection = element.ownerDocument.getSelection()
          if (!selection?.rangeCount) return null
          const range = selection.getRangeAt(0)
          return {
            text: selection.toString(),
            endsOnLine: element.contains(range.endContainer),
          }
        }),
      )
      .toEqual({ text, endsOnLine: true })
  }
  const submit = editor.getByRole('button', { name: '提交', exact: true })
  const deleteDialog = page.getByRole('dialog', { name: '删除记忆文件？' })
  await expect(shortcutTitle).toHaveAttribute('aria-expanded', 'false')
  await shortcutTitle.hover()
  await editShortcut.click()
  await expect(codeLines).toHaveText(['保留编辑器快捷键。'])
  await expectLineSelected(codeLines.first(), '保留编辑器快捷键。')
  await expect(sourceMode).toHaveAttribute('aria-pressed', 'true')
  await expect(submit).toBeDisabled()
  await replaceMarkdown('模拟未落盘')
  await submit.click()
  await expect(editor.getByRole('alert')).toContainText('仍返回提交前的正文')
  await expect(codeLines).toHaveText(['模拟未落盘'])
  const unchanged = await request.get(`${agentUrl}/memory/file`, { params: { path: shortcutPath } })
  expect((await unchanged.json()).content).toBe('保留编辑器快捷键。')
  const updatedMarkdown = [
    '# 新快捷键',
    '',
    '保留两套编辑器快捷键。 **已核对**',
    '',
    '- 用 `Ctrl+K` 打开搜索',
    '- [查看文档](https://example.test/guide)',
    '',
    '| 操作 | 快捷键 |',
    '| --- | --- |',
    '| 搜索 | Ctrl+K |',
  ].join('\n')
  await replaceMarkdown(updatedMarkdown)
  const lastMarkdownLine = updatedMarkdown.split('\n').at(-1)!
  await expectLineSelected(codeLines.last(), lastMarkdownLine)
  await replaceMarkdown(`${updatedMarkdown}\n`)
  await expectLineSelected(codeLines.nth(-2), lastMarkdownLine)
  await expectLineSelected(codeLines.first(), '# 新快捷键')
  await replaceMarkdown(updatedMarkdown)
  await expect(editor.getByRole('alert')).toHaveCount(0)
  await expect(markdown.locator('.memory-md-heading').first()).toHaveCSS(
    'color',
    'rgb(22, 79, 159)',
  )
  await expect(
    editor.locator('.cm-lineNumbers .cm-gutterElement').filter({ hasText: /^10$/ }),
  ).toBeVisible()
  await page.screenshot({
    path: testInfo.outputPath('openviking-memory-edit-desktop.png'),
    animations: 'disabled',
  })
  await previewMode.click()
  await expect(previewMode).toHaveAttribute('aria-pressed', 'true')
  await expect(markdown).toBeHidden()
  await expect(renderedMarkdown.getByRole('heading', { name: '新快捷键' })).toBeVisible()
  await expect(renderedMarkdown.locator('strong')).toHaveText('已核对')
  await expect(renderedMarkdown.getByRole('table')).toContainText('Ctrl+K')
  await page.screenshot({
    path: testInfo.outputPath('openviking-memory-preview-desktop.png'),
    animations: 'disabled',
  })
  await sourceMode.click()
  await expect(codeLines).toHaveText(updatedMarkdown.split('\n'))
  await submit.click()
  await expect(editor).toBeHidden()
  await expect(shortcutTitle).toHaveAttribute('aria-expanded', 'false')
  await shortcutTitle.click()
  await expect(records).toContainText('保留两套编辑器快捷键。')
  const updated = await request.get(`${agentUrl}/memory/file`, { params: { path: shortcutPath } })
  expect((await updated.json()).content).toBe(updatedMarkdown)
  const retry = await request.put(`${agentUrl}/memory/file`, {
    data: { ...staleDraft, content: updatedMarkdown },
  })
  expect(retry.ok()).toBeTruthy()
  expect((await retry.json()).content).toBe(updatedMarkdown)
  const snapshot = await (await request.get(`${agentUrl}/memory`)).json()
  expect(snapshot.entries).toContainEqual({
    path: shortcutPath,
    content: updatedMarkdown,
  })
  const staleWrite = await request.put(`${agentUrl}/memory/file`, {
    data: { ...staleDraft, content: '# 会覆盖别人的修改' },
  })
  expect(staleWrite.status()).toBe(400)
  expect((await staleWrite.json()).error).toContain('记忆文件已被更新')
  const delayedSave = '远程已写入，但回读延迟。'
  await shortcutTitle.hover()
  await editShortcut.click()
  await expect(codeLines).toHaveText(updatedMarkdown.split('\n'))
  await expect(sourceMode).toHaveAttribute('aria-pressed', 'true')
  await replaceMarkdown(delayedSave)
  await submit.click()
  await expect(editor).toBeHidden()
  await expect(memory.getByText('OpenViking 已保存，预览暂显示刚提交的内容。')).toBeVisible()
  await expect(records).toContainText(delayedSave)
  await expect
    .poll(async () => {
      const { entries } = await (await request.get(`${agentUrl}/memory`)).json()
      return entries.find(({ path }: { path: string }) => path === shortcutPath)?.content
    })
    .toBe(delayedSave)
  for (const path of ['preferences/.overview.md', 'folder.md', '../other.md']) {
    expect((await request.delete(`${agentUrl}/memory/file`, { data: { path } })).status()).toBe(400)
  }

  await searchBox.fill('编辑器')
  await searchBox.press('Enter')
  const mobileInput = await page.context().newCDPSession(page)
  await mobileInput.send('Emulation.setTouchEmulationEnabled', { enabled: true, maxTouchPoints: 1 })
  await page.setViewportSize({ width: 390, height: 844 })
  await page.getByRole('button', { name: 'Memory', exact: true }).click()
  await expect(unsyncedHit).toHaveAttribute('aria-expanded', 'false')
  await expect(unsyncedActions).toHaveCSS('opacity', '1')
  await memory.screenshot({
    path: testInfo.outputPath('memory-file-title-mobile.png'),
    animations: 'disabled',
  })
  await unsyncedActions.getByRole('button', { name: '编辑', exact: true }).click()
  await expect(codeLines).toHaveText(['尚未同步的远程完整正文。'])
  await expect(sourceMode).toHaveAttribute('aria-pressed', 'true')
  await replaceMarkdown('> 更新未同步的远程正文。\n\n- **适用范围** 当前 Agent\n- 关键词 `编辑器`')
  await page.screenshot({
    path: testInfo.outputPath('openviking-memory-edit-mobile.png'),
    animations: 'disabled',
  })
  await previewMode.click()
  await expect(renderedMarkdown.locator('blockquote')).toHaveText('更新未同步的远程正文。')
  await page.screenshot({
    path: testInfo.outputPath('openviking-memory-preview-mobile.png'),
    animations: 'disabled',
  })
  await submit.click()
  await expect(editor).toBeHidden()
  await expect(results).toContainText('更新未同步的远程正文。')
  await expect(memory.getByText('正文已保存，搜索索引刷新状态待确认。')).toBeVisible()
  expect((await (await request.get(`${agentUrl}/memory`)).json()).entries).toHaveLength(3)
  const updatedResult = results.getByRole('button', { name: 'context-search.md', exact: true })
  await expect(updatedResult).toHaveAttribute('aria-expanded', 'false')
  const deleteResult = results
    .getByRole('listitem')
    .filter({ has: page.getByRole('button', { name: 'context-search.md', exact: true }) })
    .getByRole('button', { name: '删除', exact: true })
  await deleteResult.click()
  await deleteDialog.getByRole('button', { name: '取消', exact: true }).click()
  await expect(updatedResult).toBeVisible()
  await deleteResult.click()
  await deleteDialog.getByRole('button', { name: '确认删除' }).click()
  await expect(deleteDialog).toBeHidden()
  await expect(results.getByRole('listitem')).toHaveCount(2)
  await expect(memory.getByText('记忆文件已删除。')).toBeVisible()
  expect(
    (
      await request.post(`${agentUrl}/memory/read`, {
        data: { path: 'experiences/context-search.md' },
      })
    ).status(),
  ).toBe(400)
  await page.setViewportSize({ width: 1440, height: 900 })
  await mobileInput.send('Emulation.setTouchEmulationEnabled', { enabled: false })
  await mobileInput.detach()
  await memory.getByRole('button', { name: '清除搜索' }).click()
  await shortcutTitle.click()
  await expect(shortcutTitle).toHaveAttribute('aria-expanded', 'false')
  await shortcutTitle.hover()
  await shortcutActions.getByRole('button', { name: '删除', exact: true }).click()
  await deleteDialog.getByRole('button', { name: '确认删除' }).click()
  await expect(deleteDialog).toBeHidden()
  await expect(records.getByRole('button', { name: 'shortcuts.md' })).toHaveCount(0)
  expect((await (await request.get(`${agentUrl}/memory`)).json()).entries).toHaveLength(2)

  await page.reload()
  await page.getByRole('button', { name: `与${name}对话` }).click()
  await expect(categories.getByRole('button', { name: 'preferences 1' })).toBeVisible()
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
  await expect(searchBox).toHaveCount(0)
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
  await captureGraphLabels(page)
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
