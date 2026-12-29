import { test, expect } from '@playwright/test'
import { waitingForApproval, promptCount } from './fixtures'
test('A3 - new isolation requirement pauses the old queue before dispatch', async ({
  page,
  request,
}, testInfo) => {
  const { composer, url } = await waitingForApproval(page)
  const text = 'isolation replay'
  await composer.fill(text)
  await composer.press('Enter')
  await expect(page.getByText(text, { exact: true })).toHaveCount(1)
  const cfg = url.replace('/inbox', '/config')
  const rev = (await (await request.get(cfg)).json()).revision
  const res = await request.put(cfg, {
    data: { config: { require_file_isolation: true }, revision: rev },
  })
  const plan = (await res.json()).execution_plan
  expect(res.status()).toBe(200)
  expect(plan.blocked_reason).toContain('文件隔离')
  await page.getByRole('button', { name: 'Allow once', exact: true }).click()
  const inbox = async () => await (await request.get(url)).json()
  await expect.poll(async () => (await inbox()).session_state.auto_dispatch_paused).toBe(true)
  const paused = await inbox()
  expect(paused.session_state.pause_reason).toContain(plan.blocked_reason)
  expect(paused.messages[0].state).toBe('queued')
  expect(paused.messages[0].body).toBe(text)
  expect(paused.deliveries).toHaveLength(0)
  await expect(page.getByText(/自动投递已暂停.*文件隔离/)).toBeVisible()
  await page.screenshot({ path: testInfo.outputPath('isolation-paused.png') })
  await request.post(url + '/resume')
  await expect.poll(async () => (await inbox()).session_state.auto_dispatch_paused).toBe(true)
  expect(await promptCount(request, text)).toBe(0)
  console.log(
    JSON.stringify({
      request: paused.messages[0].idempotency_key,
      inbox: paused.messages[0].id,
      deliveries: 0,
      receives: 0,
      reason: paused.session_state.pause_reason,
    }),
  )
  expect((await inbox()).deliveries).toHaveLength(0)
  expect(
    (
      await request.delete(
        url + '/' + paused.messages[0].id + '?revision=' + paused.messages[0].revision,
      )
    ).ok(),
  ).toBeTruthy()
  expect((await inbox()).session_state.auto_dispatch_paused).toBe(false)
})
