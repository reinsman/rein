import { test, expect } from '@playwright/test'

test('system settings keep ACP launch configuration separate from orchestration', async ({ page, request }) => {
  await page.goto('/')
  const { agents } = await (await request.get('/api/agents')).json()
  const agent = agents.find((agent: { name: string }) => agent.name === 'codex')
  expect(agent.command).toBeTruthy()
  await page.getByRole('button', { name: 'codex设置', exact: true }).click()
  const dialog = page.getByRole('dialog', { name: 'Agent 设置 · codex' })
  await dialog.getByRole('button', { name: '本地配置', exact: true }).click()
  await expect(dialog.getByRole('textbox', { name: 'ACP 启动命令' })).toHaveValue(agent.command)
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 900 })
    await expect.poll(() => dialog.evaluate((element) => element.scrollWidth <= element.clientWidth + 1)).toBe(true)
  }
  await dialog.getByRole('button', { name: '关闭 Agent 设置' }).click()
  expect((await request.get('/api/agent-types/codex')).ok()).toBe(false)
})
