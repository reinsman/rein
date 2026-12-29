import { test, expect } from '@playwright/test'
import { randomUUID } from 'node:crypto'
import { promptCount } from './fixtures'

test('S1/S2 discarded direct submission never starts when a delayed POST arrives', async ({
  page,
  request,
}) => {
  await page.goto('/')
  const btn = (name: string) => page.getByRole('button', { name, exact: true })
  await btn('与pi对话').click()
  await btn('新对话').click()
  await page.setViewportSize({ width: 390, height: 844 })
  const box = page.getByRole('textbox', { name: '发送消息', exact: true })
  await page.route('**/api/runs', (r) => r.abort(), { times: 1 })
  const original = 'missing-direct-' + randomUUID()
  const post = page.waitForRequest((r) => r.url().endsWith('/api/runs') && r.method() === 'POST')
  await box.fill(original)
  await box.press('Enter')
  const data = (await post).postDataJSON()
  await expect(btn('放弃未提交消息')).toBeVisible()
  await box.fill('my corrected input')
  await box.press('Enter')
  await expect(page.getByText(/上次提交待确认/)).toBeVisible()
  await page.reload()
  await expect(box).toHaveValue('my corrected input')
  await btn('查结果').click()
  await expect(page.getByText(/尚未查到原消息/)).toBeVisible()
  await btn('放弃未提交消息').click()
  await expect(page.getByText(/已放弃未提交消息/)).toBeVisible()
  await expect(btn('放弃未提交消息')).toHaveCount(0)
  await expect(box).toHaveValue('my corrected input')
  expect((await request.post('/api/runs', { data })).status()).toBe(409)
  await box.press('Enter')
  await expect(box).toHaveValue('')
  await expect(async () => expect(await promptCount(request, 'my corrected input')).toBe(1)).toPass(
    { timeout: 5000 },
  )
  expect(await promptCount(request, original)).toBe(0)
})
test('S2/S4 committed direct run wins over discard and rejects changed configuration', async ({
  request,
}) => {
  const data = {
    agent_id: 'pi',
    request_id: randomUUID(),
    prompt: 'request receipt ' + randomUUID(),
    session_config: { permissions: 'workspace_write', model: 'small' },
  }
  const path = '/api/run-requests/' + data.request_id
  const first = await request.post('/api/runs', { data })
  expect(first.ok()).toBeTruthy()
  const { run } = await first.json()
  expect(await (await request.delete(path)).json()).toMatchObject({
    state: 'accepted',
    run: { id: run.run_id },
  })
  expect(
    (
      await request.post('/api/runs', {
        data: { ...data, session_config: { permissions: 'read_only' } },
      })
    ).status(),
  ).toBe(409)
  const reordered = { ...data, session_config: { model: 'small', permissions: 'workspace_write' } }
  expect((await (await request.post('/api/runs', { data: reordered })).json()).run.run_id).toBe(
    run.run_id,
  )
  await expect
    .poll(async () => (await (await request.get('/api/runs/' + run.run_id)).json()).run.state)
    .toBe('completed')
})

test('S3 checking a lost first receipt opens the original session and keeps new input', async ({
  page,
  request,
}) => {
  await page.goto('/')
  const btn = (name: string) => page.getByRole('button', { name, exact: true })
  await btn('与pi对话').click()
  await btn('新对话').click()
  const box = page.getByRole('textbox', { name: '发送消息', exact: true })
  const message = 'lost-first-' + randomUUID()
  let session = ''
  await page.route('**/api/runs', async (route) => {
    if (route.request().method() !== 'POST') return route.continue()
    const response = await route.fetch()
    session = (await response.json()).run.session_id
    await route.abort()
  })
  await box.fill(message)
  await box.press('Enter')
  await expect(btn('查结果')).toBeVisible()
  expect(session).toBeTruthy()
  await box.fill('next input')
  await btn('查结果').click()
  await expect
    .poll(() => page.evaluate(() => localStorage.getItem('rein.session.pi')))
    .toBe(session)
  await expect(box).toHaveValue('next input')
  await expect(btn('查结果')).toHaveCount(0)
  await expect.poll(() => promptCount(request, message)).toBe(1)
})
