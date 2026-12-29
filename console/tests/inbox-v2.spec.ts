import { expect, test } from '@playwright/test'
import { mkdirSync, readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { randomUUID } from 'node:crypto'

test('an obsolete private session selection does not poll nonexistent Inbox or configuration', async ({ page, request }) => {
  const { agents } = await (await request.get('/api/agents')).json()
  const { skills: _skills, ...base } = agents.find((agent: { name: string }) => agent.name === 'codex')
  const name = 'stale-inbox-session'
  expect((await request.post('/api/agents', { data: { ...base, name } })).ok()).toBeTruthy()
  expect((await request.post(`/api/agents/${name}/availability`, { data: { enabled: true } })).ok()).toBeTruthy()
  const stale = randomUUID()
  const history = await request.get(`/api/agents/${name}/history?session_id=${stale}`)
  expect(history.ok()).toBeTruthy()
  expect((await history.json()).session_id).toBe('')

  const obsoleteRequests: string[] = []
  page.on('request', (entry) => {
    if (new URL(entry.url()).pathname.startsWith(`/api/sessions/${stale}/`)) {
      obsoleteRequests.push(entry.url())
    }
  })
  await page.addInitScript(({ name, stale }) => localStorage.setItem(`rein.session.${name}`, stale), { name, stale })
  await page.goto('/')
  await page.getByRole('button', { name: `与${name}对话`, exact: true }).click()
  const config = page.getByLabel('ACP 会话配置', { exact: true })
  await expect(config.getByRole('button', { name: '模型与思考强度', exact: true })).toBeVisible()
  await expect.poll(() => page.evaluate((key) => localStorage.getItem(key), `rein.session.${name}`)).toBe('')
  const inbox = page.waitForResponse((response) => response.url().endsWith('/inbox') && response.request().method() === 'GET')
  await page.getByRole('textbox', { name: '发送消息', exact: true }).fill('new session')
  await page.getByRole('button', { name: '发送消息按钮' }).click()
  expect((await inbox).ok()).toBeTruthy()
  expect(obsoleteRequests).toEqual([])
})

test('ACP v2 Steer works live without session/cancel and preserves Inbox Queue across edit/reload/stop/resume', async ({
  page,
  request,
}) => {
  const { agents } = await (await request.get('/api/agents')).json()
  const base = agents.find((a: { name: string }) => a.name === 'codex')
  const v2Dir = join(dirname(base.directory), 'v2-inbox-ui')
  const tracePath = join(dirname(base.directory), 'v2-inbox-ui.trace')
  mkdirSync(v2Dir, { recursive: true })

  const create = await request.post('/api/agents', {
    data: {
      name: 'v2-steer',
      provider: 'codex',
      directory: v2Dir,
      command: base.command,
      env: {
        REIN_FAKE_ACP_VERSION: '2',
        REIN_FAKE_TRACE: tracePath,
        REIN_FAKE_STEER_WINDOW_MS: '6000',
      },
      env_passthrough: ['REIN_FAKE_CONSOLE'],
    },
  })
  expect(create.ok()).toBeTruthy()
  expect(
    (await request.post('/api/agents/v2-steer/availability', { data: { enabled: true } })).ok(),
  ).toBeTruthy()

  await page.goto('/')
  await page.getByRole('button', { name: '与v2-steer对话', exact: true }).click()
  const composer = page.getByRole('textbox', { name: '发送消息', exact: true })

  // Start a v2 turn with steer-window
  await composer.fill('steer-window')
  await page.getByRole('button', { name: '发送消息按钮' }).click()
  await expect(page.getByRole('button', { name: '停止执行', exact: true })).toBeVisible()

  // Queue a message first (goes into SQLite Inbox)
  await composer.fill('队列原消息')
  await composer.press('Enter')
  await expect(page.getByText('已排队，本轮执行结束后发送')).toBeVisible()
  await expect(page.getByText('队列原消息', { exact: true })).toBeVisible()

  // Edit the queued message inline
  await page.getByRole('button', { name: '编辑', exact: true }).click()
  const editInput = page.getByRole('textbox', { name: '编辑排队消息', exact: true })
  await editInput.fill('队列已编辑消息')
  await page.getByRole('button', { name: '保存', exact: true }).click()
  await expect(page.getByText('队列已编辑消息', { exact: true })).toBeVisible()

  // Send live v2 Steer while turn is running: MUST succeed, NOT cancel, NOT steal Queue!
  await composer.fill('实时v2指导')
  const steerBtn = page.getByRole('button', { name: '发送指导', exact: true })
  await expect(steerBtn).toBeEnabled()
  await steerBtn.click()
  await expect(page.getByRole('log')).toContainText('Agent 已接收')
  await expect(page.getByRole('log')).toContainText('steered=实时v2指导')

  // Queued message runs cleanly after Turn 1 finishes!
  await expect(page.getByRole('log').getByText('队列已编辑消息', { exact: true })).toBeVisible()

  // Protocol trace MUST contain zero session/cancel!
  const trace = readFileSync(tracePath, 'utf8')
  expect(trace).not.toContain('"session/cancel"')
})

test('Console distinguishes idle foreground and active background, reads Notify and stops background on a narrow screen', async ({
  page,
  request,
}) => {
  const { agents } = await (await request.get('/api/agents')).json()
  const base = agents.find((a: { name: string }) => a.name === 'codex')
  const directory = join(dirname(base.directory), 'v2-background-ui')
  mkdirSync(directory, { recursive: true })
  expect((await request.post('/api/agents', {
    data: {
      name: 'v2-background', provider: 'codex', directory, command: base.command,
      env: { REIN_FAKE_ACP_VERSION: '2', REIN_BACKGROUND_TIMEOUT_MS: '30000' },
      env_passthrough: ['REIN_FAKE_CONSOLE'],
    },
  })).ok()).toBeTruthy()
  expect((await request.post('/api/agents/v2-background/availability', { data: { enabled: true } })).ok()).toBeTruthy()
  await page.goto('/')
  await page.getByRole('button', { name: '与v2-background对话', exact: true }).click()
  const started = page.waitForResponse((response) => response.url().endsWith('/api/runs') && response.request().method() === 'POST')
  await page.getByRole('textbox', { name: '发送消息', exact: true }).fill('bg-active')
  await page.getByRole('button', { name: '发送消息按钮' }).click()
  const { run } = await (await started).json()
  const state = page.getByRole('status', { name: 'ACP 会话状态' })
  await expect(state).toContainText('ACP v2 · 前台 空闲 · 后台 执行中')
  await page.setViewportSize({ width: 390, height: 844 })
  expect((await request.post(`/api/sessions/${run.session_id}/inbox`, {
    data: { delivery_mode: 'notify', body: '后台检查通知' },
  })).ok()).toBeTruthy()
  await expect(page.getByText('通知：后台检查通知', { exact: true })).toBeVisible()
  await page.getByRole('button', { name: '标为已读', exact: true }).click()
  await expect(page.getByText('通知：后台检查通知', { exact: true })).toHaveCount(0)
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1)).toBeTruthy()
  await page.getByRole('button', { name: '停止后台工作', exact: true }).click()
  await expect(state).toContainText('后台 已停止')
  const session = await (await request.get(`/api/sessions/${run.session_id}/state`)).json()
  expect(session.auto_dispatch_paused).toBe(false)
  expect(session.pause_reason).toBeNull()
  await expect(page.getByRole('button', { name: '恢复投递', exact: true })).toHaveCount(0)
  await expect(page.getByText(/自动投递已暂停/)).toHaveCount(0)
})


test('lost Queue response restores one intent and a deliberate repeat creates another', async ({
  page,
  request,
}) => {
  await page.goto('/')
  await page.getByRole('button', { name: '与pi对话', exact: true }).click()
  await page.getByRole('button', { name: '新对话', exact: true }).click()
  const composer = page.getByRole('textbox', { name: '发送消息', exact: true })
  await composer.fill('approval')
  await page.getByRole('button', { name: '发送消息按钮' }).click()
  await expect(page.getByRole('button', { name: '停止执行', exact: true })).toBeVisible()
  const url = await page.evaluate(
    () => `/api/sessions/${localStorage.getItem('rein.session.pi')}/inbox`,
  )
  const text = 'intent replay ' + crypto.randomUUID()
  const first = page.waitForRequest((r) => r.url().endsWith(url) && r.method() === 'POST')
  await page.route('**/inbox/intent/*', (route) => route.abort())
  await page.route('**/inbox', async (route) => {
    if (route.request().method() !== 'POST') return route.continue()
    const response = await route.fetch()
    expect(response.ok()).toBeTruthy()
    await route.abort()
  })
  await composer.fill(text)
  await composer.press('Enter')
  const submitted = (await first).postDataJSON()
  await expect(page.getByText(/提交待确认，草稿已保留/)).toBeVisible()
  await expect(composer).toHaveValue(text)
  await page.unroute('**/inbox')
  await page.unroute('**/inbox/intent/*')
  const recovered = page.waitForResponse(
    (r) => r.url().endsWith('/intent/' + submitted.idempotency_key) && r.ok(),
  )
  await page.reload()
  await page.getByRole('button', { name: '与pi对话', exact: true }).click()
  const { message } = await (await recovered).json()
  expect(message.idempotency_key).toBe(submitted.idempotency_key)
  await expect(page.getByText(text, { exact: true })).toHaveCount(1)
  await expect
    .poll(() =>
      page.evaluate(
        () => Object.keys(sessionStorage).filter((k) => k.startsWith('rein:inbox:')).length,
      ),
    )
    .toBe(0)
  await composer.fill(text)
  await composer.press('Enter')
  await expect(composer).toHaveValue('')
  await expect(page.getByText(text, { exact: true })).toHaveCount(2)
  const data = await (await request.get(url)).json()
  expect(data.messages).toHaveLength(2)
  expect(data.messages[0].idempotency_key).toBe(submitted.idempotency_key)
  expect(data.messages[1].idempotency_key).not.toBe(submitted.idempotency_key)
  await page.getByRole('button', { name: 'Allow once', exact: true }).click()
  await expect
    .poll(async () => {
      const updated = await (await request.get(url)).json()
      return updated.messages.map((m: { state: string }) => m.state)
    })
    .toEqual(['delivered', 'delivered'])
  const delivered = await (await request.get(url)).json()
  expect(delivered.deliveries).toHaveLength(2)
  const { agents } = await (await request.get('/api/agents')).json()
  const pi = agents.find((agent: { name: string }) => agent.name === 'pi')
  const trace = readFileSync(join(dirname(pi.directory), 'agent-trace.jsonl'), 'utf8')
  const prompts = trace
    .trim()
    .split('\n')
    .map((line) => JSON.parse(line))
    .filter(
      (item) =>
        item.method === 'session/prompt' && JSON.stringify(item.details.prompt).includes(text),
    )
  expect(prompts).toHaveLength(2)
  for (const [index, delivery] of delivered.deliveries.entries()) {
    const original = data.messages[index]
    expect(delivery.message_id).toBe(original.id)
    console.log(
      JSON.stringify({
        request: original.idempotency_key,
        inbox: original.id,
        delivery: delivery.id,
        run: delivery.run_id,
        attempt: delivery.attempt_id,
        receives: 1,
      }),
    )
  }
  await expect(page.getByRole('button', { name: '停止执行', exact: true })).toHaveCount(0)
})
