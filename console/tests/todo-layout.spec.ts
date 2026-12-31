import { createProject } from './resources'
import { randomUUID } from 'node:crypto'
import { expect, test } from '@playwright/test'

test('Todo settles after resizing across stacked layout breakpoints', async ({ page, request }) => {
  const errors: string[] = []
  page.on('pageerror', (error) => errors.push(error.message))
  const project = {
    id: randomUUID(),
    name: 'Todo 窄栏稳定性',
    description: '',
    directories: [],
    preferred_directory: null,
    requirements: [{ id: randomUUID(), title: '窄栏布局需求', description: '' }],
  }
  expect((await createProject(request, project)).ok()).toBeTruthy()
  for (let i = 0; i < 6; i++)
    expect(
      (
        await request.post('/api/tasks', {
          data: {
            requirement_id: project.requirements[0].id,
            title: `任务 ${i}：缩小窗口时保留完整的长标题并自动换行，不能反复刷新布局`,
            role: 'coding',
          },
        })
      ).ok(),
    ).toBeTruthy()
  await page.goto('/')
  await page.getByRole('textbox', { name: '搜索项目和需求', exact: true }).fill(project.name)
  await page.getByRole('button', { name: project.requirements[0].title, exact: true }).click()
  await expect(page.locator('.task-card')).toHaveCount(6)
  for (const width of [1600, 1400, 1200, 1199, 1100, 1000, 900, 899, 600, 390, 1600]) {
    await page.setViewportSize({ width, height: 700 })
    if (width < 900) await page.getByRole('button', { name: '任务', exact: true }).click()
    const samples = await page.locator('.task-groups').evaluate(async (board) => {
      const result = []
      for (let i = 0; i < 15; i++) {
        await new Promise(requestAnimationFrame)
        const svg = board.querySelector('svg.task-dependencies')!
        result.push([
          board.clientWidth,
          board.clientHeight,
          board.scrollWidth,
          board.scrollHeight,
          svg.getAttribute('width'),
          svg.getAttribute('height'),
        ])
      }
      return result
    })
    expect(samples.at(-1)).toEqual(samples.at(-5))
    const last = samples.at(-1)!
    expect(last[2]).toBe(last[0])
    expect(last[3]).toBe(last[1])
    if (width === 1200 || width === 390)
      await page.screenshot({
        path: `test-results/todo-layout-${width}.png`,
        animations: 'disabled',
      })
  }
  expect(errors).toEqual([])
})

test('Task card supports hover-only actions, copy-ID on type icon, inline expand, and blur-preserving group search', async ({
  page,
  request,
}) => {
  const project = {
    id: randomUUID(),
    name: '卡片交互验证',
    description: '',
    directories: [],
    preferred_directory: null,
    requirements: [{ id: randomUUID(), title: '紧凑卡片需求', description: '' }],
  }
  expect((await createProject(request, project)).ok()).toBeTruthy()
  const titles = [
    '制作 Agent Inbox HTML Demo',
    '@Peter 创建个测试任务来测试@制作 Agent Inbox HTML Demo',
    '交付 A · 极简清单',
  ]
  for (const title of titles) {
    expect(
      (
        await request.post('/api/tasks', {
          data: {
            requirement_id: project.requirements[0].id,
            title,
            role: 'coding',
          },
        })
      ).ok(),
    ).toBeTruthy()
  }

  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto('/')
  await page.getByRole('textbox', { name: '搜索项目和需求', exact: true }).fill(project.name)
  await page.getByRole('button', { name: project.requirements[0].title, exact: true }).click()

  const cards = page.locator('.task-group-todo .task-card')
  await expect(cards).toHaveCount(3)

  const firstCard = cards.nth(0)
  const secondCard = cards.nth(1)

  // Strictly one expand icon per card, hidden at rest on Row 2 and shown on hover.
  await expect(firstCard.locator('.task-card-expand-btn')).toHaveCount(1)
  await expect(firstCard.locator('.task-card-actions')).toHaveCSS('opacity', '0')
  await firstCard.hover()
  await expect(firstCard.locator('.task-card-actions')).toHaveCSS('opacity', '1')

  // Clicking Row 1 type icon copies the task ID without opening task detail.
  const copy = firstCard.locator('.task-card-type-btn')
  const id = (await copy.getAttribute('aria-label'))!.split(' ').at(-1)!
  await copy.click()
  await expect(page.getByRole('alert')).toContainText(id)
  await expect(page.locator('.task-detail')).toHaveCount(0)

  // Inline expand pushes the next card downward in place.
  const beforeSecondBox = await secondCard.boundingBox()
  await firstCard.locator('.task-card-expand-btn').click()
  await expect(firstCard.locator('.task-card-drawer')).toBeVisible()
  await expect(firstCard.locator('.task-card-drawer')).toContainText('运行时间')
  await expect(firstCard.locator('.task-card-drawer')).toContainText('直接任务')
  const afterSecondBox = await secondCard.boundingBox()
  expect(afterSecondBox!.y).toBeGreaterThan(beforeSecondBox!.y + 40)

  // Group header search expands on click, filters on Enter, collapses on blur while keeping value.
  const todoGroup = page.locator('.task-group-todo')
  const searchBtn = todoGroup.getByRole('button', { name: '搜索待开始任务', exact: true })
  const searchWrap = todoGroup.locator('.group-search-inline')
  const searchInput = todoGroup.getByRole('textbox', { name: '搜索待开始任务名称', exact: true })

  await expect(searchWrap).not.toHaveClass(/is-open/)
  await searchBtn.click()
  await expect(searchWrap).toHaveClass(/is-open/)
  await expect(searchInput).toBeFocused()

  await searchInput.fill('极简清单')
  await searchInput.press('Enter')
  await expect(cards).toHaveCount(1)
  await expect(cards.first()).toContainText('交付 A · 极简清单')

  // Blur collapses the input while preserving both typed text and active filter.
  await page.locator('.task-panel .panel-header h2').click()
  await expect(searchWrap).not.toHaveClass(/is-open/)
  await expect(cards).toHaveCount(1)
  await expect(todoGroup.locator('.group-search-chip')).toContainText('极简清单')

  // Re-opening search keeps the value intact in the input.
  await searchBtn.click()
  await expect(searchWrap).toHaveClass(/is-open/)
  await expect(searchInput).toHaveValue('极简清单')

  // Escape clears and restores all tasks.
  await searchInput.press('Escape')
  await expect(searchWrap).not.toHaveClass(/is-open/)
  await expect(cards).toHaveCount(3)
})
