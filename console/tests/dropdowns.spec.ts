import { test, expect } from '@playwright/test'
import { randomUUID } from 'node:crypto'
import { createProject, expandProject } from './resources'

test('browser uses category tabs for shortcuts and a themed task type menu', async ({
  page,
  request,
}) => {
  const requirement = { id: randomUUID(), title: '下拉菜单测试', description: '' }
  const project = {
    id: randomUUID(),
    name: '菜单测试-' + randomUUID(),
    directories: [],
    preferred_directory: null,
    requirements: [requirement],
  }
  await createProject(request, project)
  await page.goto('/')
  await page.getByRole('button', { name: '个人菜单' }).click()
  await page.getByRole('menuitem', { name: '设置', exact: true }).click()
  await page
    .getByRole('navigation', { name: '配置分类' })
    .getByRole('button', { name: '快捷键' })
    .click()
  const category = page.getByRole('tab', { name: /项目与需求/ })
  await category.click()
  await expect(category).toHaveAttribute('aria-selected', 'true')
  await expect(page.locator('.shortcut-row')).toHaveCount(3)
  await page.getByRole('button', { name: '关闭配置' }).click()
  await expandProject(page, project.name)
  await page.getByRole('button', { name: requirement.title, exact: true }).click()
  await page.getByRole('button', { name: '在待开始中新建任务' }).click()
  const role = page.getByRole('combobox', { name: '任务类型' })
  await role.click()
  await page.getByRole('option', { name: /Review/ }).click()
  await expect(role).toHaveText('Review · 验证任务')
  await expect(page.locator('select,datalist')).toHaveCount(0)
})

test('editable Agent defaults support discovered choices and custom IDs', async ({ page }) => {
  const data = {
    builtin_types: ['codex'],
    defaults: {},
    configured_agents: {},
    discovered_options: {
      codex: {
        models: [
          { name: 'First model', value: 'model1' },
          { name: 'Next model', value: 'model2' },
        ],
        thought_levels: [{ name: 'High', value: 'high' }],
        modes: [],
      },
    },
  }
  await page.route('**/api/agent-type-defaults', async (route) => {
    await route.fulfill({ json: data })
  })
  await page.goto('/')
  await page.getByRole('button', { name: '个人菜单' }).click()
  await page.getByRole('menuitem', { name: '设置', exact: true }).click()
  await page
    .getByRole('navigation', { name: '配置分类' })
    .getByRole('button', { name: 'Agent 配置' })
    .click()
  await page.getByRole('tab', { name: /Codex/ }).click()
  const model = page.getByRole('combobox', { name: 'Codex 默认模型' })
  await model.click()
  await page.getByRole('option', { name: /First model/ }).click()
  await expect(model).toHaveValue('model1')
  await model.press('ArrowDown')
  await page.getByRole('option', { name: /Next model/ }).click()
  await expect(model).toHaveValue('model2')
  await model.fill('manual-model')
  await model.press('Tab')
  const effort = page.getByRole('combobox', { name: 'Codex 默认思考强度' })
  await expect(effort).toBeFocused()
  await page.getByRole('option', { name: /High/ }).click()
  await expect(effort).toHaveValue('high')
  await expect(model).toHaveValue('manual-model')
  await expect(page.locator('select,datalist')).toHaveCount(0)
  const saved = page.waitForRequest(
    (r) => r.url().endsWith('/api/agent-type-defaults') && r.method() === 'PUT',
  )
  await page.getByRole('button', { name: '保存配置', exact: true }).click()
  expect((await saved).postDataJSON().defaults.codex).toMatchObject({
    model: 'manual-model',
    reasoning_effort: 'high',
  })
})

test('standalone thinking selector shows grouped options in a themed popup', async ({ page }) => {
  await page.route('**/api/agents/pi/capabilities', async (route) => {
    const data = await (await route.fetch()).json()
    data.capabilities = { known: true }
    data.stale = false
    data.baseline = {}
    data.config_options = [
      {
        id: 'effort',
        category: 'thought_level',
        type: 'select',
        name: 'Thought',
        currentValue: 'low',
        options: [
          {
            group: 'level',
            name: 'Levels',
            options: [
              { name: 'Thinking: Low', value: 'low' },
              { name: 'Thinking: High', value: 'high' },
            ],
          },
        ],
      },
    ]
    await route.fulfill({ json: data })
  })
  await page.goto('/')
  await page.getByRole('button', { name: '与pi对话', exact: true }).click()
  const control = page.getByRole('combobox', { name: '思考强度' })
  await control.click()
  await expect(page.getByRole('listbox')).toContainText('Levels')
  await page.getByRole('option', { name: 'High', exact: true }).click()
  await expect(control).toHaveText('High')
})
