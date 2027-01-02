import { test, expect } from '@playwright/test'

test('system settings host per-type ACP launch configuration and persist defaults', async ({ page, request }) => {
  const defaultsRes = await (await request.get('/api/agent-type-defaults')).json()
  // codex & pi are backfilled from test-server's existing agent configs on startup
  expect(defaultsRes.defaults.codex.command).toContain('fake-acp-agent')
  expect(defaultsRes.defaults.codex.env_passthrough).toEqual(
    expect.arrayContaining(['REIN_FAKE_CONSOLE', 'REIN_FAKE_TRACE']),
  )
  expect(defaultsRes.defaults.pi.command).toContain('fake-acp-agent')
  expect(defaultsRes.defaults.claude.command).toBe('claude-code-acp')
  expect(defaultsRes.defaults.claude.timeouts).toEqual({
    startup_seconds: 30,
    turn_seconds: 1800,
    cancel_grace_seconds: 10,
    idle_ttl_seconds: 1800,
  })
  expect(defaultsRes.defaults.antigravity.command).toBe('agy')
  expect(defaultsRes.defaults.antigravity.args).toEqual(['acp'])

  await page.goto('/')
  await page.getByRole('button', { name: 'codex设置', exact: true }).click()
  const agentDialog = page.getByRole('dialog', { name: 'Agent 设置 · codex' })
  await expect(agentDialog.getByRole('button', { name: '本地配置', exact: true })).toHaveCount(0)
  await expect(agentDialog.getByRole('textbox', { name: '工作目录', exact: true })).toBeVisible()
  await agentDialog.getByRole('button', { name: '关闭 Agent 设置' }).click()

  await page.getByRole('button', { name: '个人菜单' }).click()
  await page.getByRole('menuitem', { name: '设置', exact: true }).click()
  const settingsDialog = page.locator('.settings-dialog')
  await settingsDialog
    .getByRole('navigation', { name: '配置分类' })
    .getByRole('button', { name: 'Agent 配置' })
    .click()
  await expect(settingsDialog.getByRole('tab', { name: /Codex/ })).toHaveAttribute('aria-selected', 'true')
  // Verify MUI Tabs sliding indicator matches ShortcutSettings design rule
  const indicator = settingsDialog.locator('.agent-type-tabs-bar .MuiTabs-indicator')
  await expect(indicator).toBeVisible()
  const initialLeft = await indicator.evaluate((el) => el.getBoundingClientRect().left)
  await settingsDialog.getByRole('tab', { name: /Claude Code/ }).click()
  await expect(settingsDialog.getByRole('tab', { name: /Claude Code/ })).toHaveAttribute('aria-selected', 'true')
  await expect
    .poll(() => indicator.evaluate((el) => el.getBoundingClientRect().left))
    .toBeGreaterThan(initialLeft)
  await settingsDialog.getByRole('tab', { name: /Codex/ }).click()
  await expect(settingsDialog.getByRole('tab', { name: /Codex/ })).toHaveAttribute('aria-selected', 'true')
  await expect(settingsDialog.getByRole('heading', { name: '模型与思考' })).toBeVisible()
  await expect(settingsDialog.getByRole('heading', { name: '权限与沙箱' })).toBeVisible()
  await expect(settingsDialog.getByRole('heading', { name: '启动参数与环境' })).toBeVisible()
  await expect(settingsDialog.getByRole('textbox', { name: 'Codex ACP 启动命令', exact: true })).toHaveValue(
    defaultsRes.defaults.codex.command,
  )
  // Interactive chip list for env_passthrough
  const passthroughList = settingsDialog.getByRole('list', { name: 'Codex 已配置白名单变量' })
  await expect(passthroughList).toContainText('REIN_FAKE_CONSOLE')
  await expect(passthroughList).toContainText('REIN_FAKE_TRACE')
  // Interactive key-value editor for env
  await settingsDialog.getByRole('button', { name: '添加变量' }).click()
  await settingsDialog.getByRole('textbox', { name: 'Codex 环境变量名 1', exact: true }).fill('HTTP_PROXY')
  await settingsDialog
    .getByRole('textbox', { name: 'Codex 环境变量值 1', exact: true })
    .fill('http://127.0.0.1:7890')
  // Interactive chip input for launch args
  const argInput = settingsDialog.getByRole('textbox', { name: 'Codex 启动参数', exact: true })
  await argInput.fill('--verbose')
  await argInput.press('Enter')
  await expect(settingsDialog.getByRole('list', { name: 'Codex 已配置启动参数' })).toContainText('--verbose')
  await settingsDialog.getByRole('button', { name: '移除参数 --verbose' }).click()
  await expect(settingsDialog.getByRole('list', { name: 'Codex 已配置启动参数' })).toHaveCount(0)
  await settingsDialog.getByRole('button', { name: '删除环境变量 HTTP_PROXY' }).click()

  // Permission mapping table expands cleanly from disclosure
  await settingsDialog.getByText('查看统一权限与 Codex 原生模式对照说明').click()
  const permMap = settingsDialog.getByRole('region', { name: 'Codex 统一权限与原生模式对照' })
  await expect(permMap).toBeVisible()
  await expect(permMap).toContainText('请求审批')
  await expect(permMap).toContainText('允许全部')

  // Refresh syncs models, thought levels, and permission modes into agent-type-defaults.json
  await settingsDialog.getByRole('button', { name: '刷新 Codex 模型与思考' }).click()
  await expect(settingsDialog).toContainText(/已缓存 \d+ 个模型/)
  const refreshed = await (await request.get('/api/agent-type-defaults')).json()
  expect(refreshed.defaults.codex.discovered_models.length).toBeGreaterThan(0)
  expect(refreshed.defaults.codex.discovered_thought_levels.length).toBeGreaterThan(0)
  expect(refreshed.defaults.codex.permission_modes.length).toBe(4)
  expect(refreshed.defaults.codex.catalog_synced_at).toBeTruthy()

  // Capabilities endpoint serves stored catalog directly (stale: false, catalog_source: type_defaults)
  const cap = await (await request.get('/api/agents/codex/capabilities')).json()
  expect(cap.stale).toBe(false)
  expect(cap.catalog_source).toBe('type_defaults')
  expect(cap.capabilities.known).toBe(true)

  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 900 })
    await expect
      .poll(() => settingsDialog.evaluate((element) => element.scrollWidth <= element.clientWidth + 1))
      .toBe(true)
  }
  expect((await request.get('/api/agent-types/codex')).ok()).toBe(false)
})
