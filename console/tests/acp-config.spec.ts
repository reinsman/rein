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
  await expect(config.getByRole('combobox', { name: '模型', exact: true })).toBeVisible()
  await config.getByRole('combobox', { name: '模型', exact: true }).selectOption('small')
  await config.getByRole('combobox', { name: '思考强度', exact: true }).selectOption('low')
  await expect(config.getByRole('status')).toContainText('下一轮生效')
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
  await expect(config.getByRole('combobox', { name: '思考强度', exact: true })).toHaveValue('low')
  await expect(config.getByRole('combobox', { name: '思考强度', exact: true }).locator('option')).toHaveCount(1)
  await page.reload()
  await page.getByRole('button', { name: '与acp-config-test对话', exact: true }).click()
  await expect(config.getByRole('combobox', { name: '模型', exact: true })).toHaveValue('small')
  await page.setViewportSize({ width: 390, height: 844 })
  await expect(config.getByRole('combobox', { name: '模型', exact: true })).toBeVisible()
  await expect.poll(() => config.evaluate((element) => element.scrollWidth <= element.clientWidth + 1)).toBe(true)
})

test('unprobed new Agent auto-loads config on open, supports More search/group/reset, dynamic mode hiding, retry and agent switch isolation', async ({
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
  await expect(config.getByRole('alert')).toContainText('simulated probe error')
  await config.getByRole('button', { name: '重试', exact: true }).click()

  // Auto-loaded without any manual pre-probe: Model, Thought, Agent Mode visible!
  await expect(config.getByRole('combobox', { name: '模型', exact: true })).toBeVisible()
  await expect(config.getByRole('combobox', { name: '思考强度', exact: true })).toBeVisible()
  await expect(config.getByRole('combobox', { name: 'Agent Mode', exact: true })).toBeVisible()

  // Extra options live inside "更多配置" popover with search, description, optgroup & reset
  await config.getByRole('button', { name: '更多配置', exact: true }).click()
  const search = page.getByRole('textbox', { name: '搜索更多配置', exact: true })
  await expect(search).toBeVisible()
  await expect(page.getByText('Enable fast inference routing')).toBeVisible()
  await expect(page.getByRole('combobox', { name: 'Output Style', exact: true })).toBeVisible()
  await search.fill('Fast')
  await expect(page.getByRole('combobox', { name: 'Fast Mode', exact: true })).toBeVisible()
  await expect(page.getByRole('combobox', { name: 'Output Style', exact: true })).toHaveCount(0)
  await search.fill('')
  await page.getByRole('combobox', { name: 'Output Style', exact: true }).selectOption('verbose')
  await page.keyboard.press('Escape')

  // Select model=small & thought=low BEFORE first message -> first message runs with selected config!
  await config.getByRole('combobox', { name: '模型', exact: true }).selectOption('small')
  await config.getByRole('combobox', { name: '思考强度', exact: true }).selectOption('low')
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

  // Switch to no-mode-agent: previous agent's mode option is gone, model & thought auto-load cleanly!
  await page.getByRole('button', { name: '与no-mode-agent对话', exact: true }).click()
  await expect(config.getByRole('combobox', { name: '模型', exact: true })).toBeVisible()
  await expect(config.getByRole('combobox', { name: 'Agent Mode', exact: true })).toHaveCount(0)
  await expect(config.getByRole('combobox', { name: '模式', exact: true })).toHaveCount(0)

  // Switch to legacy-modes-only: NO controls shown (legacy modes NOT converted), default send succeeds!
  await page.getByRole('button', { name: '与legacy-modes-only对话', exact: true }).click()
  await expect(config.getByRole('combobox')).toHaveCount(0)
  await page.getByRole('textbox', { name: '发送消息', exact: true }).fill('hello legacy-only')
  await page.getByRole('button', { name: '发送消息按钮' }).click()
  await expect(page.getByRole('log')).toContainText('Hello 1')
})
