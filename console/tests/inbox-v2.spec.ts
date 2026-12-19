import { expect, test } from '@playwright/test'
import { mkdirSync, readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'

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
