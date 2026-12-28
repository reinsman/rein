import { test, expect } from '@playwright/test'
import { waitingForApproval, promptCount } from './fixtures'
test('B2 - discarded intent rejects late arrivals', async ({ page, request }) => {
  const { composer, url } = await waitingForApproval(page)
  const text = 'late after confirmed discard'
  await page.route('**/inbox/intent/*', (r) => r.abort())
  await page.route('**/inbox', (r) => (r.request().method() === 'POST' ? r.abort() : r.continue()))
  const first = page.waitForRequest((r) => r.url().endsWith(url) && r.method() === 'POST')
  await composer.fill(text)
  await composer.press('Enter')
  const payload = (await first).postDataJSON()
  await expect(page.getByText(/提交待确认，草稿已保留/)).toBeVisible()
  await page.unroute('**/inbox')
  await page.unroute('**/inbox/intent/*')
  await page.getByRole('button', { name: '放弃待确认消息' }).click()
  await expect(page.getByText('已放弃待确认消息')).toBeVisible()
  console.log('discard confirmed for', payload.idempotency_key)
  expect((await (await request.get(url)).json()).messages).toHaveLength(0)
  // Simulate the original POST reaching the daemon only after the query and local discard.
  const delayed = await request.post(url, { data: payload })
  expect(delayed.status()).toBe(400)
  expect((await delayed.json()).error).toContain('已放弃')
  expect((await (await request.get(url)).json()).messages).toHaveLength(0)
  await page.getByRole('button', { name: 'Allow once', exact: true }).click()
  await expect(page.getByRole('button', { name: '停止执行', exact: true })).not.toBeVisible()
  expect(await promptCount(request, text)).toBe(0)
})
