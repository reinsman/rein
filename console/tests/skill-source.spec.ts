import { test, expect } from '@playwright/test'

test('Agent skills show bundled Rein status in desktop and mobile settings', async ({ page, request }) => {
  const status = await (await request.get('/api/agents/codex/skills')).json()
  expect(status.entries.some((skill: { name: string }) => skill.name === 'rein-spec')).toBeTruthy()
  await page.goto('/')
  await page.getByRole('button', { name: 'codex设置', exact: true }).click()
  const dialog = page.getByRole('dialog', { name: 'Agent 设置 · codex' })
  await dialog.getByRole('button', { name: 'SKILL 配置', exact: true }).click()
  await expect(dialog.getByText(status.source_path, { exact: true })).toBeVisible()
  await expect(dialog.getByText('rein-spec', { exact: true })).toBeVisible()
  await dialog.getByRole('button', { name: '刷新技能', exact: true }).click()
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 900 })
    await expect.poll(() => dialog.evaluate((element) => element.scrollWidth <= element.clientWidth + 1)).toBe(true)
  }
})
