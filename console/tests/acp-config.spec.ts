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
  await page.getByRole('button', { name: '新建 Agent', exact: true }).click()
  await page.getByRole('textbox', { name: '名称', exact: true }).fill('generic-ui')
  await page.getByRole('button', { name: '本地配置', exact: true }).click()
  await page.getByRole('textbox', { name: 'ACP 启动命令', exact: true }).fill(base.command)
  await page.getByRole('textbox', { name: '启动参数', exact: true }).fill('two words')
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
