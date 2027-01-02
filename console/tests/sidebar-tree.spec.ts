import { randomUUID } from 'node:crypto'
import { expect, test } from '@playwright/test'
import { themeColor, createProject, expandProject } from './resources'

test('sidebar tree keeps full-width MUI selection across requirement and Spec chats', async ({
  page,
  request,
}) => {
  const requirement = { id: randomUUID(), title: '消息通知', description: '' }
  const project = {
    id: randomUUID(),
    name: '项目树 ' + randomUUID().slice(0, 6),
    directories: [],
    preferred_directory: null,
    requirements: [requirement],
  }
  await createProject(request, project)
  for (const title of ['通知设置', '长标题的 Spec 用于检查操作按钮是否会遮挡文字']) {
    const response = await request.post('/api/specs', {
      data: { requirement_id: requirement.id, title, description: '' },
    })
    expect(response.ok()).toBe(true)
  }
  await page.goto('/')
  await expandProject(page, project.name)
  const list = page.getByRole('region', { name: '项目列表' })
  const row = list.getByRole('button', { name: requirement.title, exact: true })
  const spec = list.getByRole('button', { name: '打开 Spec 通知设置', exact: true })
  await row.click()
  await expect(row).toHaveAttribute('aria-pressed', 'true')
  await expect(spec).toBeVisible()
  const bounds = (await list.boundingBox())!
  for (const item of await list.locator('.MuiListItemButton-root').all()) {
    const box = (await item.boundingBox())!
    expect(box.x).toBe(bounds.x)
    expect(box.width).toBe(await list.evaluate((el) => el.clientWidth))
    expect(box.height).toBe(32)
  }
  await page.mouse.move(600, 500)
  await expect(row).toHaveCSS('background-color', await themeColor(page, 'sidebar-accent'))
  await spec.click({ position: { x: 8, y: 16 } })
  await page.mouse.move(600, 500)
  await expect(row).toHaveAttribute('aria-pressed', 'false')
  await expect(spec).toHaveAttribute('aria-pressed', 'true')
  await expect(spec).toHaveCSS('background-color', await themeColor(page, 'sidebar-accent'))
  await expect(spec).toHaveCSS('color', await themeColor(page, 'sidebar-active'))
  await page
    .locator('.sidebar')
    .screenshot({ path: 'test-results/sidebar-tree.png', animations: 'disabled' })
  const longSpec = list.getByRole('button', { name: /^打开 Spec 长标题/ })
  const title = longSpec.locator('.nav-text')
  const idleWidth = (await title.boundingBox())!.width
  for (const button of [
    list.getByRole('button', { name: '收起项目 ' + project.name }),
    row,
    longSpec,
  ]) {
    const actions = button.locator('..').locator('.MuiIconButton-root')
    await expect(button).toHaveCSS('padding-right', '8px')
    for (const action of await actions.all()) {
      await expect(action).toHaveCSS('opacity', '0')
      await expect(action).toHaveCSS('pointer-events', 'none')
    }
    await button.hover()
    for (const action of await actions.all()) {
      await expect(action).toHaveCSS('opacity', '0.6')
      await expect(action).toHaveCSS('pointer-events', 'auto')
    }
    if (button === longSpec) expect((await title.boundingBox())!.width).toBeLessThan(idleWidth)
    await page.mouse.move(600, 500)
    await expect(button).toHaveCSS('padding-right', '8px')
  }
  await row.focus()
  await page.keyboard.press('Tab')
  const edit = list.getByRole('button', { name: '编辑需求 消息通知' })
  await expect(edit).toBeFocused()
  await expect(edit).toHaveCSS('opacity', '1')
  await page.keyboard.press('Shift+Tab')
  await page.keyboard.press('Enter')
  await expect(spec).toHaveAttribute('aria-pressed', 'false')
  await expect(row).toHaveAttribute('aria-pressed', 'true')
})

test('row hover alone reveals actions and only clipped titles get a tooltip', async ({
  page,
  request,
}) => {
  const suffix = '超过侧栏可用宽度时悬停应显示完整标题'
  const requirement = { id: randomUUID(), title: '需求' + suffix, description: '' }
  const project = {
    id: randomUUID(),
    name: '项目' + suffix + randomUUID().slice(0, 4),
    directories: [],
    preferred_directory: null,
    requirements: [requirement],
  }
  await createProject(request, project)
  const specTitle = 'Spec ' + suffix
  for (const title of [specTitle, '短标题']) {
    const result = await request.post('/api/specs', {
      data: { requirement_id: requirement.id, title, description: '' },
    })
    expect(result.ok()).toBeTruthy()
  }
  await page.goto('/')
  await expandProject(page, project.name)
  const tree = page.locator(`[data-project-id="${project.id}"]`)
  await page.mouse.move(600, 450)
  for (const text of [project.name, requirement.title, specTitle]) {
    const label = tree.getByText(text, { exact: true })
    const row = label.locator('../..')
    const actions = row.locator('.MuiIconButton-root')
    await expect(actions.first()).toHaveCSS('opacity', '0')
    await row.hover({ position: { x: 5, y: 16 } })
    await expect(actions.first()).toHaveCSS('opacity', '0.6')
    await label.hover()
    const tooltip = page.getByRole('tooltip', { name: text, exact: true })
    await expect(tooltip).toBeVisible()
    await actions.last().hover()
    await expect(actions.last()).toHaveCSS('opacity', '1')
    await expect(tooltip).toHaveCount(0)
    await page.mouse.move(600, 450)
    await expect(actions.first()).toHaveCSS('opacity', '0')
    await expect(page.getByRole('tooltip')).toHaveCount(0)
  }
  await tree.getByText('短标题', { exact: true }).hover()
  await expect(page.getByRole('tooltip')).toHaveCount(0)
  await page.screenshot({ animations: 'disabled', path: 'test-results/short-title.png' })
  await expect(page.getByRole('tooltip')).toHaveCount(0)
})
