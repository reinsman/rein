import { expect, test } from '@playwright/test'
import { execFileSync } from 'node:child_process'
import { randomUUID } from 'node:crypto'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { unlinkSync, writeFileSync } from 'node:fs'

test('two windows recover approval after disconnect and a failed subscription', async ({
  page,
  browser,
  request,
}, testInfo) => {
  const { agents } = await (await request.get('/api/agents')).json()
  const agent = agents.find((a: { name: string }) => a.name === 'codex')
  const home = dirname(agent.directory)
  const cli = fileURLToPath(new URL('../../target/debug/rein', import.meta.url))
  const context = await browser.newContext({ baseURL: 'http://127.0.0.1:18920' })
  const second = await context.newPage()
  let failed = 0
  let subscriptions = 0
  let history = 0
  let snapshots = 0
  page.on('request', (r) => {
    const path = new URL(r.url()).pathname
    if (path.endsWith('/history')) history++
    if (path.startsWith('/api/runs/')) snapshots++
    if (path === '/api/events/subscriptions') subscriptions++
  })
  await page.route('**/api/events/subscriptions', async (route) => {
    if (failed++ === 0) await route.fulfill({ status: 503 })
    else await route.continue()
  })
  try {
    await page.goto('/')
    await page.getByRole('button', { name: '与codex对话', exact: true }).click()
    const started = page.waitForResponse(
      (r) => r.url().endsWith('/api/runs') && r.request().method() === 'POST',
    )
    await page.getByRole('textbox', { name: '发送消息', exact: true }).fill('approval')
    await page.getByRole('button', { name: '发送消息按钮' }).click()
    const { run } = await (await started).json()
    const approve = (p: typeof page) => p.getByRole('button', { name: 'Allow once', exact: true })
    await expect(approve(page)).toBeVisible()
    await expect.poll(() => subscriptions).toBeGreaterThan(1)
    await second.goto('/')
    await second.getByRole('region', { name: '待处理' }).getByText('工具审批 · codex').click()
    await expect(approve(second)).toBeVisible()
    const before = await (await request.get(`/api/runs/${run.run_id}`)).json()
    const event = before.events.find(
      (e: { event: { type: string } }) => e.event.type === 'interaction',
    )
    await page.screenshot({ path: testInfo.outputPath('approval.png') })
    await page.context().setOffline(true)
    await expect(page.getByText(/实时连接已断开/).first()).toBeVisible()
    const args = [
      'run',
      'reply',
      run.run_id,
      '--attempt-id',
      run.attempt_id,
      '--interaction-id',
      event.event.interaction_id,
      '--command-id',
      randomUUID(),
      '--response',
      JSON.stringify({ option_id: 'allow' }),
      '--json',
    ]
    execFileSync(cli, args, { env: { ...process.env, REIND_HOME: home }, stdio: 'pipe' })
    await expect(approve(second)).toHaveCount(0)
    await expect(second.getByText('工具审批 · codex')).toHaveCount(0)
    await context.close()
    await page.context().setOffline(false)
    await expect(approve(page)).toHaveCount(0)
    await expect(page.getByText('工具审批 · codex')).toHaveCount(0)
    await expect(page.getByRole('button', { name: '停止执行', exact: true })).toHaveCount(0)
    const done = await (await request.get(`/api/runs/${run.run_id}`)).json()
    expect(done.run.state).toBe('completed')
    const late = await request.post(`/api/runs/${run.run_id}/reply`, {
      data: {
        attempt_id: run.attempt_id,
        interaction_id: event.event.interaction_id,
        command_id: randomUUID(),
        response: { option_id: 'allow' },
      },
    })
    expect(late.status()).toBe(400)
    await page.screenshot({ path: testInfo.outputPath('recovered.png') })
    console.log(
      JSON.stringify({
        run: run.run_id,
        approval: event.sequence,
        terminal: done.run.last_sequence,
        history,
        snapshots,
        subscriptions,
      }),
    )
  } finally {
    await page.context().setOffline(false)
    await context.close()
  }
})

test('out of order and duplicate run updates recover a gap without repeating interactions', async ({
  page,
  request,
}) => {
  const { agents } = await (await request.get('/api/agents')).json()
  const base = agents.find((a: { name: string }) => a.name === 'pi')
  const name = 'gap-' + randomUUID().slice(0, 8)
  const gate = join(dirname(base.directory), name)
  writeFileSync(gate, '')
  expect(
    (
      await request.post('/api/agents', {
        data: {
          name,
          command: base.command,
          directory: base.directory,
          env_passthrough: base.env_passthrough,
          permissions: 'workspace_write',
          env: { REIN_FAKE_APPROVAL_BARRIER: gate },
        },
      })
    ).ok(),
  ).toBeTruthy()
  expect(
    (await request.post(`/api/agents/${name}/availability`, { data: { enabled: true } })).ok(),
  ).toBeTruthy()
  await page.addInitScript(() => {
    const Original = window.EventSource
    window.EventSource = class extends Original {
      constructor(url: string | URL, options?: EventSourceInit) {
        super(url, options)
        if (String(url).startsWith('/api/events?')) Object.assign(window, { testStream: this })
      }
    }
  })
  await page.addInitScript(() => {
    const original = EventSource.prototype.addEventListener
    EventSource.prototype.addEventListener = function (name, handler, options) {
      if (name !== 'agent_update' || typeof handler !== 'function') {
        return original.call(this, name, handler, options)
      }
      return original.call(
        this,
        name,
        (event: Event) => {
          const message = JSON.parse((event as MessageEvent).data)
          const record = message.record
          // The interaction can arrive while the snapshot still says running.
          // Drop it on every delta so only the authoritative read can fill the gap.
          if (message.agent.startsWith('gap-') && Array.isArray(record.events)) {
            record.events = record.events.filter(
              (item: { event: { type: string } }) => item.event.type !== 'interaction',
            )
            handler.call(this, new MessageEvent(name, { data: JSON.stringify(message) }))
          } else handler.call(this, event)
        },
        options,
      )
    }
  })
  const historyRequests: string[] = []
  const reads: string[] = []
  let bytes = 0
  page.on('response', async (response) => {
    if (/\/history\?|\/api\/runs\//.test(response.url()) && response.ok()) {
      bytes += (await response.body().catch(() => Buffer.alloc(0))).length
    }
  })
  page.on('request', (req) => {
    const url = new URL(req.url())
    if (url.pathname.endsWith('/history')) historyRequests.push(url.pathname)
    if (url.pathname.startsWith('/api/runs/')) reads.push(url.pathname)
  })
  await page.goto('/')
  await page.getByRole('button', { name: `与${name}对话`, exact: true }).click()
  await page.getByRole('button', { name: '新对话', exact: true }).click()
  const started = page.waitForResponse(
    (r) => r.url().endsWith('/api/runs') && r.request().method() === 'POST',
  )
  const subscriptions: string[] = []
  page.on('response', (r) => {
    if (r.url().endsWith('/api/events/subscriptions') && r.ok())
      subscriptions.push(...r.request().postDataJSON().sessions)
  })
  await page.getByRole('textbox', { name: '发送消息', exact: true }).fill('approval')
  await page.getByRole('button', { name: '发送消息按钮', exact: true }).click()
  const { run } = await (await started).json()
  await expect.poll(() => subscriptions).toContain(run.session_id)
  await expect(page.getByRole('button', { name: '停止执行', exact: true })).toBeVisible()
  await expect(page.getByText(/正在同步对话记录/)).toHaveCount(0)
  unlinkSync(gate)
  const button = page.getByRole('button', { name: 'Allow once', exact: true })
  await expect(button).toBeVisible()
  expect(reads).toContain(`/api/runs/${run.run_id}`)
  const snapshot = await (await request.get(`/api/runs/${run.run_id}`)).json()
  const push = (record: unknown) =>
    page.evaluate(
      ({ record, name }) => {
        const source = (window as Window & { testStream: EventSource }).testStream
        source.dispatchEvent(
          new MessageEvent('agent_update', { data: JSON.stringify({ agent: name, record }) }),
        )
      },
      { record, name },
    )
  await push(snapshot)
  await push(snapshot)
  await expect(button).toHaveCount(1)
  await button.click()
  await expect(button).toHaveCount(0)
  await push(snapshot)
  await expect(button).toHaveCount(0)
  await expect(page.getByRole('button', { name: '停止执行', exact: true })).toHaveCount(0)
  const terminal = await (await request.get(`/api/runs/${run.run_id}`)).json()
  expect(terminal.run.state).toBe('completed')
  await push(terminal)
  await push(terminal)
  await expect(page.getByRole('log').locator('.agent-message')).toHaveCount(1)
  await expect(page.getByRole('log').locator('.hub-final-answer')).toHaveCount(1)
  await expect(button).toHaveCount(0)
  const initial = historyRequests.length
  const initialBytes = bytes
  const startedAt = Date.now()
  await page.evaluate(() => new Promise((resolve) => setTimeout(resolve, 1200)))
  expect(historyRequests).toHaveLength(initial)
  console.log(
    JSON.stringify({
      run: run.run_id,
      sequence: terminal.run.last_sequence,
      reads: reads.length,
      history: initial,
      bytes: initialBytes,
      idleBytes: bytes - initialBytes,
      idleHistory: historyRequests.length - initial,
      idleMs: Date.now() - startedAt,
    }),
  )
})

test('restart, hidden page and a late history response preserve the selected conversation', async ({
  page,
  request,
}, testInfo) => {
  const { agents } = await (await request.get('/api/agents')).json()
  const base = agents.find((a: { name: string }) => a.name === 'codex')
  const name = 'restart-stream'
  const home = dirname(base.directory)
  expect(
    (
      await request.post('/api/agents', {
        data: {
          name,
          command: base.command,
          directory: base.directory,
          env_passthrough: base.env_passthrough,
          permissions: 'full_access',
          enabled: true,
        },
      })
    ).ok(),
  ).toBeTruthy()
  expect(
    (await request.post(`/api/agents/${name}/availability`, { data: { enabled: true } })).ok(),
  ).toBeTruthy()
  const send = async (prompt: string) => {
    const result = await request.post('/api/runs', {
      data: { agent_id: name, prompt, request_id: randomUUID() },
    })
    expect(result.ok()).toBeTruthy()
    const { run } = await result.json()
    await expect
      .poll(async () => (await (await request.get(`/api/runs/${run.run_id}`)).json()).run.state)
      .toBe('completed')
    return run
  }
  const old = await send('older session')
  const current = await send('selected session')
  await page.goto('/')
  const open = page.getByRole('button', { name: `与${name}对话`, exact: true })
  await open.click()
  await expect(page.getByRole('log').getByText('selected session', { exact: true })).toBeVisible()
  const composer = page.getByRole('textbox', { name: '发送消息', exact: true })
  await composer.fill('unsent draft')
  let release!: () => void
  const response = new Promise<void>((done) => {
    release = done
  })
  let captured = false
  await page.route(`**/api/agents/${name}/history?**`, async (route) => {
    const data = await route.fetch()
    captured = true
    await response
    await route.fulfill({ response: data }).catch(() => {})
  })
  await page.getByRole('button', { name: '与pi对话', exact: true }).click()
  await open.click()
  await expect.poll(() => captured).toBe(true)
  await page.getByRole('button', { name: '与codex对话', exact: true }).click()
  release()
  await page.unrouteAll({ behavior: 'wait' })
  await expect(page.getByRole('log').getByText('selected session', { exact: true })).toHaveCount(0)
  await open.click()
  await expect(composer).toHaveValue('unsent draft')
  const deleted = await request.delete(`/api/agents/${name}/sessions/${old.session_id}`, {
    data: { current_session_id: current.session_id, delete_remote: false },
  })
  expect(deleted.ok()).toBeTruthy()
  await page.getByRole('button', { name: '会话历史', exact: true }).click()
  await expect(
    page.getByRole('region', { name: '会话历史' }).getByText('older session', { exact: true }),
  ).toHaveCount(0)
  await page.getByRole('button', { name: '返回对话', exact: true }).click()
  await expect(composer).toHaveValue('unsent draft')
  await page.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, value: true })
    document.dispatchEvent(new Event('visibilitychange'))
  })
  const disconnected = page.waitForEvent('response', {
    predicate: (r) => r.url().includes('/api/events?'),
  })
  writeFileSync(join(home, 'restart-test-daemon'), '')
  await disconnected
  await expect
    .poll(async () => (await request.get('/api/agents').catch(() => null))?.status())
    .toBe(200)
  const after = await request.post('/api/runs', {
    data: {
      agent_id: name,
      session_id: current.session_id,
      prompt: 'after restart',
      request_id: randomUUID(),
    },
  })
  expect(after.ok()).toBeTruthy()
  await page.evaluate(() => {
    Reflect.deleteProperty(document, 'hidden')
    document.dispatchEvent(new Event('visibilitychange'))
  })
  await expect(page.getByRole('log').getByText('after restart', { exact: true })).toBeVisible()
  await expect(page.getByRole('log').getByText('older session', { exact: true })).toHaveCount(0)
  await expect(composer).toHaveValue('unsent draft')
  await expect(page.getByRole('button', { name: '停止执行', exact: true })).toHaveCount(0)
  const { run } = await after.json()
  const done = await (await request.get(`/api/runs/${run.run_id}`)).json()
  expect(done.run.state).toBe('completed')
  console.log(
    JSON.stringify({
      old: old.session_id,
      selected: current.session_id,
      run: run.run_id,
      sequence: done.run.last_sequence,
    }),
  )
  await page.screenshot({ path: testInfo.outputPath('daemon-restored.png') })
  await composer.fill('fixture-question')
  await composer.press('Enter')
  const pending = page.getByRole('region', { name: '待处理' }).getByText(`用户提问 · ${name}`)
  await expect(pending).toBeVisible()
  await expect(page.getByRole('button', { name: 'Deny', exact: true })).toBeVisible()
  await page.screenshot({ path: testInfo.outputPath('user-question.png') })
  await page.getByRole('button', { name: 'Deny', exact: true }).click()
  await expect(pending).toHaveCount(0)
})

test('a delayed older history page only prepends records after the latest run finishes', async ({
  page,
  request,
}) => {
  const { agents } = await (await request.get('/api/agents')).json()
  const base = agents.find((a: { name: string }) => a.name === 'codex')
  const name = 'paged-stream'
  expect(
    (
      await request.post('/api/agents', {
        data: {
          name,
          command: base.command,
          directory: base.directory,
          env_passthrough: base.env_passthrough,
          permissions: 'workspace_write',
        },
      })
    ).ok(),
  ).toBeTruthy()
  await request.post(`/api/agents/${name}/availability`, { data: { enabled: true } })
  const started = await request.post('/api/runs', {
    data: { agent_id: name, prompt: 'approval', request_id: randomUUID() },
  })
  const { run } = await started.json()
  await expect
    .poll(async () => (await (await request.get(`/api/runs/${run.run_id}`)).json()).run.state)
    .toBe('waiting_approval')
  let release!: () => void
  const delay = new Promise<void>((resolve) => {
    release = resolve
  })
  let olderLoaded = false
  const stale = await (await request.get(`/api/runs/${run.run_id}`)).json()
  await page.route(`**/api/agents/${name}/history?**`, async (route) => {
    const response = await route.fetch()
    const history = await response.json()
    if (new URL(route.request().url()).searchParams.get('before')) {
      olderLoaded = true
      await delay
      const older = {
        ...stale,
        version: '1',
        created_at: '2020-01-01T00:00:00Z',
        prompt: 'older history page',
        events: [],
        run: { ...run, run_id: randomUUID(), last_sequence: 0, state: 'completed' },
      }
      await route.fulfill({ json: { ...history, runs: [stale, older], next_cursor: '' } })
    } else {
      await route.fulfill({ json: { ...history, next_cursor: '1' } })
    }
  })
  await page.goto('/')
  await page.getByRole('button', { name: `与${name}对话`, exact: true }).click()
  const approval = page.getByRole('button', { name: 'Allow once', exact: true })
  await expect(approval).toBeVisible()
  const older = page.getByRole('button', { name: '加载更早记录', exact: true })
  await expect(older).toBeEnabled()
  await older.click()
  await expect.poll(() => olderLoaded).toBe(true)
  await approval.click()
  await expect(page.getByRole('button', { name: '停止执行', exact: true })).toHaveCount(0)
  release()
  await expect(page.getByRole('log').getByText('older history page', { exact: true })).toBeVisible()
  await expect(page.getByRole('log').getByText('approval', { exact: true })).toHaveCount(1)
  await expect(approval).toHaveCount(0)
  await expect(page.getByRole('log').locator('.hub-final-answer')).toHaveCount(1)
})

test('sidebar omits Spec reviews without hiding actionable requests', async ({ page }) => {
  await page.addInitScript(() => {
    const Original = window.EventSource
    window.EventSource = class extends Original {
      constructor(url: string | URL, options?: EventSourceInit) {
        super(url, options)
        if (String(url).startsWith('/api/events?')) Object.assign(window, { testStream: this })
      }
    }
  })
  await page.goto('/')
  await page.getByRole('button', { name: '与pi对话', exact: true }).waitFor()
  const push = (kinds: string[]) =>
    page.evaluate((kinds) => {
      const source = (window as Window & { testStream: EventSource }).testStream
      const data = JSON.stringify(kinds.map((kind) => ({ id: kind, kind, agent: 'fixture' })))
      source.dispatchEvent(new MessageEvent('pending-actions', { data }))
    }, kinds)
  const pending = page.getByRole('region', { name: '待处理' })
  await push(['spec_review', 'waiting_approval', 'waiting_input', 'group_confirmation'])
  for (const label of ['工具审批', '用户提问', '群聊确认'])
    await expect(pending.getByText(label + ' · fixture')).toBeVisible()
  await expect(pending.getByText(/Spec 验收/)).toHaveCount(0)
  await push(['spec_review'])
  await expect(pending).toHaveCount(0)
})
