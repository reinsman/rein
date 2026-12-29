import { test, expect } from '@playwright/test'
import { waitingForApproval } from './fixtures'

for (const loseResponse of [false, true])
  test(`Q1/Q5 withdrawal preserves concurrent input (response lost=${loseResponse})`, async ({
    page,
    request,
  }) => {
    const { composer, url } = await waitingForApproval(page)
    try {
      await composer.fill('original queued body')
      await composer.press('Enter')
      const withdraw = page.getByRole('button', { name: '撤回', exact: true })
      await expect(withdraw).toBeVisible()
      let release!: () => void
      const gate = new Promise<void>((res) => {
        release = res
      })
      await page.route('**/inbox/*', async (r) => {
        if (r.request().method() !== 'DELETE') return r.continue()
        await gate
        if (!loseResponse) return r.continue()
        expect((await r.fetch()).ok()).toBe(true)
        await r.abort()
      })
      const sent = page.waitForRequest((r) => r.method() === 'DELETE')
      await withdraw.click()
      await sent
      await composer.fill('new typed text')
      release()
      await expect(page.getByRole('button', { name: '复制撤回内容' })).toBeVisible()
      await expect(composer).toHaveValue('new typed text')
      await expect(withdraw).toHaveCount(0)
      await page.getByRole('button', { name: '关闭', exact: true }).last().click()
      await expect(composer).toHaveValue('new typed text')
    } finally {
      await request.post(url.replace('/inbox', '/stop'))
    }
  })
test('Q2/Q3 failed edit stays open and stale edit cannot replace another client', async ({
  page,
  request,
}) => {
  const { composer, url } = await waitingForApproval(page)
  try {
    await composer.fill('old version')
    await composer.press('Enter')
    await expect(page.getByRole('button', { name: '撤回', exact: true })).toBeVisible()
    const {
      messages: [msg],
    } = await (await request.get(url)).json()
    const item = url + '/' + msg.id
    await page.getByRole('button', { name: '编辑', exact: true }).last().click()
    const field = page.getByRole('textbox', { name: '编辑排队消息' })
    await field.fill('my own edit')
    await page.route('**/inbox/*', (r) => r.abort(), { times: 1 })
    const save = page.getByRole('button', { name: '保存', exact: true }).last()
    const failure = page.waitForEvent('requestfailed', (r) => r.method() === 'PATCH')
    await save.click()
    await failure
    await expect(save).toBeEnabled()
    await expect(field).toBeFocused()
    await expect(field).toHaveValue('my own edit')
    expect(
      (await request.patch(item, { data: { body: 'other edit', revision: msg.revision } })).ok(),
    ).toBe(true)
    await expect(page.getByText(/当前版本 2 · other edit/)).toBeVisible()
    await expect(save).toBeDisabled()
    await expect(field).toHaveValue('my own edit')
    await page.getByRole('button', { name: '已核对，保留我的修改' }).click()
    await page.route(
      '**/inbox/*',
      async (r) => {
        expect((await r.fetch()).ok()).toBe(true)
        await r.abort()
      },
      { times: 1 },
    )
    await save.click()
    await expect(field).toHaveCount(0)
    const {
      messages: [edited],
    } = await (await request.get(url)).json()
    expect(edited).toMatchObject({ body: 'my own edit', revision: 3 })
  } finally {
    await request.post(url.replace('/inbox', '/stop'))
  }
})
