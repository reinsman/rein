import { randomUUID } from 'node:crypto'
import { readFile, rm, stat, unlink, writeFile } from 'node:fs/promises'
import { dirname, join } from 'node:path'
import { expect, test, type Locator } from '@playwright/test'

async function expectTwoColumns(region: Locator) {
  await expect
    .poll(() =>
      region.getByRole('listitem').evaluateAll((cards) => {
        const [first, second] = cards.map((card) => card.getBoundingClientRect())
        return !!first && !!second && Math.abs(first.y - second.y) < 1 && first.right < second.x
      }),
    )
    .toBe(true)
}

async function expectPreviewWidth(preview: Locator, inset: number) {
  const article = preview.locator('article')
  await expect(article).toHaveCSS('padding-inline-start', `${inset}px`)
  await expect(article).toHaveCSS('padding-inline-end', `${inset}px`)
  await expect
    .poll(() =>
      article.evaluate((element) =>
        Math.abs(element.getBoundingClientRect().width - element.parentElement!.clientWidth),
      ),
    )
    .toBeLessThan(1)
}

async function bubbleCenter(bubble: Locator) {
  return bubble.evaluate((button) => {
    const rect = button.getBoundingClientRect()
    const x = rect.x + rect.width / 2
    const y = rect.y + rect.height / 2
    const topmost = document.elementFromPoint(x, y)
    return button.contains(topmost) && Number(getComputedStyle(button).opacity) > 0.55
      ? { x, y }
      : undefined
  })
}

test('Memory panel syncs OpenViking memory, persists it, and returns to local activity', async ({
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

  await page.goto('/')
  await page.getByRole('button', { name: '个人菜单' }).click()
  await page.getByRole('menuitem', { name: '设置', exact: true }).click()
  const system = page.getByRole('navigation', { name: '配置分类' })
  await system.getByRole('button', { name: '记忆', exact: true }).click()
  const connection = page.getByRole('region', { name: '记忆', exact: true })
  const providerSettings = connection.getByRole('region', { name: 'OpenViking', exact: true })
  const urlInput = providerSettings.getByRole('textbox', { name: 'API URL' })
  const keyInput = providerSettings.getByLabel('API Key', { exact: true })
  const thresholdInput = providerSettings.getByRole('spinbutton', { name: '相关性阈值' })
  const saveConnection = providerSettings.getByRole('button', { name: '保存配置', exact: true })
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
  await expect(thresholdInput).toHaveValue('0.60')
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
  await saveConnection.click()
  await expect(keyInput).toHaveValue('')
  await expect(keyInput).toHaveAttribute('placeholder', '••••1234')
  const configFile = join(runtime, 'memory.json')
  expect(JSON.parse(await readFile(configFile, 'utf8'))).toEqual({
    url: apiUrl,
    api_key: apiKey,
    score_threshold: 0.6,
  })
  expect((await stat(configFile)).mode & 0o777).toBe(0o600)
  expect(await (await request.get('/api/openviking/settings')).json()).toEqual({
    url: apiUrl,
    api_key_hint: '••••1234',
    score_threshold: 0.6,
  })
  await thresholdInput.fill('1.1')
  await expect(saveConnection).toBeDisabled()
  await expect(thresholdInput).toHaveAttribute('aria-invalid', 'true')
  await providerSettings.getByRole('button', { name: '放弃修改', exact: true }).click()
  await expect(thresholdInput).toHaveValue('0.60')
  expect(
    (
      await request.put('/api/openviking/settings', {
        data: { url: apiUrl, score_threshold: -0.1 },
      })
    ).status(),
  ).toBe(400)
  await thresholdInput.fill('0.40')
  await saveConnection.click()
  await expect(providerSettings.getByRole('button', { name: '放弃修改', exact: true })).toHaveCount(
    0,
  )
  expect(JSON.parse(await readFile(configFile, 'utf8'))).toMatchObject({
    api_key: apiKey,
    score_threshold: 0.4,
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
  const bubbles = memory.getByRole('region', { name: '记忆碎片' })
  const sync = bubbles.getByRole('button', { name: '同步记忆', exact: true })
  await expect(memory.getByRole('button', { name: '刷新记忆' })).toHaveCount(0)
  await memory.getByRole('tab', { name: '活动', exact: true }).click()
  await expect(memory.getByRole('button', { name: '刷新活动' })).toHaveCount(0)
  await memory.getByRole('tab', { name: '记忆', exact: true }).click()
  const categories = memory.getByRole('group', { name: '记忆分类' })
  await expect(categories.getByRole('button', { name: /^项目/ })).toBeVisible()
  const graph = memory.getByRole('img', { name: `${name} 的记忆图谱` })
  await expect(graph.locator('canvas')).toBeVisible()
  await expect(memory.getByRole('button', { name: '适应视图' })).toBeVisible()
  await expect(memory.getByRole('region', { name: '记忆碎片' })).toHaveCount(0)
  const searchBox = memory.getByRole('searchbox', { name: '搜索记忆' })
  await expect(searchBox).toHaveCount(0)
  expect(
    (await request.post(`${agentUrl}/memory/search`, { data: { query: '编辑器' } })).status(),
  ).toBe(400)
  const settings = page.getByRole('button', { name: `${name}设置` })
  const dialog = page.getByRole('dialog', { name: `Agent 设置 · ${name}` })
  const source = dialog.getByRole('combobox', { name: '接入记忆' })
  const recallHelp = dialog.getByText('rein-platform 技能会按需搜索', { exact: false })
  const skillTab = dialog.getByRole('button', { name: 'SKILL 配置', exact: true })
  const platformSkill = dialog.getByRole('switch', { name: '启用技能 rein-platform', exact: true })
  const settingsSync = dialog.getByRole('button', { name: '同步记忆', exact: true })
  async function openMemorySettings() {
    await settings.click()
    await dialog.getByRole('button', { name: '记忆', exact: true }).click()
  }

  await openMemorySettings()
  await expect(source).toHaveText('关闭记忆')
  await expect(recallHelp).toHaveCount(0)
  await skillTab.click()
  await expect(platformSkill).toHaveAttribute('aria-checked', 'true')
  await expect(platformSkill).toBeEnabled()
  await dialog.getByRole('button', { name: '记忆', exact: true }).click()
  await source.click()
  const options = page.getByRole('listbox')
  await expect(options.getByRole('option', { name: '关闭记忆' }).locator('svg')).toBeVisible()
  const openViking = options.getByRole('option', { name: 'OpenViking 托管' })
  await expect(openViking.locator('svg')).toBeVisible()
  await openViking.click()
  await expect(recallHelp).toBeVisible()
  await expect(dialog.getByRole('switch', { name: '新对话注入记忆' })).toHaveCount(0)
  await expect(dialog.getByRole('textbox', { name: 'OV 基础路径' })).toHaveValue(basePath)
  await expect(dialog.getByRole('button', { name: '测试连接' })).toHaveCount(0)
  await expect(dialog.getByLabel('API Key', { exact: true })).toHaveCount(0)
  await expect(settingsSync).toHaveCount(0)
  await dialog.getByRole('button', { name: '保存配置' }).click()
  await expect(dialog).toBeHidden()
  await expect(sync).toBeEnabled()
  const syncHint = page.getByRole('tooltip').filter({ hasText: '同步记忆' })
  await sync.hover()
  await expect(syncHint).toContainText('尚未同步')
  await page.mouse.move(0, 0)
  await expect(syncHint).toBeHidden()

  const results = memory.getByRole('region', { name: '搜索结果' })
  const editor = page.getByRole('dialog', { name: '编辑记忆' })
  const previewMode = editor.getByRole('button', { name: '预览', exact: true })
  const renderedMarkdown = editor.getByRole('region', { name: 'Markdown 预览' })
  const closeEditor = async () => {
    await editor.getByRole('button', { name: '取消', exact: true }).click()
    await page.mouse.move(0, 0)
  }
  await expect(graph).toHaveCount(0)
  await searchBox.fill('编辑器')
  await expect(results).toBeHidden()
  await searchBox.press('Enter')
  const unsyncedHit = results.getByRole('button', { name: 'context-search.md', exact: true })
  const unsyncedRow = results
    .getByRole('listitem')
    .filter({ has: page.getByRole('button', { name: 'context-search.md', exact: true }) })
  const unsyncedActions = unsyncedRow.getByRole('group', { name: '记忆文件操作' })
  await expect(unsyncedRow).toContainText('未同步')
  await expect(unsyncedRow.getByText('相关性 0.42', { exact: true })).toBeVisible()
  await page.mouse.move(0, 0)
  await expect(unsyncedActions).toHaveCSS('opacity', '0')
  await unsyncedHit.hover()
  await expect(unsyncedActions).toHaveCSS('opacity', '1')
  await unsyncedHit.click()
  const selectUnsynced = unsyncedRow.getByRole('button', { name: '选择记忆 context-search.md' })
  await expect(previewMode).toHaveAttribute('aria-pressed', 'true')
  await expect(renderedMarkdown).toContainText('尚未同步的远程完整正文。')
  await closeEditor()
  await expect(selectUnsynced).toHaveAttribute('aria-pressed', 'false')
  await memory.getByRole('button', { name: '清除搜索' }).click()
  await expect(searchBox).toBeFocused()

  const syncFailureUrl = '**/memory/sync'
  await page.route(syncFailureUrl, (route) =>
    route.fulfill({ status: 502, json: { error: 'OpenViking 暂不可用' } }),
  )
  await sync.click()
  await expect(memory.getByRole('alert')).toContainText('OpenViking 暂不可用')
  await page.unroute(syncFailureUrl)
  await sync.click()
  await expect(sync).toBeEnabled()
  await expect(memory.getByRole('alert')).toHaveCount(0)
  const { memory: disk } = JSON.parse(
    await readFile(join(dirname(base.directory), 'agents', `${name}.json`), 'utf8'),
  )
  expect(disk).toEqual({
    provider: 'openviking',
    base_path: basePath,
    last_synced_at: expect.any(Number),
  })
  await page.mouse.move(0, 0)
  await searchBox.focus()
  await page.keyboard.press('Tab')
  await expect(sync).toBeFocused()
  await expect(syncHint).toContainText('最近同步')
  await expect(syncHint.locator('time')).toHaveAttribute(
    'datetime',
    new Date(disk.last_synced_at).toISOString(),
  )
  await memory.screenshot({ path: testInfo.outputPath('memory-sync-tooltip-desktop.png') })
  await openMemorySettings()
  await skillTab.click()
  await expect(platformSkill).toHaveAttribute('aria-checked', 'true')
  await expect(platformSkill).toBeEnabled()
  await dialog.getByRole('button', { name: '记忆', exact: true }).click()
  await expect(recallHelp).toBeVisible()
  await expect(settingsSync).toHaveCount(0)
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
  await categories.getByRole('button', { name: '偏好 2' }).click()
  const records = memory.getByRole('region', { name: '偏好节点' })
  const shortcutTitle = records.locator('button[title="preferences/editor/shortcuts.md"]')
  const shortcutRow = records.getByRole('listitem').filter({
    has: page.locator('button[title="preferences/editor/shortcuts.md"]'),
  })
  const shortcutActions = shortcutRow.getByRole('group', { name: '记忆文件操作' })
  const editShortcut = shortcutActions.getByRole('button', { name: '编辑', exact: true })
  await page.mouse.move(0, 0)
  await expect(shortcutActions).toHaveCSS('opacity', '0')
  await shortcutTitle.hover()
  await expect(shortcutActions).toHaveCSS('opacity', '1')
  await records.screenshot({
    path: testInfo.outputPath('memory-file-title-desktop.png'),
    animations: 'disabled',
  })
  await records.getByRole('heading', { name: '偏好' }).hover()
  await expect(shortcutActions).toHaveCSS('opacity', '0')
  await shortcutTitle.focus()
  await page.keyboard.press('Tab')
  await expect(editShortcut).toBeFocused()
  await expect(shortcutActions).toHaveCSS('opacity', '1')
  await expectTwoColumns(records)
  await shortcutTitle.click()
  await expect(previewMode).toHaveAttribute('aria-pressed', 'true')
  await expect(renderedMarkdown).toContainText('保留编辑器快捷键。')
  await closeEditor()
  await expect(shortcutRow.getByRole('button', { name: '选择记忆 shortcuts.md' })).toHaveAttribute(
    'aria-pressed',
    'false',
  )
  await expect(categories.getByRole('button', { name: /^项目/ })).toHaveCount(0)
  await expect(bubbles).toBeVisible()
  const motionField = bubbles.locator('.memory-bubble-field')
  const shortcutBubble = motionField.getByRole('button', {
    name: '偏好：保留编辑器快捷键。',
    exact: true,
  })
  await expect.poll(() => bubbleCenter(shortcutBubble)).toBeDefined()
  await memory.screenshot({ path: testInfo.outputPath('openviking-bubbles-desktop.png') })

  await searchBox.fill('编辑器')
  await memory.getByRole('button', { name: '搜索', exact: true }).click()
  await expect(results.getByRole('listitem')).toHaveCount(2)
  await expect(results.getByRole('status')).toContainText('2 条')
  await expectTwoColumns(results)
  await expect(results).not.toContainText('目录外记录')
  await expect(results).not.toContainText('其他 Agent 的记录')
  const syncedHit = results.getByRole('button', { name: 'shortcuts.md', exact: true })
  const syncedRow = results
    .getByRole('listitem')
    .filter({ has: page.getByRole('button', { name: 'shortcuts.md', exact: true }) })
  await expect(syncedRow).not.toContainText('未同步')
  await expect(syncedRow.getByText('相关性 0.87', { exact: true })).toBeVisible()
  await syncedHit.click()
  const selectSynced = results.getByRole('button', { name: '选择记忆 shortcuts.md' })
  await expect(previewMode).toHaveAttribute('aria-pressed', 'true')
  await expect(renderedMarkdown).toContainText('保留编辑器快捷键。')
  await closeEditor()
  await expect(selectSynced).toHaveAttribute('aria-pressed', 'false')
  const syncedBubble = motionField.getByRole('button', {
    name: '偏好：保留编辑器快捷键。',
    exact: true,
  })
  await expect.poll(() => bubbleCenter(syncedBubble)).toBeDefined()
  const point = (await bubbleCenter(syncedBubble))!
  await page.mouse.move(point.x, point.y)
  await expect(syncedBubble).toHaveAttribute('data-hovered', '')
  await expect
    .poll(() =>
      syncedBubble.evaluate(
        (button) =>
          getComputedStyle(button).borderTopColor ===
          getComputedStyle(button.firstElementChild!).backgroundColor,
      ),
    )
    .toBe(true)
  const bubbleField = (await motionField.boundingBox())!
  const bubbleArea = (await bubbles.boundingBox())!
  const syncButton = (await sync.boundingBox())!
  const hoverSummary = (await bubbles.locator('.memory-bubble-inspection').boundingBox())!
  expect(syncButton.y + syncButton.height).toBeLessThanOrEqual(bubbleField.y)
  expect(bubbleArea.x + bubbleArea.width - syncButton.x - syncButton.width).toBeCloseTo(10, 0)
  expect(hoverSummary.y).toBeGreaterThanOrEqual(bubbleField.y + bubbleField.height - 1)
  expect(bubbleArea.y + bubbleArea.height - hoverSummary.y - hoverSummary.height).toBeCloseTo(10, 0)
  await memory.screenshot({ path: testInfo.outputPath('openviking-search-desktop.png') })
  await page.mouse.click(point.x, point.y)
  await expect(editor).toBeHidden()
  await expect(selectSynced).toHaveAttribute('aria-pressed', 'true')
  const selectionSummary = bubbles.getByRole('region', { name: '碎片摘要' })
  await expect(selectionSummary).toContainText('保留编辑器快捷键。')
  await expect(selectionSummary).toContainText('shortcuts.md')
  await expect(selectionSummary).toContainText('相关性 0.87')
  await expect(results).not.toContainText('偏好概览')
  await expect(results).not.toContainText('folder.md')
  await expect(results).not.toContainText('data.json')
  await motionField.click({ position: { x: 24, y: 4 }, timeout: 3000 })
  await expect(selectSynced).toHaveAttribute('aria-pressed', 'false')
  await expect(selectionSummary).toBeHidden()

  await page.setViewportSize({ width: 390, height: 844 })
  await page.getByRole('button', { name: 'Memory', exact: true }).click()
  await expect(sync).toBeInViewport()
  await expectTwoColumns(results)
  await expect(unsyncedRow.getByText('相关性 0.42', { exact: true })).toBeVisible()
  await selectUnsynced.press('Enter')
  await expect(selectUnsynced).toHaveAttribute('aria-pressed', 'true')
  const unsyncedBubble = motionField.getByRole('button', {
    name: '经验：尚未同步的远程完整正文。',
    exact: true,
  })
  await expect(unsyncedBubble).toHaveAttribute('aria-pressed', 'true')
  await page.mouse.move(0, 0)
  await expect.poll(() => bubbleCenter(syncedBubble)).toBeDefined()
  await memory.screenshot({ path: testInfo.outputPath('openviking-search-mobile.png') })
  await page.setViewportSize({ width: 1440, height: 900 })
  await searchBox.fill('无关')
  await searchBox.press('Enter')
  await expect(results.getByRole('status')).toContainText('未找到')
  await searchBox.fill('检索失败')
  await searchBox.press('Enter')
  await expect(results.getByRole('alert')).toContainText('语义检索失败')
  await memory.getByRole('button', { name: '清除搜索' }).click()
  await expect(categories.getByRole('button', { name: '偏好 2' })).toBeVisible()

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
  expect((await aliasSearch.json()).hits).toHaveLength(2)
  const stricter = await request.put('/api/openviking/settings', {
    data: { url: apiUrl, score_threshold: 0.6 },
  })
  expect(stricter.ok()).toBeTruthy()
  const strictSearch = await request.post('/api/agents/memory-alias/memory/search', {
    data: { query: '编辑器' },
  })
  expect(strictSearch.ok()).toBeTruthy()
  expect((await strictSearch.json()).hits.map((hit: { score: number }) => hit.score)).toEqual([
    0.87,
  ])
  expect(
    (
      await request.put('/api/openviking/settings', { data: { url: apiUrl, score_threshold: 0.4 } })
    ).ok(),
  ).toBeTruthy()

  const invalid = await request.put(agentUrl, {
    data: { ...base, name, memory: { provider: 'openviking', base_path: `${basePath}/../other` } },
  })
  expect(invalid.status()).toBe(400)
  expect((await (await request.get(`${agentUrl}/memory`)).json()).entries).toHaveLength(2)

  const shortcutPath = 'preferences/editor/shortcuts.md'
  const draftResponse = await request.get(`${agentUrl}/memory/file`, {
    params: { path: shortcutPath },
  })
  expect(draftResponse.ok()).toBeTruthy()
  expect(draftResponse.headers()['cache-control']).toBe('no-store')
  const staleDraft = await draftResponse.json()
  expect(staleDraft.content).toBe('保留编辑器快捷键。')
  const markdown = editor.getByRole('textbox', { name: 'Markdown 正文' })
  const codeLines = markdown.locator('.cm-line')
  const sourceMode = editor.getByRole('button', { name: '源码', exact: true })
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
  await shortcutTitle.hover()
  await editShortcut.click()
  await expect(previewMode).toHaveAttribute('aria-pressed', 'true')
  await sourceMode.click()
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
  await expect(markdown.locator('.markdown-token-heading').first()).toHaveCSS(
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
  await expectPreviewWidth(renderedMarkdown, 20)
  await page.screenshot({
    path: testInfo.outputPath('openviking-memory-preview-desktop.png'),
    animations: 'disabled',
  })
  await sourceMode.click()
  await expect(codeLines).toHaveText(updatedMarkdown.split('\n'))
  await submit.click()
  await expect(editor).toBeHidden()
  await expect(records).toContainText('保留两套编辑器快捷键。')
  await expect(shortcutTitle).toHaveText('shortcuts.md')
  const excerpt = shortcutRow.locator('.memory-card-excerpt')
  await expect(excerpt).toHaveCSS('height', '16px')
  await expect(excerpt).toHaveCSS('text-overflow', 'ellipsis')
  expect(await excerpt.evaluate((element) => element.scrollWidth > element.clientWidth)).toBe(true)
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
  await expect(previewMode).toHaveAttribute('aria-pressed', 'true')
  await sourceMode.click()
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
  await expect(unsyncedActions).toHaveCSS('opacity', '1')
  const categoryLabel = unsyncedRow.locator('.memory-category > :last-child')
  expect(await categoryLabel.evaluate((label) => label.scrollWidth <= label.clientWidth)).toBe(true)
  await memory.screenshot({
    path: testInfo.outputPath('memory-file-title-mobile.png'),
    animations: 'disabled',
  })
  await unsyncedActions.getByRole('button', { name: '编辑', exact: true }).click()
  await expect(previewMode).toHaveAttribute('aria-pressed', 'true')
  await sourceMode.click()
  await expect(codeLines).toHaveText(['尚未同步的远程完整正文。'])
  await expect(sourceMode).toHaveAttribute('aria-pressed', 'true')
  await replaceMarkdown('> 更新未同步的远程正文。\n\n- **适用范围** 当前 Agent\n- 关键词 `编辑器`')
  await page.screenshot({
    path: testInfo.outputPath('openviking-memory-edit-mobile.png'),
    animations: 'disabled',
  })
  await previewMode.click()
  await expect(renderedMarkdown.locator('blockquote')).toHaveText('更新未同步的远程正文。')
  await expectPreviewWidth(renderedMarkdown, 16)
  await page.screenshot({
    path: testInfo.outputPath('openviking-memory-preview-mobile.png'),
    animations: 'disabled',
  })
  await submit.click()
  await expect(editor).toBeHidden()
  await expect(results).toContainText('更新未同步的远程正文。')
  await expect(memory.getByText('正文已保存，搜索索引刷新状态待确认。')).toBeVisible()
  expect((await (await request.get(`${agentUrl}/memory`)).json()).entries).toHaveLength(2)
  const updatedResult = results.getByRole('button', { name: 'context-search.md', exact: true })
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
  await expect(results.getByRole('listitem')).toHaveCount(1)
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
  await shortcutTitle.hover()
  await shortcutActions.getByRole('button', { name: '删除', exact: true }).click()
  await deleteDialog.getByRole('button', { name: '确认删除' }).click()
  await expect(deleteDialog).toBeHidden()
  await expect(records.getByRole('button', { name: 'shortcuts.md' })).toHaveCount(0)
  expect((await (await request.get(`${agentUrl}/memory`)).json()).entries).toHaveLength(1)

  await page.reload()
  await page.getByRole('button', { name: `与${name}对话` }).click()
  await expect(categories.getByRole('button', { name: '偏好 1' })).toBeVisible()
  await openMemorySettings()
  await page.setViewportSize({ width: 390, height: 844 })
  await expect(recallHelp).toBeVisible()
  await expect(settingsSync).toHaveCount(0)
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
  await expect(categories.getByRole('button', { name: /^偏好/ })).toHaveCount(0)
  await expect(searchBox).toHaveCount(0)
  await expect(graph.locator('canvas')).toBeVisible()
  await expect(bubbles).toHaveCount(0)
  const skillsAfterDisable = await (await request.get(`${agentUrl}/skills`)).json()
  expect(skillsAfterDisable.entries).toContainEqual(
    expect.objectContaining({ name: 'rein-platform', enabled: true }),
  )
})

test('Pi and Codex search on demand and append completed turns to one OV session', async ({
  request,
}) => {
  const { agents } = await (await request.get('/api/agents')).json()
  const runtime = dirname(agents.find((agent: { name: string }) => agent.name === 'pi').directory)
  const savedConnection = await (await request.get('/api/openviking/settings')).json()
  const endpoint = JSON.parse(
    await readFile(
      join(runtime, savedConnection.url ? 'memory.json' : 'ov-connection.json'),
      'utf8',
    ),
  )
  const credentials = savedConnection.url ? { url: savedConnection.url } : endpoint
  expect(
    (
      await request.put('/api/openviking/settings', {
        data: { ...credentials, score_threshold: 0.8 },
      })
    ).ok(),
  ).toBeTruthy()

  for (const provider of ['pi', 'codex']) {
    const { skills: _skills, ...base } = agents.find(
      (agent: { name: string }) => agent.name === provider,
    )
    const name = `memory-chat-${provider}`
    const memory = { provider: 'openviking', base_path: 'viking://~/peers/memory-agent/memories' }
    const agent = { ...base, name, memory }
    expect((await request.post('/api/agents', { data: agent })).ok()).toBeTruthy()
    expect(
      (await request.post(`/api/agents/${name}/availability`, { data: { enabled: true } })).ok(),
    ).toBeTruthy()
    const configPath = join(runtime, 'agents', `${name}.json`)
    const persisted = JSON.parse(await readFile(configPath, 'utf8'))
    persisted.memory.inject_on_new_chat = true
    await writeFile(configPath, JSON.stringify(persisted))
    const skills = await (await request.get(`/api/agents/${name}/skills`)).json()
    expect(skills.entries).toContainEqual(
      expect.objectContaining({ name: 'rein-platform', enabled: true }),
    )

    async function send(prompt: string, session_id?: string) {
      const response = await request.post('/api/runs', {
        data: { agent_id: name, prompt, session_id, request_id: randomUUID() },
      })
      expect(response.ok()).toBeTruthy()
      const { run } = await response.json()
      const runUrl = `/api/runs/${run.run_id}`
      await expect
        .poll(async () => {
          const record = await (await request.get(runUrl)).json()
          expect(record.prompt).toBe(prompt)
          return record.run.state
        })
        .toBe('completed')
      const record = await (await request.get(runUrl)).json()
      const lines = (await readFile(join(runtime, 'agent-trace.jsonl'), 'utf8')).trim().split('\n')
      const turns = lines
        .map((line) => JSON.parse(line).request)
        .filter((entry) => entry?.type === 'prompt' || entry?.method === 'turn/start')
      const native = turns.at(-1)
      expect(native.message ?? native.params.input[0].text).toBe(prompt)
      const answer = record.events.find(
        (entry: { event: { complete?: boolean; text?: string } }) =>
          entry.event?.complete && entry.event?.text,
      )?.event.text
      return { sessionId: run.session_id, runId: run.run_id, answer }
    }

    async function recordingFor(turnId: string) {
      const response = await request.get(`${endpoint.url}/api/v1/sessions`, {
        headers: { 'x-api-key': endpoint.api_key },
      })
      expect(response.ok()).toBeTruthy()
      const { result } = await response.json()
      return result.find((session: { messages: Array<{ turn_id: string }> }) =>
        session.messages.some((message) => message.turn_id === turnId),
      )
    }

    const first = await send('代码审查输出偏好')
    expect(first.answer).toBe('Hello 1')
    await expect
      .poll(() => recordingFor(first.runId))
      .toMatchObject({
        auto_commit_policy: {
          idle_timeout_seconds: 1800,
          pending_token_threshold: 0,
          message_count_threshold: 0,
        },
        memory_policy: { self: { enabled: false }, peer: { enabled: true } },
        messages: [
          { role: 'user', content: '代码审查输出偏好', turn_id: first.runId },
          { role: 'assistant', content: 'Hello 1', turn_id: first.runId, peer_id: 'memory-agent' },
        ],
      })
    const failed = await send('模拟记忆上传失败', first.sessionId)
    expect(failed.answer).toBe('Hello 2')
    const recalled = await send('按我的习惯审查代码', first.sessionId)
    expect(JSON.parse(recalled.answer)).toEqual({
      hits: [{ path: 'preferences/chat.md', text: '代码审查按影响从高到低排列。', score: 0.94 }],
      partial: false,
    })
    await expect
      .poll(() => recordingFor(first.runId))
      .toMatchObject({
        attempts: ['代码审查输出偏好', '模拟记忆上传失败', '按我的习惯审查代码'],
        messages: [
          { role: 'user', content: '代码审查输出偏好', turn_id: first.runId },
          { role: 'assistant', content: 'Hello 1', turn_id: first.runId },
          { role: 'user', content: '按我的习惯审查代码', turn_id: recalled.runId },
          { role: 'assistant', content: recalled.answer, turn_id: recalled.runId },
        ],
      })
  }
  expect(
    (
      await request.put('/api/openviking/settings', {
        data: { ...credentials, score_threshold: 0.6 },
      })
    ).ok(),
  ).toBeTruthy()
})

test('Agent history confirms deletion and only removes remote sessions when checked', async ({
  page,
  request,
}) => {
  const { agents } = await (await request.get('/api/agents')).json()
  const { skills: _skills, ...base } = agents.find((agent: { name: string }) => agent.name === 'pi')
  const runtime = dirname(base.directory)
  const configured = (await (await request.get('/api/openviking/settings')).json()).url
  const connection = JSON.parse(
    await readFile(join(runtime, configured ? 'memory.json' : 'ov-connection.json'), 'utf8'),
  )
  if (!configured) {
    expect((await request.put('/api/openviking/settings', { data: connection })).ok()).toBeTruthy()
  }
  const name = 'memory-history'
  const agentUrl = `/api/agents/${name}`
  expect(
    (
      await request.post('/api/agents', {
        data: {
          ...base,
          name,
          memory: {
            provider: 'openviking',
            base_path: 'viking://user/default/peers/memory-history',
          },
        },
      })
    ).ok(),
  ).toBeTruthy()
  expect(
    (await request.post(`${agentUrl}/availability`, { data: { enabled: true } })).ok(),
  ).toBeTruthy()

  async function createSession(prompt: string) {
    const response = await request.post('/api/runs', {
      data: { agent_id: name, prompt, request_id: randomUUID() },
    })
    expect(response.ok(), response.ok() ? undefined : await response.text()).toBeTruthy()
    const { run } = await response.json()
    await expect
      .poll(async () => (await (await request.get(`/api/runs/${run.run_id}`)).json()).run.state)
      .toBe('completed')
    return run
  }
  async function remoteHas(runId: string) {
    const { result } = await (
      await request.get(`${connection.url}/api/v1/sessions`, {
        headers: { 'x-api-key': connection.api_key },
      })
    ).json()
    return result.some((session: { messages: { turn_id: string }[] }) =>
      session.messages.some((message) => message.turn_id === runId),
    )
  }
  const localOnly = await createSession('仅删除本地')
  const both = await createSession('同时删除远程')
  const remoteFailure = await createSession('远程删除失败')
  const current = await createSession('正在查看的会话')
  for (const run of [localOnly, both, remoteFailure, current])
    await expect.poll(() => remoteHas(run.run_id)).toBe(true)

  await page.goto('/')
  await page.getByRole('button', { name: `与${name}对话`, exact: true }).click()
  await expect(page.getByRole('log')).toContainText('正在查看的会话')
  const historyButton = page.getByRole('button', { name: '会话历史', exact: true })
  await historyButton.click()
  const history = page.getByRole('region', { name: '会话历史', exact: true })
  await expect(history.getByRole('button', { name: /^正在查看的会话/ })).toHaveAttribute(
    'aria-current',
    'true',
  )
  await expect(history.getByRole('button', { name: '删除会话 正在查看的会话' })).toHaveCount(0)
  const currentDeletion = await request.delete(`${agentUrl}/sessions/${current.session_id}`, {
    data: { current_session_id: current.session_id, delete_remote: true },
  })
  expect(currentDeletion.ok()).toBeFalsy()
  const pastRow = history.getByRole('button', { name: /^仅删除本地/ })
  const pastTime = pastRow.locator('time')
  const pastAction = history.getByRole('button', { name: '删除会话 仅删除本地', exact: true })
  const actionBar = pastAction.locator('..')
  const right = (locator: Locator) => locator.evaluate((node) => node.getBoundingClientRect().right)
  await expect(actionBar).toHaveCSS('opacity', '0')
  await expect(pastRow.locator('svg')).toHaveCount(0)
  const restingRight = await right(pastTime)
  expect(restingRight).toBe(
    await right(history.getByRole('button', { name: /^正在查看的会话/ }).locator('time')),
  )
  await pastRow.hover()
  await expect(actionBar).toHaveCSS('opacity', '1')
  expect(await right(pastTime)).toBeLessThan(restingRight)
  expect(await right(pastAction)).toBe(await right(pastRow.locator('..')))
  await page.mouse.move(0, 0)
  await expect.poll(() => right(pastTime)).toBe(restingRight)
  const confirmation = history.getByRole('group', { name: '确认删除会话' })
  const remote = confirmation.getByRole('checkbox', { name: '同时删除 OpenViking 会话' })
  async function confirm(prompt: string) {
    const row = history
      .getByRole('button', { name: prompt, exact: false })
      .filter({ has: page.locator('time') })
    await row.hover()
    const trigger = history.getByRole('button', { name: `删除会话 ${prompt}`, exact: true })
    await expect(trigger.locator('..')).toHaveCSS('opacity', '1')
    await trigger.click()
    await expect(remote).not.toBeChecked()
  }
  await confirm('仅删除本地')
  const info = confirmation.getByRole('button', { name: 'OpenViking 删除说明' })
  const tooltip = page.getByRole('tooltip').filter({ hasText: '已提取的长期记忆仍保留' })
  await remote.check()
  await expect(tooltip).toBeHidden()
  await info.hover()
  await expect(tooltip).toBeVisible()
  await expect(remote).toBeChecked()
  await history.getByRole('heading', { name: '会话历史', exact: true }).click()
  await expect(confirmation).toHaveCount(0)
  expect((await request.get(`/api/runs/${localOnly.run_id}`)).ok()).toBeTruthy()
  await confirm('仅删除本地')
  await pastRow.click({ position: { x: 8, y: 20 } })
  await expect(confirmation).toHaveCount(0)
  await confirm('仅删除本地')
  await confirmation.getByRole('button', { name: '取消', exact: true }).click()
  await expect(confirmation).toHaveCount(0)
  await confirm('仅删除本地')
  await confirmation.getByRole('button', { name: '删除', exact: true }).click()
  await expect(history.getByText('仅删除本地', { exact: true })).toHaveCount(0)
  expect((await request.get(`/api/runs/${localOnly.run_id}`)).ok()).toBeFalsy()
  expect(await remoteHas(localOnly.run_id)).toBe(true)
  const stale = await request.post('/api/runs', {
    data: {
      agent_id: name,
      session_id: localOnly.session_id,
      prompt: '旧会话',
      request_id: randomUUID(),
    },
  })
  expect(stale.ok()).toBeFalsy()

  await confirm('远程删除失败')
  await remote.check()
  await confirmation.getByRole('button', { name: '删除', exact: true }).click()
  await expect(confirmation.getByRole('alert')).toContainText('删除 OpenViking 会话失败')
  expect((await request.get(`/api/runs/${remoteFailure.run_id}`)).ok()).toBeTruthy()
  await confirmation.getByRole('button', { name: '取消', exact: true }).click()

  await confirm('同时删除远程')
  await remote.check()
  await confirmation.getByRole('button', { name: '删除', exact: true }).click()
  await expect(history.getByText('同时删除远程', { exact: true })).toHaveCount(0)
  expect(await remoteHas(both.run_id)).toBe(false)
  expect(await remoteHas(current.run_id)).toBe(true)
  await page.reload()
  await historyButton.click()
  await expect(history.getByText('仅删除本地', { exact: true })).toHaveCount(0)
  await expect(history.getByText('同时删除远程', { exact: true })).toHaveCount(0)
})

test('Agent Memory shows the local graph, scoped records and activity on desktop and mobile', async ({
  page,
  request,
}, testInfo) => {
  const { agents } = await (await request.get('/api/agents')).json()
  const directory = agents.find((agent: { name: string }) => agent.name === 'pi').directory
  const requirement = { id: randomUUID(), title: '发布检查', description: '' }
  const project = {
    id: randomUUID(),
    name: '记忆项目',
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
  await page.goto('/')
  await page.getByRole('button', { name: '与pi对话', exact: true }).click()
  const memory = page.getByRole('region', { name: 'Memory 栏' })
  const memoryTab = memory.getByRole('tab', { name: '记忆', exact: true })
  const activityTab = memory.getByRole('tab', { name: '活动', exact: true })
  const activityPanel = memory.getByRole('tabpanel', { name: '活动' })
  const taskTitle = '验证发布流程'
  const categories = memory.getByRole('group', { name: '记忆分类' })
  const graph = memory.getByRole('img', { name: 'pi 的记忆图谱' })
  const canvas = graph.locator('canvas')
  await expect(memoryTab).toHaveAttribute('aria-selected', 'true')
  const header = await memory.locator('header.panel-header').boundingBox()
  const tabs = await memory.getByRole('tablist', { name: 'Agent 信息页签' }).boundingBox()
  expect(tabs!.y).toBeGreaterThanOrEqual(header!.y + header!.height)
  await expect(categories.getByRole('button')).toHaveCount(5)
  await expect(categories.getByRole('button', { name: /^知识(?:\s|$)/ })).toHaveCount(0)
  await expect(categories.getByRole('button', { name: /^项目 [1-9]/ })).toBeVisible()
  await expect(canvas).toBeVisible()
  await memory.getByRole('button', { name: '放大图谱' }).click()
  await memory.getByRole('button', { name: '缩小图谱' }).click()
  await memory.getByRole('button', { name: '适应视图' }).click()
  await expectTwoColumns(memory.getByRole('region', { name: '记忆条目' }))

  const separator = page.getByRole('separator', { name: '调整聊天与任务栏宽度' })
  const panelWidth = () => canvas.evaluate((element) => element.clientWidth)
  const originalWidth = await panelWidth()
  for (let i = 0; i < 6; i++) await separator.press('ArrowRight')
  await expect.poll(panelWidth).toBeLessThan(originalWidth - 100)
  for (let i = 0; i < 6; i++) await separator.press('ArrowLeft')
  await expect.poll(panelWidth).toBe(originalWidth)
  if (process.env.REIN_MEMORY_SCREENSHOTS)
    await memory.screenshot({ path: testInfo.outputPath('memory-desktop.png') })

  await expect(memory.getByRole('region', { name: '项目节点' })).toHaveCount(0)
  await categories.getByRole('button', { name: /^项目 [1-9]/ }).click()
  await expect(memory.getByRole('region', { name: '项目节点' })).toContainText(project.name)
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
  await memoryTab.press('ArrowRight')
  await expect(activityTab).toBeFocused()
  await activityTab.press('Enter')
  await expect(graph).toBeHidden()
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
  await expectTwoColumns(memory.getByRole('region', { name: '记忆条目' }))
  await categories.getByRole('button', { name: /^Spec [1-9]/ }).click()
  await expect(memory.getByRole('region', { name: 'Spec节点' })).toContainText('发布流程 Spec')
  await expect(canvas).toBeVisible()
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

test('Memory bubbles fit their labels and wait for the field to clear between rounds', async ({
  page,
  request,
}) => {
  const { agents } = await (await request.get('/api/agents')).json()
  const { skills: _skills, ...base } = agents.find((agent: { name: string }) => agent.name === 'pi')
  const name = 'bubble-agent'
  expect(
    (
      await request.post('/api/agents', {
        data: { ...base, name, memory: { provider: 'openviking' } },
      })
    ).ok(),
  ).toBeTruthy()
  const longTitle = '带有很长标题的记忆'.repeat(10)
  await page.route(`**/api/agents/${name}/memory`, (route) =>
    route.fulfill({
      json: {
        provider: 'openviking',
        entries: [
          { path: 'events/short.md', content: '短记忆' },
          { path: 'events/long.md', content: longTitle },
        ],
      },
    }),
  )
  type Spawn = { title: string; present: number }
  await page.addInitScript(() => {
    const spawns: Spawn[] = []
    Object.assign(window, { memorySpawns: spawns })
    new MutationObserver((records) => {
      for (const { target, addedNodes } of records) {
        if (!(target instanceof HTMLElement) || !target.matches('.memory-bubble-field')) continue
        for (const node of addedNodes) {
          if (node instanceof HTMLButtonElement) {
            spawns.push({
              title: node.getAttribute('aria-label') ?? '',
              present: target.childElementCount,
            })
          }
        }
      }
    }).observe(document, { childList: true, subtree: true })
  })
  await page.goto('/')
  await page.getByRole('button', { name: `与${name}对话`, exact: true }).click()
  const field = page.locator('.memory-bubble-field')
  const short = field.getByRole('button', { name: '事件：短记忆', exact: true })
  const long = field.getByRole('button', { name: `事件：${longTitle}`, exact: true })
  await expect(long).toHaveText(/\.\.\.$/)
  await expect(short).toHaveText('事件：短记忆')
  expect((await short.boundingBox())!.width).toBeLessThan((await long.boundingBox())!.width)
  await expect(long).toHaveCSS('width', '300px')
  const readSpawns = () =>
    page.evaluate(() => (window as Window & { memorySpawns?: Spawn[] }).memorySpawns ?? [])
  await expect
    .poll(async () => (await readSpawns()).length, { timeout: 8500 })
    .toBeGreaterThanOrEqual(3)
  expect((await readSpawns()).slice(0, 3)).toEqual([
    { title: '事件：短记忆', present: 1 },
    { title: `事件：${longTitle}`, present: 2 },
    { title: '事件：短记忆', present: 1 },
  ])
})

test('Markdown fragments and their document cards select each other', async ({ page, request }) => {
  const { agents } = await (await request.get('/api/agents')).json()
  const { skills: _skills, ...base } = agents.find((agent: { name: string }) => agent.name === 'pi')
  const name = 'fragment-agent'
  expect(
    (
      await request.post('/api/agents', {
        data: { ...base, name, memory: { provider: 'openviking' } },
      })
    ).ok(),
  ).toBeTruthy()
  const fillers = Array.from({ length: 12 }, (_, index) => ({
    path: `events/event-${index}.md`,
    content: `历史记录 ${index}`,
  }))
  await page.route(`**/api/agents/${name}/memory`, (route) =>
    route.fulfill({
      json: {
        provider: 'openviking',
        entries: [
          { path: 'events', content: null },
          { path: 'events/folder.md', content: null },
          { path: 'events/internal.json', content: '{ "private": true }' },
          ...fillers,
          {
            path: 'events/release.md',
            content:
              '# 发布手册\n\n## 发布准备\n\n收集审批记录。\n\n### 操作提示\n\n确认版本号。\n\n## 发布验证\n\n核对变更记录。',
          },
          {
            path: 'events/checklist.md',
            content: '# 工作清单\n\n- 核对一\n  - 内部步骤\n- [x] 核对二',
          },
          { path: 'events/notes.md', content: '独立备注第一行\n第二行不会单独冒泡' },
        ],
      },
    }),
  )

  await page.emulateMedia({ reducedMotion: 'reduce' })
  await page.goto('/')
  await page.getByRole('button', { name: `与${name}对话` }).click()
  const memory = page.getByRole('region', { name: 'Memory 栏' })
  const bubbles = memory.getByRole('region', { name: '记忆碎片' })
  const records = memory.getByRole('region', { name: '记忆条目' })
  const release = records.getByRole('button', { name: 'release.md', exact: true })
  const selectRelease = records.getByRole('button', { name: '选择记忆 release.md' })
  const prepare = bubbles.getByRole('button', { name: '事件：发布准备', exact: true })
  const verify = bubbles.getByRole('button', { name: '事件：发布验证', exact: true })
  const checklist = bubbles.getByRole('button', { name: /^事件：核对/ })
  const summary = bubbles.getByRole('region', { name: '碎片摘要' })

  await expect(records.getByRole('listitem')).toHaveCount(15)
  await expect(records).not.toContainText('folder.md')
  await expect(records).not.toContainText('internal.json')
  await expect(bubbles.getByRole('button', { name: '事件：独立备注第一行' })).toBeVisible()
  await expect(checklist).toHaveCount(2)
  await expect(
    bubbles.getByRole('button', { name: /发布手册|操作提示|内部步骤|第二行不会单独冒泡/ }),
  ).toHaveCount(0)
  const grid = records.locator('.memory-card-grid')
  expect(await grid.evaluate((element) => element.scrollTop)).toBe(0)

  await prepare.hover()
  await expect(summary).toContainText('事件')
  await expect(summary).toContainText('收集审批记录。')
  await expect(summary).toContainText('release.md')
  await prepare.click()
  await page.mouse.move(0, 0)
  await expect(selectRelease).toHaveAttribute('aria-pressed', 'true')
  await expect(prepare).toHaveAttribute('aria-pressed', 'true')
  await expect(verify).toHaveAttribute('aria-pressed', 'false')
  await expect(summary).toContainText('收集审批记录。')
  await expect(page.getByRole('dialog')).toHaveCount(0)
  await expect.poll(() => grid.evaluate((element) => element.scrollTop)).toBeGreaterThan(0)
  const cardBox = (await release.boundingBox())!
  const gridBox = (await grid.boundingBox())!
  expect(cardBox.y).toBeGreaterThanOrEqual(gridBox.y)
  expect(cardBox.y + cardBox.height).toBeLessThanOrEqual(gridBox.y + gridBox.height + 1)

  const releaseExcerpt = (await records
    .getByRole('listitem')
    .filter({ has: page.getByRole('button', { name: 'release.md', exact: true }) })
    .locator('.memory-card-excerpt')
    .boundingBox())!
  const clickReleaseCard = () =>
    page.mouse.click(releaseExcerpt.x + 5, releaseExcerpt.y + releaseExcerpt.height / 2)
  await clickReleaseCard()
  await expect(selectRelease).toHaveAttribute('aria-pressed', 'false')
  await expect(prepare).toHaveAttribute('aria-pressed', 'false')
  await expect(summary).toBeHidden()

  await clickReleaseCard()
  await expect(selectRelease).toHaveAttribute('aria-pressed', 'true')
  await expect(prepare).toHaveAttribute('aria-pressed', 'true')
  await expect(verify).toHaveAttribute('aria-pressed', 'true')
  await expect(checklist.first()).toHaveAttribute('aria-pressed', 'false')
  await expect(summary).toBeHidden()
  await verify.hover()
  await expect(summary).toContainText('核对变更记录。')
  await expect(summary).toContainText('release.md')

  await bubbles.click({ position: { x: 24, y: 4 }, timeout: 3000 })
  await expect(selectRelease).toHaveAttribute('aria-pressed', 'false')
  await expect(prepare).toHaveAttribute('aria-pressed', 'false')
  await expect(verify).toHaveAttribute('aria-pressed', 'false')
  await expect(summary).toBeHidden()

  await clickReleaseCard()
  await expect(verify).toHaveAttribute('aria-pressed', 'true')
  await clickReleaseCard()
  await expect(selectRelease).toHaveAttribute('aria-pressed', 'false')
  await expect(prepare).toHaveAttribute('aria-pressed', 'false')
  await expect(verify).toHaveAttribute('aria-pressed', 'false')
  await expect(summary).toBeHidden()
})
