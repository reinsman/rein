import { expect, test, type Page } from '@playwright/test'
import { randomUUID } from 'node:crypto'
import { createProject, expandProject } from './resources'

async function start(page: Page, desktop = false) {
  if (desktop) await page.addInitScript('window.__REIN_MACOS__ = true')
  await page.goto('/')
  await expect(page.locator('.app-shell')).toBeVisible()
}
async function closeDialog(page: Page) {
  await page.keyboard.press('Escape')
  await expect(page.getByRole('dialog')).toHaveCount(0)
}
test('desktop keyboard settings, recording, persistence and reset', async ({ page }) => {
  await start(page, true)
  const button = (name: string) => page.getByRole('button', { name, exact: true })
  await page.keyboard.press('Meta+,')
  await expect(page.getByRole('heading', { name: '通用' })).toBeVisible()
  await closeDialog(page)
  await page.keyboard.press('Meta+/')
  const rows = page.locator('.shortcut-row')
  await expect(rows).toHaveCount(17)
  await page.screenshot({ animations: 'disabled', path: 'test-results/keys.png' })
  const search = page.getByRole('searchbox')
  await search.fill('cmd+k')
  await expect(rows).toHaveCount(1)
  await search.fill('无结果')
  await button('清空筛选').click()
  const tabs = page.getByRole('tablist', { name: '快捷键分类' })
  await expect(tabs.getByRole('tab')).toHaveText([
    '全部17',
    '工作台6',
    '项目与需求3',
    '快速搜索3',
    '消息与提及5',
  ])
  await expect(page.locator('.shortcut-search')).toHaveCSS('width', '180px')
  await expect(page.locator('.shortcut-list h3')).toHaveCount(4)
  const workspace = tabs.getByRole('tab', { name: /工作台/ })
  await workspace.click()
  await expect(workspace).toHaveAttribute('aria-selected', 'true')
  await expect(page.locator('.shortcut-list h3')).toHaveCount(0)
  await search.fill('新建')
  await expect(rows).toHaveCount(0)
  await expect(tabs.getByRole('tab', { name: /项目与需求/ })).toHaveText('项目与需求2')
  await button('清空搜索').click()
  await expect(search).toBeFocused()
  await expect(rows).toHaveCount(6)
  await button('修改显示或隐藏侧栏快捷键').click()
  await page.keyboard.press('Meta+k')
  await expect(page.getByText(/此组合已用于/)).toBeVisible()
  await expect(button('保存')).toBeDisabled()
  await expect(page.getByRole('dialog')).toHaveCount(1)
  await page.keyboard.press('Escape')
  await expect(button('修改显示或隐藏侧栏快捷键')).toBeFocused()
  await button('修改快速搜索快捷键').click()
  await page.keyboard.press('Meta+j')
  await button('保存').click()
  await page.reload()
  await expect(page.locator('.app-shell')).toBeVisible()
  await page.keyboard.press('Meta+k')
  await expect(page.getByRole('dialog')).toHaveCount(0)
  await page.keyboard.press('Meta+j')
  await expect(page.getByRole('textbox', { name: '搜索项目和需求' })).toBeFocused()
  await page.keyboard.press('Meta+j')
  await expect(page.getByRole('dialog')).toHaveCount(0)
  await page.keyboard.press('Meta+/')
  await button('修改快速搜索快捷键').click()
  await button('恢复默认').click()
  await button('保存').click()
  await expect(button('修改快速搜索快捷键')).toBeFocused()
  await expect(rows.first().locator('kbd').last()).toHaveText('K')
  await button('修改快速搜索快捷键').click()
  await button('清除绑定').click()
  await button('保存').click()
  await expect(page.getByText('未绑定')).toBeVisible()
  await button('恢复默认快捷键').click()
  await button('确认恢复').click()
  await expect(button('确认恢复')).toHaveCount(0)
  await expect(page.getByText('未绑定')).toHaveCount(0)
  await closeDialog(page)
  await page.keyboard.press('Meta+k')
  await expect(page.getByRole('textbox', { name: '搜索项目和需求' })).toBeFocused()
})
test('web shortcuts respect context, text editing and composition', async ({ page, request }) => {
  const requirement = { id: randomUUID(), title: '快捷键测试需求', description: '' }
  const project = {
    id: randomUUID(),
    name: '快捷键项目-' + randomUUID(),
    directories: [],
    preferred_directory: null,
    requirements: [requirement],
  }
  await createProject(request, project)
  await start(page)
  await page.keyboard.press('Control+/')
  await expect(page.locator('.shortcut-row')).toHaveCount(16)
  await expect(page.locator('.shortcut-row').filter({ hasText: '发送消息' })).toHaveCount(0)
  await closeDialog(page)
  await page.keyboard.press('Control+Backslash')
  await expect(page.locator('.sidebar-rail')).toBeVisible()
  await page.keyboard.press('Control+Backslash')
  await expandProject(page, project.name)
  const row = page.getByRole('button', { name: requirement.title, exact: true })
  await row.click()
  await row.focus()
  await row.dispatchEvent('keydown', { key: 's', ctrlKey: true, shiftKey: true, isComposing: true })
  await page.keyboard.type('csi')
  await page.keyboard.press('Control+c')
  await expect(row).toBeFocused()
  await expect(page.getByRole('dialog')).toHaveCount(0)
  await page.keyboard.press('Control+Shift+c')
  await expect(page.getByText('需求名称', { exact: true })).toBeVisible()
  await closeDialog(page)
  await row.focus()
  await page.keyboard.press('Control+Shift+s')
  await expect(page.getByText('Spec 名称', { exact: true })).toBeVisible()
  await closeDialog(page)
  await row.focus()
  await page.keyboard.press('Control+l')
  const input = page.getByRole('textbox', { name: '发送消息', exact: true })
  await expect(input).toBeFocused()
  await page.keyboard.type('csi')
  await expect(input).toContainText('csi')
  await page.keyboard.press('Control+BracketLeft')
  await expect(input).toHaveCount(0)
  await page.keyboard.press('Control+BracketRight')
  await expect(input).toContainText('csi')
  for (const key of ['c', 'C', 's', 'S']) {
    await row.dispatchEvent('keydown', { key, metaKey: true, shiftKey: true })
    await expect(
      page.getByText(key.toLowerCase() === 'c' ? '需求名称' : 'Spec 名称', { exact: true }),
    ).toBeVisible()
    await closeDialog(page)
  }
  for (const key of ['l', 'L']) {
    await row.focus()
    await row.dispatchEvent('keydown', { key, metaKey: true })
    await expect(input).toBeFocused()
  }
  await expect(page.getByRole('dialog')).toHaveCount(0)
})
test('narrow settings fit and local storage failure is visible', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 680 })
  await page.addInitScript(() => {
    const save = Storage.prototype.setItem
    Storage.prototype.setItem = function (k, v) {
      if (k === 'rein.shortcuts') throw Error()
      save.call(this, k, v)
    }
  })
  await start(page)
  await page.keyboard.press('Control+/')
  const tabs = page.getByRole('tablist', { name: '快捷键分类' })
  const first = tabs.getByRole('tab', { name: /全部/ })
  await expect(first).toHaveAttribute('aria-selected', 'true')
  const searchBox = (await page.getByRole('searchbox').boundingBox())!
  expect(searchBox.y + searchBox.height).toBeLessThan((await tabs.boundingBox())!.y)
  await first.press('End')
  const last = tabs.getByRole('tab', { name: /消息与提及/ })
  await expect(last).toBeFocused()
  await last.press('Enter')
  await expect(last).toBeInViewport()
  await expect(page.locator('.shortcut-row')).toHaveCount(5)
  await last.press('Home')
  await first.press('Enter')
  await expect(first).toHaveAttribute('aria-selected', 'true')
  await page.getByRole('button', { name: '修改快速搜索快捷键' }).click()
  await page.keyboard.press('Control+Shift+j')
  await page.screenshot({ animations: 'disabled', path: 'test-results/keys-mobile.png' })
  const list = page.locator('.shortcut-list')
  expect(await list.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true)
  await page.getByRole('button', { name: '保存', exact: true }).click()
  await expect(page.getByText(/快捷键仅本次有效/)).toBeVisible()
})

test('send preference stays in General and survives shortcut reset', async ({ page }) => {
  await start(page, true)
  await page.keyboard.press('Meta+/')
  const nav = page.getByRole('navigation', { name: '配置分类' })
  await nav.getByRole('button', { name: '通用' }).click()
  await page.getByRole('combobox', { name: '发送消息方式' }).click()
  await page.getByRole('option', { name: 'Ctrl / ⌘ + Enter 发送' }).click()
  await page
    .getByRole('navigation', { name: '配置分类' })
    .getByRole('button', { name: '快捷键' })
    .click()
  const send = page.locator('.shortcut-row').filter({ hasText: '发送消息' })
  await expect(send).toHaveCount(0)
  await page.getByRole('button', { name: '恢复默认快捷键' }).click()
  await page.getByRole('button', { name: '确认恢复' }).click()
  await expect(page.getByRole('button', { name: '确认恢复' })).toHaveCount(0)
  await expect(send).toHaveCount(0)
  await nav.getByRole('button', { name: '通用' }).click()
  await expect(page.getByRole('combobox', { name: '发送消息方式' })).toContainText(
    'Ctrl / ⌘ + Enter',
  )
})
test('desktop navigation uses the title bar history and updated defaults', async ({ page }) => {
  await start(page, true)
  const bar = page.locator('.desktop-titlebar')
  await page.getByRole('button', { name: '与pi对话', exact: true }).click()
  await page.keyboard.press('Meta+BracketLeft')
  await expect(bar).toHaveText('Rein')
  await page.keyboard.press('Meta+BracketRight')
  await expect(bar).toContainText('pi')
  await bar.getByRole('button', { name: '后退' }).click()
  await page.keyboard.press('Meta+BracketRight')
  await expect(bar).toContainText('pi')
  await page.keyboard.press('Meta+/')
  const keys = (label: string) =>
    page.locator('.shortcut-row').filter({ hasText: label }).locator('kbd')
  await expect(keys('后退')).toHaveText(['⌘', '['])
  await expect(keys('前进')).toHaveText(['⌘', ']'])
  await expect(keys('新建需求')).toHaveText(['⌘', '⇧', 'C'])
  await expect(keys('新建 Spec')).toHaveText(['⌘', '⇧', 'S'])
  await expect(keys('聚焦消息输入框')).toHaveText(['⌘', 'L'])
  await page.getByRole('searchbox').fill('Shift+Cmd+c')
  await expect(page.locator('.shortcut-row')).toHaveCount(1)
})
test('migrate old defaults while retaining custom bindings and unbound keys', async ({ page }) => {
  await page.addInitScript(() =>
    localStorage.setItem(
      'rein.shortcuts',
      JSON.stringify({
        search: 'Mod+j',
        sidebar: 'Mod+[',
        requirement: 'C',
        spec: '',
        focus: 'I',
      }),
    ),
  )
  await start(page, true)
  await page.keyboard.press('Meta+/')
  const row = (label: string) => page.locator('.shortcut-row').filter({ hasText: label })
  await expect(row('新建需求').locator('kbd')).toHaveText(['⌘', '⇧', 'C'])
  await expect(row('新建 Spec')).toContainText('未绑定')
  await expect(row('聚焦消息输入框').locator('kbd')).toHaveText(['⌘', 'L'])
  await expect(row('后退')).toContainText('未绑定')
  await expect(row('显示或隐藏侧栏').locator('kbd')).toHaveText(['⌘', '['])
  await closeDialog(page)
  for (const key of ['J', 'j']) {
    await page.locator('body').dispatchEvent('keydown', { key, metaKey: true })
    await expect(page.getByRole('textbox', { name: '搜索项目和需求' })).toBeFocused()
    await closeDialog(page)
  }
})

test('browser conflicts explain the action without blocking a custom binding', async ({ page }) => {
  await start(page)
  await page.keyboard.press('Control+/')
  const row = (label: string) => page.locator('.shortcut-row').filter({ hasText: label })
  await expect(row('显示或隐藏侧栏').locator('.shortcut-warning')).toHaveCount(0)
  for (const [label, action] of [
    ['聚焦消息输入框', '地址栏'],
    ['新建需求', '检查网页元素'],
    ['新建 Spec', '截图'],
  ]) {
    await expect(row(label).locator('.shortcut-warning')).toHaveAttribute(
      'aria-label',
      new RegExp(action),
    )
  }
  await row('聚焦消息输入框').locator('.shortcut-warning').hover()
  await expect(page.getByRole('tooltip')).toContainText('聚焦地址栏')
  await page.getByRole('button', { name: '修改快速搜索快捷键' }).click()
  await page.keyboard.press('Control+f')
  await expect(page.locator('.shortcut-edit [role="status"]')).toContainText('查找页面内容')
  await page.getByRole('button', { name: '保存', exact: true }).click()
  await expect(row('快速搜索').locator('.shortcut-warning')).toHaveAttribute(
    'aria-label',
    /查找页面内容/,
  )
})

test('native actions respect dialogs and recording, and bindings sync after changes', async ({
  page,
}) => {
  await page.addInitScript(
    `window.__REIN_SYNC_SHORTCUTS__ = async keys => document.body.dataset.search = keys.search`,
  )
  await start(page, true)
  const fire = (detail: string) =>
    page.evaluate((detail) => {
      window.dispatchEvent(new CustomEvent('rein:shortcut', { detail }))
    }, detail)
  await expect(page.locator('body')).toHaveAttribute('data-search', 'Mod+K')
  await fire('shortcuts')
  await expect(page.locator('.shortcut-row')).toHaveCount(17)
  await expect(page.locator('.shortcut-warning')).toHaveCount(0)
  await page.getByRole('button', { name: '修改快速搜索快捷键' }).click()
  await fire('focus')
  await expect(page.getByText(/此组合已用于「聚焦消息输入框」/)).toBeVisible()
  await page.keyboard.press('Meta+j')
  await page.getByRole('button', { name: '保存', exact: true }).click()
  await expect(page.locator('body')).toHaveAttribute('data-search', 'Mod+J')
  await fire('search')
  await expect(page.locator('.shortcut-row')).toHaveCount(17)
  await page.getByRole('button', { name: '修改快速搜索快捷键' }).click()
  await page.getByRole('button', { name: '清除绑定' }).click()
  await page.getByRole('button', { name: '保存', exact: true }).click()
  await expect(page.locator('body')).toHaveAttribute('data-search', '')
  await page.getByRole('button', { name: '恢复默认快捷键' }).click()
  const confirmReset = page.getByRole('button', { name: '确认恢复' })
  await confirmReset.click()
  await expect(confirmReset).toHaveCount(0)
  await expect(page.locator('body')).toHaveAttribute('data-search', 'Mod+K')
  await closeDialog(page)
  await fire('search')
  await expect(page.getByRole('textbox', { name: '搜索项目和需求' })).toBeFocused()
  await fire('search')
  await expect(page.getByRole('dialog')).toHaveCount(0)
})
