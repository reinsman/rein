import { test, expect } from '@playwright/test'
import { waitingForApproval } from './fixtures'
test('B2 - reload offers checked discard and preserves the next draft', async ({
  page,
  request,
}, testInfo) => {
  const { composer, url } = await waitingForApproval(page)
  const text = 'review replay'
  const first = page.waitForRequest((r) => r.url().endsWith(url) && r.method() === 'POST')
  await page.route('**/inbox/intent/*', (route) => route.abort())
  await page.route('**/inbox', async (route) => {
    if (route.request().method() !== 'POST') return route.continue()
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
  // Exercise a pending record persisted by a previous Console version.
  await page.evaluate(() => {
    const key = Object.keys(sessionStorage).find((k) => k.startsWith('rein:inbox:'))!
    const { id, digest } = JSON.parse(sessionStorage.getItem(key)!)
    sessionStorage.setItem(key, JSON.stringify({ id, digest }))
  })
  await page.reload()
  await page.getByRole('button', { name: '与pi对话', exact: true }).click()
  const { message } = await (await recovered).json()
  expect(message).toBeNull()
  expect(await composer.inputValue()).toBe('')
  const discard = page.getByRole('button', { name: '放弃待确认消息' })
  await expect(discard).toBeVisible()
  const next = 'a different instruction'
  await composer.fill(next)
  await composer.press('Enter')
  await expect(page.getByText(/上次提交待确认/).first()).toBeVisible()
  expect((await (await request.get(url)).json()).messages).toHaveLength(0)
  await page.screenshot({ path: testInfo.outputPath('recovery.png') })
  await page.route('**/inbox/intent/*', (route) => route.abort())
  await discard.click()
  await expect(page.getByText(/无法查询原消息/)).toBeVisible()
  await expect(discard).toBeVisible()
  await page.unroute('**/inbox/intent/*')
  const checked = page.waitForResponse(
    (r) => r.url().endsWith('/intent/' + submitted.idempotency_key) && r.ok(),
  )
  await discard.click()
  expect((await (await checked).json()).message).toBeNull()
  await expect(discard).not.toBeVisible()
  await expect(composer).toHaveValue(next)
  expect((await (await request.get(url)).json()).messages).toHaveLength(0)
  await composer.press('Enter')
  await expect(composer).toHaveValue('')
  const { messages } = await (await request.get(url)).json()
  expect(messages).toHaveLength(1)
  expect(messages[0].body).toBe(next)
  expect(messages[0].idempotency_key).not.toBe(submitted.idempotency_key)
  await request.post(url.replace('/inbox', '/stop'))
})

for (const edited of [true, false]) {
  test(
    'B2 - a late original arrival wins over discard and ' +
      (edited ? 'preserves a newer draft' : 'clears the original draft'),
    async ({ page, request }) => {
      const { composer, url } = await waitingForApproval(page)
      const first = page.waitForRequest((r) => r.url().endsWith(url) && r.method() === 'POST')
      await page.route('**/inbox/intent/*', (route) => route.abort())
      await page.route('**/inbox', (route) =>
        route.request().method() === 'POST' ? route.abort() : route.continue(),
      )
      await composer.fill('delayed arrival')
      await composer.press('Enter')
      const submitted = (await first).postDataJSON()
      const discard = page.getByRole('button', { name: '放弃待确认消息' })
      await expect(page.getByText(/提交待确认，草稿已保留/)).toBeVisible()
      await expect(discard).toBeVisible()
      await page.unroute('**/inbox')
      await page.unroute('**/inbox/intent/*')
      if (edited) await composer.fill('keep this draft')
      const accepted = await request.post(url, { data: submitted })
      expect(accepted.ok()).toBeTruthy()
      await discard.click()
      await expect(page.getByText('已确认原消息入箱')).toBeVisible()
      await expect(discard).not.toBeVisible()
      await expect(composer).toHaveValue(edited ? 'keep this draft' : '')
      const { messages } = await (await request.get(url)).json()
      expect(messages).toHaveLength(1)
      expect(messages[0].idempotency_key).toBe(submitted.idempotency_key)
      await request.post(url.replace('/inbox', '/stop'))
    },
  )
}

test('B2 - restore unsent original draft across reload without overwriting edits', async ({
  page,
  request,
}) => {
  const { composer, url } = await waitingForApproval(page)
  const original = 'restore unsent draft'
  await page.route('**/inbox/intent/*', (route) => route.abort())
  await page.route('**/inbox', (route) =>
    route.request().method() === 'POST' ? route.abort() : route.continue(),
  )
  await composer.fill(original)
  await composer.press('Enter')
  await expect(page.getByText(/提交待确认，草稿已保留/)).toBeVisible()
  await page.unroute('**/inbox')
  await page.unroute('**/inbox/intent/*')
  await page.reload()
  await page.getByRole('button', { name: '与pi对话', exact: true }).click()
  await expect(composer).toHaveValue(original)
  await composer.fill('edited after recovery')
  await page.getByRole('button', { name: '放弃待确认消息' }).click()
  await expect(page.getByText('已放弃待确认消息')).toBeVisible()
  await expect(composer).toHaveValue('edited after recovery')
  expect((await request.post(url.replace('/inbox', '/stop'))).ok()).toBeTruthy()
})
