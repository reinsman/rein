import { test, expect } from '@playwright/test'
import { promptCount } from './fixtures'
for (const reload of [false, true])
  test(`B2 - idle POST retry after activation does not queue again (reload=${reload})`, async ({
    page,
    request,
  }) => {
    await page.goto('/')
    await page.getByRole('button', { name: '与pi对话', exact: true }).click()
    await page.getByRole('button', { name: '新对话', exact: true }).click()
    const box = page.getByRole('textbox', { name: '发送消息', exact: true })
    await box.fill('prepare idle')
    const resp = page.waitForResponse(
      (r) => r.url().endsWith('/api/runs') && r.request().method() === 'POST',
    )
    await page.getByRole('button', { name: '发送消息按钮' }).click()
    const { run } = await (await resp).json()
    const sid = run.session_id
    await expect
      .poll(async () => (await (await request.get('/api/runs/' + run.run_id)).json()).run.state)
      .toBe('completed')
    await expect(page.getByRole('button', { name: '停止执行', exact: true })).not.toBeVisible()
    await expect(box).toHaveValue('')
    await page.route('**/api/runs', async (r) => {
      if (r.request().method() !== 'POST') return r.continue()
      const got = await r.fetch()
      console.log(
        'first request',
        r.request().postDataJSON().request_id,
        got.status(),
        (await got.json()).run.run_id,
      )
      await r.abort()
    })
    const initial = await promptCount(request, 'approval')
    await box.fill('approval')
    await box.press('Enter')
    const allow = page.getByRole('button', { name: 'Allow once', exact: true })
    await expect(allow).toBeVisible()
    await expect(box).toHaveValue('approval')
    if (reload) {
      await page.reload()
      await page.getByRole('button', { name: '与pi对话', exact: true }).click()
      await expect(allow).toBeVisible()
      await expect(box).toHaveValue('approval')
    }
    await box.press('Enter')
    await expect(box).toHaveValue('')
    const data = await (await request.get('/api/sessions/' + sid + '/inbox')).json()
    expect(data.messages).toHaveLength(0)
    await allow.click()
    await expect(page.getByRole('button', { name: '停止执行', exact: true })).not.toBeVisible()
    expect(await promptCount(request, 'approval')).toBe(initial + 1)
  })
