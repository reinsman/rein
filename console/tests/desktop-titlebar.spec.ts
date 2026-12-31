import { expect, test } from '@playwright/test'

test('the web workspace still starts at the top edge', async ({ page }) => {
  await page.goto('/')
  const sidebar = page.getByRole('complementary', { name: '项目导航' })
  await expect(sidebar).toBeVisible()
  expect((await sidebar.boundingBox())?.y).toBe(0)
  await expect(page.locator('.desktop-titlebar')).toHaveCount(0)
  await page.keyboard.press('Control+k')
  await expect(page.getByRole('textbox', { name: '搜索项目和需求' })).toBeFocused()
})

test('Mac title bar shares sidebar search and tracks scope changes', async ({ page }) => {
  await page.addInitScript('window.__REIN_MACOS__ = true')
  await page.goto('/')
  const bar = page.locator('.desktop-titlebar')
  await expect(bar).toBeVisible()
  await bar.getByRole('button', { name: '收起侧栏' }).click()
  await expect(page.locator('.sidebar-rail')).toBeVisible()
  await bar.getByRole('button', { name: '搜索项目和需求' }).click()
  await expect(page.getByRole('textbox', { name: '搜索项目和需求' })).toBeFocused()
  await page.getByRole('button', { name: '与pi对话' }).click()
  await expect(bar).toContainText('pi')
  await bar.getByRole('button', { name: '后退' }).click()
  await expect(bar).toHaveText('Rein')
  await bar.getByRole('button', { name: '前进' }).click()
  await expect(bar).toContainText('pi')
})
