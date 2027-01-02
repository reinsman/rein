import { test, expect } from '@playwright/test'

test('ACP composer uses negotiated configuration and shares session state with the API', async ({ page, request }) => {
  const { agents } = await (await request.get('/api/agents')).json()
  const { skills: _skills, ...base } = agents.find((agent: { name: string }) => agent.name === 'codex')
  expect((await request.post('/api/agents', { data: { ...base, name: 'acp-config-test' } })).ok()).toBeTruthy()
  expect((await request.post('/api/agents/acp-config-test/availability', { data: { enabled: true } })).ok()).toBeTruthy()
  const probe = await request.post('/api/agents/acp-config-test/probe')
  expect(probe.ok()).toBeTruthy()
  const capabilities = await probe.json()
  expect(capabilities.config_options.map((option: { category: string }) => option.category)).toContain('model')
  await page.goto('/')
  await page.getByRole('button', { name: '与acp-config-test对话', exact: true }).click()
  const config = page.getByLabel('ACP 会话配置', { exact: true })
  await expect(config.getByRole('button', { name: '模型与思考强度', exact: true })).toBeVisible()
  await config.getByRole('button', { name: '模型与思考强度', exact: true }).click()
  await page.getByRole('menuitemradio', { name: 'Small', exact: true }).hover()
  await page.getByRole('menuitemradio', { name: /^low$/i }).click()
  await expect(config.getByRole('status', { name: '下一轮生效' })).toBeVisible()
  const started = page.waitForResponse((response) => response.url().endsWith('/api/runs') && response.request().method() === 'POST')
  await page.getByRole('textbox', { name: '发送消息', exact: true }).fill('ACP composer configuration')
  await page.getByRole('button', { name: '发送消息按钮' }).click()
  const response = await started
  expect(response.ok()).toBeTruthy()
  const { run } = await response.json()
  await expect.poll(async () => {
    const result = await (await request.get(`/api/sessions/${run.session_id}/config`)).json()
    return result.effective.find((option: { category: string }) => option.category === 'model')?.currentValue
  }).toBe('small')
  await expect(config.getByRole('button', { name: '模型与思考强度', exact: true })).toContainText(/small.*low/i)
  await page.reload()
  await page.getByRole('button', { name: '与acp-config-test对话', exact: true }).click()
  await expect(config.getByRole('button', { name: '模型与思考强度', exact: true })).toContainText(/small/i)
  await page.setViewportSize({ width: 390, height: 844 })
  await expect(config.getByRole('button', { name: '模型与思考强度', exact: true })).toBeVisible()
  await expect.poll(() => config.evaluate((element) => element.scrollWidth <= element.clientWidth + 1)).toBe(true)
})

test('unprobed new Agent auto-loads config on open, discovers extra options, dynamic mode hiding, retry and agent switch isolation', async ({
  page,
  request,
}) => {
  const { agents } = await (await request.get('/api/agents')).json()
  const { skills: _skills, ...base } = agents.find((agent: { name: string }) => agent.name === 'codex')

  // 1. Unprobed, uncached Agent with extra grouped/boolean options — DO NOT call /probe beforehand!
  expect(
    (
      await request.post('/api/agents', {
        data: {
          ...base,
          name: 'unprobed-extra',
          provider: 'unprobed-extra',
          env: { ...(base.env ?? {}), REIN_FAKE_EXTRA_OPTIONS: '1' },
        },
      })
    ).ok(),
  ).toBeTruthy()
  expect(
    (await request.post('/api/agents/unprobed-extra/availability', { data: { enabled: true } })).ok(),
  ).toBeTruthy()

  // 2. Agent without mode option
  expect(
    (
      await request.post('/api/agents', {
        data: {
          ...base,
          name: 'no-mode-agent',
          provider: 'no-mode-agent',
          env: { ...(base.env ?? {}), REIN_FAKE_NO_MODE: '1' },
        },
      })
    ).ok(),
  ).toBeTruthy()
  expect(
    (await request.post('/api/agents/no-mode-agent/availability', { data: { enabled: true } })).ok(),
  ).toBeTruthy()

  // 3. Agent with legacy modes ONLY (no standard configOptions)
  expect(
    (
      await request.post('/api/agents', {
        data: {
          ...base,
          name: 'legacy-modes-only',
          provider: 'legacy-modes-only',
          env_passthrough: ['REIN_FAKE_CONSOLE', 'REIN_FAKE_TRACE'],
          env: { ...(base.env ?? {}), REIN_FAKE_LEGACY_MODES_ONLY: '1' },
        },
      })
    ).ok(),
  ).toBeTruthy()
  expect(
    (
      await request.post('/api/agents/legacy-modes-only/availability', { data: { enabled: true } })
    ).ok(),
  ).toBeTruthy()

  // Intercept first probe of unprobed-extra to verify error + retry button
  let failedOnce = false
  await page.route('**/api/agents/unprobed-extra/probe', async (route) => {
    if (!failedOnce) {
      failedOnce = true
      await route.fulfill({ status: 500, json: { error: 'simulated probe error' } })
      return
    }
    await route.continue()
  })

  await page.goto('/')
  await page.getByRole('button', { name: '与unprobed-extra对话', exact: true }).click()
  const config = page.getByLabel('ACP 会话配置', { exact: true })
  await expect(config.getByRole('alert')).toHaveAttribute('title', 'simulated probe error')
  await config.getByRole('button', { name: '重试', exact: true }).click()

  // Auto-loaded without any manual pre-probe: Model, Thought, unified Permissions visible!
  await expect(config.getByRole('button', { name: '模型与思考强度', exact: true })).toBeVisible()
  await expect(config.getByRole('button', { name: '权限模式', exact: true })).toBeVisible()

  const capabilityView = await (await request.get('/api/agents/unprobed-extra/capabilities')).json()
  expect(capabilityView.capabilities.known).toBe(true)
  expect(capabilityView.config_options.map((option: { name: string }) => option.name)).toEqual(expect.arrayContaining(['Fast Mode', 'Output Style']))

  // Select model=small & thought=low BEFORE first message -> first message runs with selected config!
  await config.getByRole('button', { name: '模型与思考强度', exact: true }).click()
  await page.getByRole('menuitemradio', { name: 'Small', exact: true }).hover()
  await page.getByRole('menuitemradio', { name: /^low$/i }).click()
  const firstRun = page.waitForResponse(
    (resp) => resp.url().endsWith('/api/runs') && resp.request().method() === 'POST',
  )
  await page.getByRole('textbox', { name: '发送消息', exact: true }).fill('first message with auto-loaded config')
  await page.getByRole('button', { name: '发送消息按钮' }).click()
  const { run } = await (await firstRun).json()
  await expect
    .poll(async () => {
      const cfg = await (await request.get(`/api/sessions/${run.session_id}/config`)).json()
      return cfg.effective.find((o: { category: string }) => o.category === 'model')?.currentValue
    })
    .toBe('small')

  // Switch to no-mode-agent: model & thought auto-load cleanly, unified Permissions remains visible!
  await page.getByRole('button', { name: '与no-mode-agent对话', exact: true }).click()
  await expect(config.getByRole('button', { name: '模型与思考强度', exact: true })).toBeVisible()
  await expect(config.getByRole('button', { name: '权限模式', exact: true })).toBeVisible()

  // Switch to legacy-modes-only: NO ACP model/mode controls shown (legacy modes NOT converted), unified Permissions stays visible, default send succeeds!
  await page.getByRole('button', { name: '与legacy-modes-only对话', exact: true }).click()
  await expect(config.getByRole('button', { name: '模型与思考强度', exact: true })).toHaveCount(0)
  await expect(config.getByRole('button', { name: '权限模式', exact: true })).toBeVisible()
  await page.getByRole('textbox', { name: '发送消息', exact: true }).fill('hello legacy-only')
  await page.getByRole('button', { name: '发送消息按钮' }).click()
  await expect(page.getByRole('log')).toContainText('Hello 1')
})


test('generic ACP command without provider shows registration, negotiation and first reply', async ({
  page,
  request,
}, testInfo) => {
  const { agents } = await (await request.get('/api/agents')).json()
  const base = agents.find((a: { name: string }) => a.name === 'pi')
  await page.goto('/')
  await page.getByRole('button', { name: '个人菜单' }).click()
  await page.getByRole('menuitem', { name: '设置', exact: true }).click()
  await page
    .getByRole('navigation', { name: '配置分类' })
    .getByRole('button', { name: 'Agent 配置' })
    .click()
  await page.getByRole('button', { name: '添加自定义 Agent 类型' }).click()
  await page.getByRole('textbox', { name: '自定义 Agent 类型标识' }).fill('generic-acp')
  await page.locator('.agent-type-add-inline').getByRole('button', { name: '添加', exact: true }).click()
  await page.getByRole('textbox', { name: 'generic-acp ACP 启动命令', exact: true }).fill(base.command)
  await page.getByRole('textbox', { name: 'generic-acp 启动参数', exact: true }).fill('two words')
  await page.getByRole('button', { name: '保存配置', exact: true }).click()
  await expect(page.getByText('Agent 类型新会话默认配置已保存')).toBeVisible()
  await page.locator('.settings-dialog .settings-title button').click()

  await page.getByRole('button', { name: '新建 Agent', exact: true }).click()
  await page.getByRole('textbox', { name: '名称', exact: true }).fill('generic-ui')
  await page.getByRole('combobox', { name: 'Agent 类型' }).click()
  await page.getByRole('option', { name: 'generic-acp', exact: true }).click()
  await page.getByRole('button', { name: '创建 Agent', exact: true }).click()
  const settings = page.getByRole('button', { name: 'generic-ui设置', exact: true })
  await settings.click()
  await page.getByRole('button', { name: '模型与思考', exact: true }).click()
  await expect(page.getByText(/已注册 · 协议待确认/)).toBeVisible()
  await page.getByRole('button', { name: '探测能力', exact: true }).click()
  await expect(page.getByText(/当前目录可建立会话 · ACP v1/)).toBeVisible()
  await page.screenshot({ path: testInfo.outputPath('ready.png') })
  await page.keyboard.press('Escape')
  expect(
    (await request.post('/api/agents/generic-ui/availability', { data: { enabled: true } })).ok(),
  ).toBeTruthy()
  await page.getByRole('button', { name: '与generic-ui对话', exact: true }).click()
  await expect(page.getByRole('button', { name: '权限模式' })).toContainText('请求审批')
  await page.getByRole('textbox', { name: '发送消息', exact: true }).fill('generic reply')
  await page.getByRole('button', { name: '发送消息按钮' }).click()
  await expect
    .poll(
      async () =>
        (await (await request.get('/api/agents/generic-ui/capabilities')).json()).diagnostic.stage,
    )
    .toBe('first_reply')
  await settings.click()
  await page.getByRole('button', { name: '模型与思考', exact: true }).click()
  await expect(page.getByText(/已收到首次回复 · ACP v1/)).toBeVisible()
  await page.screenshot({ path: testInfo.outputPath('first-reply.png') })
})

test('existing session refreshes stale model choices and supports manual reload', async ({ page, request }) => {
  const { agents } = await (await request.get('/api/agents')).json()
  const { skills: _skills, ...base } = agents.find((agent: { name: string }) => agent.name === 'pi')
  const agent = 'catalog-refresh'
  expect((await request.post('/api/agents', { data: { ...base, name: agent } })).ok()).toBeTruthy()
  expect((await request.post(`/api/agents/${agent}/availability`, { data: { enabled: true } })).ok()).toBeTruthy()
  const probePath = `/api/agents/${agent}/probe`
  expect((await request.post(probePath)).ok()).toBeTruthy()
  await page.goto('/')
  await page.getByRole('button', { name: '与catalog-refresh对话', exact: true }).click()
  const started = page.waitForResponse((r) => r.url().endsWith('/api/runs') && r.request().method() === 'POST')
  await page.getByRole('textbox', { name: '发送消息', exact: true }).fill('catalog test')
  await page.getByRole('button', { name: '发送消息按钮' }).click()
  const { run } = await (await started).json()
  await expect(page.getByRole('log')).toContainText('Hello 1')
  let live = false
  let probes = 0
  await page.route('**' + probePath, async (route) => {
    probes++
    await route.fulfill({ response: await route.fetch() })
  })
  await page.route(`**/api/sessions/${run.session_id}/config`, async (route) => {
    const response = await route.fetch()
    const data = await response.json()
    data.session_state.live_worker = live ? { active: false } : null
    data.catalog_stale = probes === 0
    data.desired.model = 'small'
    const model = data.available.find((opt: { category: string }) => opt.category === 'model')
    model.options = [{ value: probes ? 'small' : 'retired', name: probes > 1 ? 'Updated' : 'Small' }]
    await route.fulfill({ json: data })
  })
  await page.reload()
  await page.getByRole('button', { name: '与catalog-refresh对话', exact: true }).click()
  const menu = page.getByRole('button', { name: '模型与思考强度', exact: true })
  await expect.poll(() => probes).toBe(1)
  await expect(menu).toBeEnabled()
  await expect(menu).toContainText('Small')
  await expect(page.getByText(/配置已失效/)).toHaveCount(0)
  await menu.click()
  await page.getByRole('button', { name: '刷新模型' }).click()
  await expect(page.getByRole('menuitemradio', { name: 'Updated' })).toBeVisible()
  expect(probes).toBe(2)

  live = true
  await page.reload()
  await page.getByRole('button', { name: '与catalog-refresh对话', exact: true }).click()
  await expect(menu).toContainText('Updated')
  await menu.click()
  const refresh = page.getByRole('button', { name: '刷新模型' })
  await expect(refresh.locator('svg')).toBeVisible()
  await refresh.click()
  await expect(page.getByRole('menuitemradio', { name: 'Large' })).toBeVisible()
  await expect(refresh).toBeEnabled()
  expect(probes).toBe(3)
})

test('model and thinking menus fit both viewport edges and keep refresh visible while scrolling', async ({ page, request }) => {
  const { agents } = await (await request.get('/api/agents')).json()
  const { skills: _skills, ...base } = agents.find((a: { name: string }) => a.name === 'pi')
  const name = 'edge-catalog'
  expect((await request.post('/api/agents', { data: { ...base, name } })).ok()).toBeTruthy()
  expect((await request.post(`/api/agents/${name}/availability`, { data: { enabled: true } })).ok()).toBeTruthy()
  expect((await request.post(`/api/agents/${name}/probe`)).ok()).toBeTruthy()
  await page.route(`**/api/agents/${name}/capabilities`, async (route) => {
    const data = await (await route.fetch()).json()
    for (const option of data.config_options) {
      if (option.category !== 'model' && option.category !== 'thought_level') continue
      const extra = Array.from({ length: 25 }, (_, i) => ({ value: String(i), name: 'Long catalog entry ' + i }))
      option.options = [...extra, ...option.options]
    }
    await route.fulfill({ json: data })
  })
  await page.goto('/')
  await page.getByRole('button', { name: '与edge-catalog对话', exact: true }).click()
  const pill = page.getByRole('button', { name: '模型与思考强度', exact: true })
  await expect(pill).toBeEnabled()
  const menu = page.getByRole('menu', { name: '选择模型与思考强度' })
  for (const right of [true, false]) {
    await page.setViewportSize({ width: right ? 320 : 760, height: right ? 240 : 480 })
    await pill.evaluate((el, right) => {
      Object.assign(el.style, {
        position: 'fixed', zIndex: '100', top: right ? 'auto' : '12px', bottom: right ? '12px' : 'auto',
        right: right ? '12px' : 'auto', left: right ? 'auto' : '12px',
      })
    }, right)
    await pill.click()
    await expect(menu).toHaveAttribute('data-side', right ? 'left' : 'right')
    await expect(menu).toHaveAttribute('data-above', String(right))
    const model = menu.getByRole('menuitemradio', { name: 'Small', exact: true })
    await model.scrollIntoViewIfNeeded()
    await model.hover()
    const level = menu.getByRole('menuitemradio', { name: /^low$/i })
    await expect(level).toBeVisible()
    await expect(menu.getByRole('button', { name: '刷新模型' }).locator('svg')).toBeInViewport()
    for (const panel of ['.composer-cascade-models', '.composer-cascade-thoughts']) {
      await expect(menu.locator(panel)).toBeInViewport({ ratio: 0.99 })
    }
    expect(await menu.locator('.composer-model-options').evaluate((el) => el.scrollTop)).toBeGreaterThan(0)
    await level.scrollIntoViewIfNeeded()
    expect(await menu.locator('.composer-cascade-thoughts').evaluate((el) => el.scrollTop)).toBeGreaterThan(0)
    await level.click()
    await expect(pill).toContainText(/small.*low/i)
  }
})
