import { expect, test, type Page } from '@playwright/test'
import { randomUUID } from 'node:crypto'

async function openAppearance(page: Page) {
  await page.getByRole('button', { name: '个人菜单' }).click()
  await page.getByRole('menuitem', { name: '设置', exact: true }).click()
  await page.getByRole('button', { name: '外观', exact: true }).click()
}
for (const desktop of [false, true]) {
  test(
    'sidebar appearance switch preserves account menu and mode ' + (desktop ? 'mac' : 'browser'),
    async ({ page }) => {
      if (desktop) await page.addInitScript('window.__REIN_MACOS__ = true')
      await page.emulateMedia({ colorScheme: 'light' })
      await page.goto('/')
      const toggle = page.getByRole('button', { name: '切换到深色模式' })
      await expect(toggle).toBeVisible()
      await page.emulateMedia({ colorScheme: 'dark' })
      await expect(page.locator('html')).toHaveAttribute('data-mode', 'dark')
      await page.emulateMedia({ colorScheme: 'light' })
      await toggle.focus()
      await page.keyboard.press('Enter')
      await expect(page.getByRole('menuitem', { name: '个人资料' })).toHaveCount(0)
      await expect(page.locator('.main-workspace')).toHaveCSS('background-color', 'rgb(33, 30, 27)')
      await page.reload()
      await expect(page.getByRole('button', { name: '切换到浅色模式' })).toBeVisible()
      await openAppearance(page)
      await page.getByRole('button', { name: '跟随系统' }).click()
      await expect(page.locator('html')).toHaveAttribute('data-mode', 'light')
    },
  )
}
test('theme copy imports an image, persists independently of builtins and can be removed', async ({
  page,
  request,
}) => {
  await page.goto('/')
  await openAppearance(page)
  await page.getByRole('button', { name: '羊羊得意' }).click()
  await expect(page.locator('.sidebar-art')).toHaveCSS('background-image', /ram.svg/)
  await expect(page.getByRole('button', { name: '删除', exact: true })).toHaveCount(0)
  await page.getByRole('button', { name: '复制为我的主题' }).click()
  const name = '测试主题' + randomUUID().slice(0, 6)
  await page.getByLabel('主题名称').fill(name)
  await page.locator('input[type=color]').first().fill('#117755')
  await page.locator('input[type=file]').setInputFiles({
    name: 'cloud.svg',
    mimeType: 'image/svg+xml',
    buffer: Buffer.from(
      '<svg xmlns="http://www.w3.org/2000/svg" width="12" height="12"><circle r="5" cx="6" cy="6"/></svg>',
    ),
  })
  await expect(page.locator('.sidebar-art')).toHaveCSS('background-image', /data:image\/png/)
  await page.getByRole('button', { name: '深色', exact: true }).click()
  await expect(page.getByLabel('主色色值')).toHaveValue('#EEC67B')
  await page.getByLabel('主色色值').fill('#987654')
  await page.getByLabel('主色色值').press('Enter')
  await page.locator('input[type=file]').setInputFiles('public/icons/connector-ones.png')
  await expect(page.locator('.sidebar-art')).toHaveCSS('background-image', /data:image\/png/)
  await page.getByRole('button', { name: '浅色', exact: true }).click()
  await page.getByRole('button', { name: '保存主题' }).click()
  await expect(page.getByRole('button', { name })).toHaveAttribute('aria-pressed', 'true')
  await page.reload()
  await expect(page.locator('.rein-logo g')).toHaveCSS('stroke', 'rgb(17, 119, 85)')
  await openAppearance(page)
  await page.getByRole('button', { name: '删除', exact: true }).click()
  await page.getByRole('button', { name: '确认删除' }).click()
  await expect(page.getByRole('button', { name })).toHaveCount(0)
  expect(JSON.stringify(await (await request.get('/api/themes')).json())).not.toContain(name)
  expect((await request.delete('/api/themes/rein')).ok()).toBe(false)
})

test('account menu spans the footer and classic light keeps subtle selection colors', async ({
  page,
}) => {
  await page.goto('/')
  await page.getByRole('button', { name: '个人菜单' }).click()
  const row = page.locator('.account-row')
  const menu = page.locator('.account-menu')
  await expect(menu).toBeVisible()
  await expect
    .poll(async () => {
      const bounds = await menu.boundingBox()
      return [bounds?.x, bounds?.width]
    })
    .toEqual(
      await row.evaluate((el) => {
        const { x, width } = el.getBoundingClientRect()
        return [x, width]
      }),
    )
  await page.getByRole('menuitem', { name: '设置', exact: true }).click()
  await page.getByRole('button', { name: '外观', exact: true }).click()
  await page.getByRole('button', { name: '经典黑白', exact: true }).click()
  const light = page.getByRole('button', { name: '浅色', exact: true })
  await light.click()
  await page.mouse.move(0, 0)
  await expect(light).toHaveCSS('background-color', 'rgb(24, 24, 24)')
  await expect(light).toHaveCSS('color', 'rgb(255, 255, 255)')
  const root = page.locator('html')
  await expect(root).toHaveCSS('--sidebar-accent', '#e1e1e1')
  await expect(root).toHaveCSS('--selected', '#efefef')
})
