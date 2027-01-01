import { expect, test } from '@playwright/test'

test('desktop CLI settings manage the bundled command', async ({ page }) => {
  await page.addInitScript(`
    window.__REIN_MACOS__ = true
    let state = 'installed'
    window.__REIN_CLI_LINK__ = async action => {
      if (action === 'uninstall') state = 'missing'
      if (action === 'install' || action === 'reinstall') state = 'installed'
      return { status: state, readOnly: false, target: null }
    }
  `)
  await page.goto('/')
  await expect(page.locator('.app-shell')).toBeVisible()
  await page.keyboard.press('Meta+,')
  const button = (name: string) => page.getByRole('button', { name, exact: true })
  await button('命令行工具').click()
  await expect(page.getByText('/usr/local/bin/rein')).toBeVisible()
  await expect(page.getByText('已安装 ✓')).toBeVisible()
  await button('重新安装').click()
  await button('卸载').click()
  await expect(page.getByText('未安装', { exact: true })).toBeVisible()
  await button('安装').click()
  await expect(page.getByText('已安装 ✓')).toBeVisible()
})

test('desktop CLI settings protect an existing command', async ({ page }) => {
  await page.addInitScript(`
    window.__REIN_MACOS__ = true
    window.__REIN_CLI_LINK__ = async () => ({ status: 'conflict', readOnly: false, target: null })
  `)
  await page.goto('/')
  await expect(page.locator('.app-shell')).toBeVisible()
  await page.keyboard.press('Meta+,')
  await page.getByRole('button', { name: '命令行工具' }).click()
  await expect(page.getByText(/已有其他文件或链接/)).toBeVisible()
  await expect(page.getByRole('button', { name: /安装|卸载/ })).toHaveCount(0)
})

test('CLI settings show link targets in read-only mode', async ({ page }) => {
  await page.addInitScript(`
    window.__REIN_MACOS__ = true
    window.__REIN_CLI_LINK__ = async action => {
      if (action !== 'status') throw Error('unexpected write')
      return { status: 'broken', readOnly: true, target: '/tmp/missing/rein' }
    }
  `)
  await page.goto('/')
  await expect(page.locator('.app-shell')).toBeVisible()
  await page.keyboard.press('Meta+,')
  await page.getByRole('button', { name: '命令行工具' }).click()
  await expect(
    page.locator('.setting-row').filter({ hasText: 'rein CLI' }).getByRole('status'),
  ).toHaveText('链接已失效')
  await expect(page.getByText('/tmp/missing/rein')).toBeVisible()
  await page.getByRole('button', { name: '重新检查' }).click()
  await expect(page.getByText(/只读/)).toBeVisible()
  await expect(page.getByRole('button', { name: /安装|卸载/ })).toHaveCount(0)
})

test('copy the actual daemon address independently of the desktop origin', async ({
  page,
  context,
}) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write'])
  await page.addInitScript(`
    window.__REIN_MACOS__ = true
    window.__REIN_CLI_LINK__ = async () => ({ status: 'missing', readOnly: true, target: null })
  `)
  const url = 'http://127.0.0.1:62683'
  let online = true
  await page.route('**/api/daemon', (route) =>
    online
      ? route.fulfill({ json: { type: 'status', pid: 123, console_url: url } })
      : route.abort(),
  )
  await page.goto('/')
  await expect(page.locator('.app-shell')).toBeVisible()
  await page.keyboard.press('Meta+,')
  await page.getByRole('button', { name: '命令行工具' }).click()
  await expect(page.getByText('运行中', { exact: true })).toBeVisible()
  await expect(page.getByText(url)).toBeVisible()
  await page.getByRole('button', { name: '复制地址' }).click()
  await expect(page.getByRole('button', { name: '已复制' })).toBeVisible()
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(url)
  online = false
  await expect(page.getByText('无法连接', { exact: true })).toBeVisible({ timeout: 8000 })
  await expect(page.getByText(url)).toHaveCount(0)
})
