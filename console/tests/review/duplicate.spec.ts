import { test, expect } from '@playwright/test'
import { waitingForApproval, promptCount } from './fixtures'
test('B2 - idle retry confirms the original queue intent before a deliberate repeat', async ({
  page,
  request,
}, testInfo) => {
  const { composer, url } = await waitingForApproval(page)
  const text = 'duplicate replay ' + crypto.randomUUID()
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
  await page.getByRole('button', { name: 'Allow once', exact: true }).click()
  await expect
    .poll(async () => (await (await request.get(url)).json()).messages[0].state)
    .toBe('delivered')
  await expect(page.getByRole('button', { name: '停止执行', exact: true })).not.toBeVisible()
  await expect(composer).toHaveValue(text)
  await expect(page.getByText(/提交待确认/).first()).toBeVisible()
  const retry = page.waitForResponse(
    (r) => r.url().endsWith('/intent/' + submitted.idempotency_key) && r.ok(),
  )
  const posts: string[] = []
  page.on('request', (r) => {
    if (r.method() === 'POST') posts.push(r.url())
  })
  await composer.press('Enter')
  const { message } = await (await retry).json()
  expect(message.idempotency_key).toBe(submitted.idempotency_key)
  expect(message.state).toBe('delivered')
  await expect(page.getByText('原消息已送达')).toBeVisible()
  await expect(composer).toHaveValue('')
  expect(posts).toEqual([])
  expect(await promptCount(request, text)).toBe(1)
  const { deliveries } = await (await request.get(url)).json()
  expect(deliveries).toHaveLength(1)
  const delivery = deliveries[0]
  console.log(
    JSON.stringify({
      request: submitted.idempotency_key,
      inbox: message.id,
      delivery: delivery.id,
      run: delivery.run_id,
      attempt: delivery.attempt_id,
      receives: 1,
    }),
  )
  await page.screenshot({ path: testInfo.outputPath('confirmed-once.png') })
  await composer.fill(text)
  await composer.press('Enter')
  await expect.poll(() => promptCount(request, text)).toBe(2)
})
