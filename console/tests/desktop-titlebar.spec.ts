import { randomUUID } from 'node:crypto'
import { createProject } from './resources'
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
  const search = bar.getByRole('button', { name: '快速搜索' })
  await expect(search).toHaveCSS('opacity', '0.5')
  await search.hover()
  await expect(search).toHaveCSS('opacity', '1')
  await search.click()
  await expect(page.getByRole('textbox', { name: '搜索项目和需求' })).toBeFocused()
  await page.getByRole('option', { name: /^pi / }).click()
  await expect(page.locator('.sidebar-rail')).toBeVisible()
  await expect(bar).toContainText('pi')
  await bar.getByRole('button', { name: '后退' }).click()
  await expect(bar).toHaveText('Rein')
  await bar.getByRole('button', { name: '前进' }).click()
  await expect(bar).toContainText('pi')
})

test('centered search filters and opens requirements with the keyboard', async ({
  page,
  request,
}) => {
  const project = {
    id: randomUUID(),
    name: 'Rein Desktop',
    directories: [],
    preferred_directory: null,
    requirements: ['窗口状态恢复', '系统目录选择框', '菜单本地化'].map((title) => ({
      id: randomUUID(),
      title,
      description: '',
    })),
  }
  await createProject(request, project)
  await page.addInitScript('window.__REIN_MACOS__ = true')
  await page.goto('/')
  const search = page.getByRole('button', { name: '快速搜索' })
  await expect(search).toHaveCount(1)
  await expect(search).toHaveCSS('opacity', '0.5')
  await expect(
    page.locator('.workspace-header').getByRole('button', { name: '快速搜索' }),
  ).toBeVisible()
  await expect(page.getByRole('textbox', { name: '搜索项目和需求' })).toHaveCount(0)
  await search.click()
  const dialog = page.getByRole('dialog')
  await expect(dialog.locator('kbd')).toHaveCount(0)
  const input = dialog.getByRole('textbox')
  await expect(input).toBeFocused()
  await page.screenshot({ path: 'test-results/quick-search.png', animations: 'disabled' })
  const box = (await dialog.boundingBox())!
  expect(box.x + box.width / 2).toBeCloseTo(720, 0)
  expect(box.y + box.height / 2).toBeCloseTo(450, 0)
  await input.fill('no-such-result')
  await expect(dialog.getByRole('status')).toContainText('没有找到')
  await input.fill('rein desktop')
  await dialog.getByRole('tab', { name: '项目', exact: true }).click()
  await input.press('Enter')
  await expect(input).toHaveAttribute('placeholder', /Rein Desktop/)
  await input.press('Backspace')
  await expect(dialog.getByRole('button', { name: '返回全部项目' })).toHaveCount(0)
  await dialog.getByRole('tab', { name: '需求', exact: true }).click()
  await input.fill(project.name)
  await expect(dialog.getByRole('option')).toHaveCount(3)
  await input.press('ArrowDown')
  await expect(dialog.getByRole('option').nth(1)).toHaveAttribute('aria-selected', 'true')
  await input.fill('desktop 目录')
  await input.dispatchEvent('keydown', { key: 'Enter', isComposing: true })
  await expect(dialog).toBeVisible()
  await input.press('Enter')
  await expect(dialog).toHaveCount(0)
  await expect(page.locator('.desktop-titlebar')).toContainText('系统目录选择框')
  await page.keyboard.press('Meta+k')
  await expect(dialog.getByRole('option').first()).toContainText('系统目录选择框')
  await expect(dialog.getByRole('option', { name: /系统目录选择框/ })).toHaveCount(2)
  await dialog.getByRole('option', { name: /新建需求/ }).click()
  await expect(input).toHaveAttribute('placeholder', /选择要新建需求的项目/)
  await dialog.getByRole('option', { name: 'Rein Desktop' }).click()
  await expect(page.getByText('需求名称', { exact: true })).toBeVisible()
  await page.keyboard.press('Escape')
  await expect(dialog).toHaveCount(0)
})

test('web quick search fits narrow screens without opening the drawer', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 680 })
  await page.goto('/')
  await page.getByRole('button', { name: '快速搜索' }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog).toBeInViewport()
  await expect(dialog.getByRole('textbox')).toBeFocused()
  await page.screenshot({ path: 'test-results/quick-mobile.png', animations: 'disabled' })
  expect(await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true)
  await page.mouse.click(6, 25)
  await expect(dialog).toHaveCount(0)
})

test('Mac title bar aligns navigation with the right edge of the sidebar', async ({ page }) => {
  await page.addInitScript('window.__REIN_MACOS__ = true')
  await page.goto('/')
  const bar = page.locator('.desktop-titlebar')
  await expect(bar).toBeVisible()
  for (const width of [1440, 900]) {
    await page.setViewportSize({ width, height: 720 })
    for (const name of width === 900 ? ['展开侧栏'] : ['收起侧栏', '展开侧栏']) {
      const toggle = bar.getByRole('button', { name })
      await expect(toggle).toBeVisible()
      const title = (await bar.locator('.desktop-location').boundingBox())!
      const back = (await bar.getByRole('button', { name: '后退' }).boundingBox())!
      const forward = (await bar.getByRole('button', { name: '前进' }).boundingBox())!
      expect((await toggle.boundingBox())!.x).toBe(80)
      expect(forward.x + forward.width).toBeLessThan(title.x)
      expect(back.x + back.width).toBeLessThan(forward.x)
      if (name === '收起侧栏') {
        const sidebar = (await page.locator('.sidebar').boundingBox())!
        expect(sidebar.x + sidebar.width - forward.x - forward.width).toBe(16)
      } else {
        const search = (await bar.getByRole('button', { name: '快速搜索' }).boundingBox())!
        expect(back.x - search.x - search.width).toBe(2)
      }
      for (const icon of await bar.locator('svg').all()) {
        const box = (await icon.boundingBox())!
        expect(box.y + box.height / 2).toBe(21)
      }
      if (width !== 900) await toggle.click()
    }
  }
})
