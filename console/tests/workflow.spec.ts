import { themeColor, createProject, expandProject } from './resources'
import { randomUUID } from 'node:crypto'
import { createServer } from 'node:http'
import { once } from 'node:events'
import { existsSync, mkdirSync, readFileSync, symlinkSync, writeFileSync, unlinkSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { expect, test, type APIRequestContext, type Locator, type Page } from '@playwright/test'

async function chooseSetting(page: Page, name: string, option: string) {
  await page.getByRole('combobox', { name, exact: true }).click()
  await page.getByRole('option', { name: option, exact: true }).click()
}

async function projectWithSpec(request: APIRequestContext, name: string) {
  const { agents } = await (await request.get('/api/agents')).json()
  const directory = agents.find((agent: { name: string }) => agent.name === 'pi').directory
  const requirement = { id: randomUUID(), title: `${name}需求`, description: '' }
  const project = {
    id: randomUUID(),
    name,
    description: '',
    directories: [directory],
    preferred_directory: directory,
    requirements: [requirement],
  }
  expect((await createProject(request, project)).ok()).toBeTruthy()
  await request.post('/api/agents/roles', {
    data: { main_agent: 'pi', coding_agents: ['pi'], review_agents: ['codex'], automatic: false },
  })
  return { project, requirement }
}
async function select(page: Page, project: string, requirement: string) {
  await page.goto('/')
  await expandProject(page, project)
  await page.getByRole('button', { name: requirement, exact: true }).click()
}
async function replaceMarkdown(page: Page, editor: Locator, content: string) {
  await editor.press('ControlOrMeta+a')
  await editor.press('Backspace')
  await page.keyboard.insertText(content)
}
async function expectStatusNextToTitle(node: Locator) {
  await expect
    .poll(() =>
      node.evaluate((element) => {
        const title = element.querySelector('.nav-text')!.getBoundingClientRect()
        const status = element.querySelector('.node-status')!.getBoundingClientRect()
        const gap = status.left - title.right
        return gap >= 0 && gap <= 12
      }),
    )
    .toBe(true)
}

test('chat previews workspace files and clears an at-mention only after it is visible', async ({
  browser,
  page,
  request,
}) => {
  const errors: string[] = []
  page.on('pageerror', (error) => errors.push(error.message))
  const { project, requirement } = await projectWithSpec(request, '聊天引用')
  const directory = join(project.preferred_directory, 'src')
  mkdirSync(directory, { recursive: true })
  writeFileSync(join(directory, 'preview.txt'), '第一行\n<script>plain text</script>\n第三行')
  const outside = join(dirname(project.preferred_directory), 'secret-outside.txt')
  writeFileSync(outside, 'outside content')
  symlinkSync(outside, join(directory, 'linked.txt'))
  await select(page, project.name, requirement.title)
  await page.getByRole('button', { name: '与codex对话', exact: true }).click()
  const node = page.getByRole('button', { name: requirement.title, exact: true })
  const unread = node.locator('.node-mention')

  const response = await request.post(`/api/requirements/${requirement.id}/chat`, {
    data: {
      parts: [
        { type: 'mention', agent_id: 'pi' },
        { type: 'text', text: 'fixture-chat-references' },
      ],
      request_id: randomUUID(),
    },
  })
  expect(response.ok()).toBe(true)
  const { message_id } = await response.json()
  let run: { run_id: string }
  await expect
    .poll(async () => {
      const history = await (await request.get(`/api/requirements/${requirement.id}/chat`)).json()
      run = history.messages.find((item: { reply_to?: string }) => item.reply_to === message_id)
        ?.record?.run
      return run?.run_id
    })
    .toBeTruthy()
  await expect(unread).toBeVisible()
  const observerContext = await browser.newContext({ baseURL: new URL(page.url()).origin })
  const observer = await observerContext.newPage()
  await observer.goto('/')
  await expandProject(observer, project.name)
  const observerUnread = observer
    .getByRole('button', { name: requirement.title, exact: true })
    .locator('.node-mention')
  await expect(observerUnread).toBeVisible()
  await page.bringToFront()
  const receiptSaved = page.waitForResponse(
    (response) =>
      response.url().endsWith(`/api/requirements/${requirement.id}/chat/mentions/read`) &&
      response.ok(),
  )
  await node.click()
  const answer = page.locator('.hub-final-answer')
  await expect(answer.locator('.chat-mention')).toHaveText(['@Haibin', '@codex'])
  const { keys } = await (await receiptSaved).json()
  expect(keys).toHaveLength(1)
  expect(
    (await (await request.get(`/api/requirements/${requirement.id}/chat/mentions`)).json())
      .read_chat_mentions,
  ).toContain(keys[0])
  await expect(unread).toHaveCount(0)
  await expect(observerUnread).toHaveCount(0)
  await observerContext.close()
  for (const author of ['user', 'agent']) {
    const id = author === 'user' ? message_id : run!.run_id
    const header = page.locator(`[data-run-anchor="${id}-${author}"] .message-author`)
    const gap = await header.evaluate((element) => {
      const name = element.firstElementChild!.getBoundingClientRect()
      const time = element.querySelector('time')!.getBoundingClientRect()
      return Math.max(name.left, time.left) - Math.min(name.right, time.right)
    })
    expect(gap).toBe(11)
  }
  await expect(answer.getByRole('link', { name: '目录外', exact: true })).toHaveCount(0)
  await expect(answer.getByText('目录外', { exact: true })).toBeVisible()
  await expect(answer.getByRole('button', { name: 'src/preview.txt:2', exact: true })).toBeVisible()
  const fileLink = answer.getByRole('button', { name: '清单', exact: true })
  await fileLink.focus()
  await fileLink.press('Enter')
  const preview = page.getByRole('dialog', { name: /src\/preview\.txt:2/ })
  await expect(preview.locator('mark')).toHaveText('<script>plain text</script>')
  await expect(preview.locator('script')).toHaveCount(0)
  await preview.getByRole('button', { name: '关闭', exact: true }).click()
  await expect(fileLink).toBeFocused()

  await answer.getByRole('button', { name: '符号链接', exact: true }).click()
  await expect(page.getByRole('dialog').getByRole('alert')).toContainText('符号链接')
  await expect(page.getByRole('dialog')).not.toContainText('outside content')
  const blocked = await request.post(`/api/runs/${run!.run_id}/file`, {
    data: { path: '../secret-outside.txt' },
  })
  expect(blocked.status()).toBe(400)
  expect(await blocked.text()).not.toContain('outside content')
  await page.reload()
  await expect(page.locator('.hub-final-answer .chat-mention')).toHaveCount(2)
  await expect(unread).toHaveCount(0)
  expect(errors).toEqual([])
})

test('legacy at-mention receipts migrate when the Console opens', async ({ page, request }) => {
  const { requirement } = await projectWithSpec(request, '迁移已读标记')
  const chat = `/api/requirements/${requirement.id}/chat`
  await request.post(chat, {
    data: {
      parts: [
        { type: 'mention', agent_id: 'pi' },
        { type: 'text', text: 'fixture-chat-references' },
      ],
      request_id: randomUUID(),
    },
  })
  let legacyKey = ''
  await expect
    .poll(async () => {
      const { mentions } = await (await request.get(chat + '/mentions')).json()
      if (mentions?.length)
        legacyKey = 'mention:' + JSON.stringify(['run', mentions[0].run_id, mentions[0].item_id])
      return legacyKey
    })
    .toBeTruthy()
  await page.goto('/')
  await page.evaluate(
    (key) => localStorage.setItem('rein.read-node-notices', JSON.stringify([key])),
    legacyKey,
  )
  await page.reload()
  await expect
    .poll(
      async () =>
        (await (await request.get(`/api/requirements/${requirement.id}/chat/mentions`)).json())
          .read_chat_mentions,
    )
    .toContain(legacyKey)
  await expect
    .poll(() => page.evaluate(() => localStorage.getItem('rein.read-node-notices')))
    .toBe('[]')
})

test('Spec build and verification use the shared queue and real handoff artifacts', async ({
  page,
  request,
}) => {
  const errors: string[] = []
  page.on('pageerror', (error) => errors.push(error.message))
  const { project, requirement } = await projectWithSpec(request, 'Spec 编排')
  await select(page, project.name, requirement.title)
  await expect(page.getByRole('button', { name: `项目知识库 ${project.name}` })).toHaveCount(0)
  const todoPanel = page.getByRole('region', { name: '任务栏' })
  await expect(todoPanel.getByRole('heading', { name: 'Todo', exact: true })).toBeVisible()
  await expect(todoPanel.getByRole('button', { name: '知识库', exact: true })).toHaveCount(0)
  await expect(page.locator('.task-card')).toHaveCount(0)
  await page.getByRole('button', { name: `新建 Spec ${requirement.title}`, exact: true }).locator('..').hover()
  await page.getByRole('button', { name: `新建 Spec ${requirement.title}`, exact: true }).click()
  await page.getByRole('textbox', { name: 'Spec 名称', exact: true }).fill('首选目录回退')
  await page
    .getByRole('textbox', { name: '你想做什么？', exact: true })
    .fill('首选工作目录被删除后自动回退。')
  await page.getByRole('button', { name: '开始对话', exact: true }).click()
  await expect(
    page.getByRole('heading', { name: `${requirement.title} - 首选目录回退`, exact: true }),
  ).toBeVisible()
  const specPanel = page.getByRole('region', { name: 'Spec 工作区' })
  await expect(specPanel.getByRole('heading', { name: 'Spec', exact: true })).toBeVisible()
  await expect(specPanel.getByRole('button', { name: '知识库', exact: true })).toHaveCount(0)
  await expect(page.locator('.spec-tree .lucide-waypoints')).toHaveCount(1)
  await expect(page.getByText('Hello 1', { exact: true })).toBeVisible()
  const snapshot = await (await request.get('/api/specs')).json()
  const spec = snapshot.specs.find(
    (s: { requirement_id: string }) => s.requirement_id === requirement.id,
  )
  const plan = {
    criteria: [
      { id: 'AC-01', text: '首选目录可以自动回退' },
      { id: 'AC-02', text: '无有效目录时提示补充' },
    ],
    tasks: [
      {
        id: 'T-01',
        title: '实现首选目录回退',
        description: '持久化回退结果',
        acceptance_ids: ['AC-01'],
      },
      {
        id: 'T-02',
        title: '补齐空目录提示',
        description: '阻止无效目录执行',
        acceptance_ids: ['AC-02'],
      },
    ],
  }
  for (const [file, content] of Object.entries({
    'requirements.md':
      '# 首选目录回退\n删除首选目录时选择第一个有效目录。\n\n## Acceptance Criteria\n' +
      plan.criteria.map((item) => `- ${item.id}: ${item.text}`).join('\n'),
    'design.md': '# 技术设计\n沿用现有项目配置。',
    'tasks.md': plan.tasks
      .map(
        (item) =>
          `- [ ] ${item.id} ${item.title}\n  ${item.description}\n  Acceptance: ${item.acceptance_ids.join(', ')}`,
      )
      .join('\n'),
  }))
    expect(
      (await request.post(`/api/artifacts/${spec.id}/${file}`, { data: { content } })).ok(),
    ).toBeTruthy()
  await expect(page.locator('.spec-panel')).toContainText('删除首选目录时选择第一个有效目录。', {
    timeout: 8000,
  })
  await page.screenshot({
    path: 'test-results/spec-requirements-desktop.png',
    animations: 'disabled',
    fullPage: true,
  })
  await page.getByRole('button', { name: '确认需求，继续设计', exact: true }).click()
  await page.getByRole('button', { name: '不修改，直接进入', exact: true }).click()
  await page.getByRole('tab', { name: '设计', exact: true }).click()
  await expect(page.locator('.spec-panel')).toContainText('沿用现有项目配置。')
  await expect
    .poll(async () => {
      const history = await (
        await request.get(`/api/agents/pi/history?session_id=${spec.session_id}`)
      ).json()
      return (
        history.runs.length >= 2 &&
        history.runs.every((r: { run: { state: string } }) => r.run.state === 'completed')
      )
    })
    .toBe(true)
  await page.getByRole('button', { name: '确认设计，拆分任务', exact: true }).click()
  await page.getByRole('button', { name: '不修改，直接进入', exact: true }).click()
  await page.getByRole('tab', { name: '任务', exact: true }).click()
  await expect
    .poll(async () => {
      const history = await (
        await request.get(`/api/agents/pi/history?session_id=${spec.session_id}`)
      ).json()
      return (
        history.runs.length >= 3 &&
        history.runs.every((r: { run: { state: string } }) => r.run.state === 'completed')
      )
    })
    .toBe(true)
  await expect(page.locator('.spec-progress-heading')).toBeVisible()
  await expect(
    page.locator('.spec-panel').getByRole('button', { name: 'tasks.md', exact: true }),
  ).toHaveCount(0)
  await expect(
    page.locator('.spec-panel').getByRole('button', { name: '编辑', exact: true }),
  ).toBeVisible()
  await expect(
    page.locator('.spec-panel').getByRole('button', { name: '预览', exact: true }),
  ).toBeVisible()
  const laterTask = page.locator('.spec-task-item').filter({ hasText: '补齐空目录提示' })
  await expect(laterTask.getByRole('button', { name: '提交到 Todo', exact: true })).toBeDisabled()
  await page.getByRole('button', { name: '开始构建', exact: true }).click()
  await expect(page.locator('.spec-panel')).toContainText('待开始')
  await laterTask.getByRole('button', { name: '提交到 Todo', exact: true }).click()
  await expect(laterTask).toContainText('待开始')
  await page.getByRole('button', { name: requirement.title, exact: true }).click()
  await expect(page.getByRole('heading', { name: 'Todo', exact: true })).toBeVisible()
  await expect(
    page
      .locator('.task-card')
      .filter({ hasText: '实现首选目录回退' })
      .locator('.task-card-type-btn'),
  ).toHaveAttribute('aria-label', /Coding/)
  await expect(page.locator('.task-card')).toHaveCount(2)
  await page.screenshot({
    path: 'test-results/spec-todo-desktop.png',
    animations: 'disabled',
    fullPage: true,
  })
  const { agents } = await (await request.get('/api/agents')).json()
  const sourceDirectory = join(
    dirname(agents.find((agent: { name: string }) => agent.name === 'pi').directory),
    'specs',
    spec.directory,
  )
  writeFileSync(join(sourceDirectory, 'require-approval'), '')
  await request.post('/api/agents/roles', {
    data: { main_agent: 'pi', coding_agents: ['pi'], review_agents: ['codex'], automatic: true },
  })
  const requirementStatus = page
    .getByRole('button', { name: requirement.title, exact: true })
    .locator('.node-status')
  const specStatus = page
    .getByRole('button', { name: '打开 Spec 首选目录回退', exact: true })
    .locator('.node-status')
  const waiting = page.locator('[data-task-message="waiting"]')
  await expect(waiting).toContainText('@Haibin')
  await expect(waiting.locator('.message-author strong')).toHaveText('pi')
  await expect(waiting.getByRole('img', { name: '系统消息', exact: true })).toBeVisible()
  await expect(waiting.locator('.message-bubble')).toHaveCSS('background-color', 'rgb(255, 249, 235)')
  await expect(waiting.locator('.message-bubble')).toHaveCSS(
    'border-left',
    '3px solid rgb(184, 134, 39)',
  )
  const waitingActions = waiting.locator('.hub-message-actions')
  await expect(waitingActions.getByRole('button', { name: 'Handoff', exact: true })).toHaveCount(0)
  await expect(waitingActions).toBeVisible()
  await expect(requirementStatus).toHaveAttribute('data-state', 'waiting')
  await expect(specStatus).toHaveAttribute('data-state', 'waiting')
  const waitingCard = page.locator('.task-card').filter({ hasText: '实现首选目录回退' })
  await expect(waitingCard.getByRole('button', { name: '消除需要你回复提示' })).toBeVisible()
  await waiting.hover()
  await waiting.getByRole('button', { name: '查看任务交互', exact: true }).click()
  await expect(page.getByRole('tab', { name: 'Agent 会话', exact: true })).toHaveAttribute(
    'aria-selected',
    'true',
  )
  await expect(page.getByRole('button', { name: 'Allow once', exact: true })).toBeVisible()
  const taskDetail = page.getByRole('region', { name: '任务详情', exact: true })
  await taskDetail.getByRole('button', { name: '消除需要你回复提示' }).click()
  await expect(waitingCard.locator('.node-status[data-state="waiting"]')).toHaveCount(0)
  await expect(requirementStatus).toHaveCount(0)
  await expect(page.getByRole('button', { name: 'Allow once', exact: true })).toBeVisible()
  unlinkSync(join(sourceDirectory, 'require-approval'))
  await page.getByRole('button', { name: 'Allow once', exact: true }).click()
  await expect(
    page.locator('.task-detail').getByRole('button', { name: 'Allow once', exact: true }),
  ).toHaveCount(0)
  await page.keyboard.press('Escape')
  await expect(page.locator('[data-task-message="document_updated"]').first()).toBeVisible()
  await expect(page.locator('[data-task-message="update_waiting"]')).toHaveCount(0)
  await expect
    .poll(
      async () =>
        (await (await request.get('/api/specs')).json()).specs.find(
          (s: { id: string }) => s.id === spec.id,
        ).phase,
      { timeout: 15000 },
    )
    .toBe('ready_verification')
  await expect(specStatus).toHaveAttribute('data-state', 'ready')
  await expect(requirementStatus).toHaveCount(0)
  await page.getByRole('button', { name: '打开 Spec 首选目录回退', exact: true }).click()
  await page.getByRole('tab', { name: '任务', exact: true }).click()
  await expect(page.locator('.spec-panel')).toContainText('2 / 2 已完成')
  await expect(
    page.locator('.spec-panel').getByRole('button', { name: /Coding Handoff/ }),
  ).toHaveCount(2)
  await page
    .locator('.spec-panel')
    .getByRole('button', { name: '实现首选目录回退', exact: true })
    .click()
  await expect(page.locator('.task-detail')).toBeVisible()
  await expect(page.getByRole('button', { name: '覆盖 Spec 栏', exact: true })).toBeVisible()
  await page.getByRole('tab', { name: 'Agent 会话', exact: true }).click()
  await expect(page.locator('.task-detail')).toContainText('Hello 1')
  await page.keyboard.press('Escape')
  await page.getByRole('button', { name: '提交验证', exact: true }).click()
  await page.getByRole('tab', { name: '验证', exact: true }).click()
  await expect(page.getByRole('button', { name: '完成验证', exact: true })).toBeVisible({
    timeout: 15000,
  })
  await page.getByRole('button', { name: '完成验证', exact: true }).click()
  await expect(page.locator('.spec-phase-status')).toContainText('已完成')
  await page.screenshot({
    path: 'test-results/spec-verification-desktop.png',
    animations: 'disabled',
    fullPage: true,
  })
  await page.getByRole('button', { name: requirement.title, exact: true }).click()
  const started = page.locator('[data-task-message="started"]').first()
  await expect(started.locator('.message-author strong')).toHaveText('pi')
  const startedActions = started.locator('.hub-message-actions')
  await expect(startedActions.getByRole('button', { name: '打开任务', exact: true })).toBeVisible()
  await expect(startedActions.getByRole('button', { name: 'Handoff', exact: true })).toHaveCount(0)
  await expect(started.locator('.task-artifact-strip')).toHaveCount(0)
  await expect(
    page.locator('[data-task-message="completed"]').filter({ hasText: 'codex' }).first(),
  ).toBeVisible()
  const completion = page.locator('[data-task-message="completed"]').filter({
    hasText: '实现首选目录回退',
  })
  await expect(completion.getByRole('img', { name: '系统消息', exact: true })).toBeVisible()
  const actions = completion.locator('.hub-message-actions')
  await expect(completion.locator('.message-bubble')).toHaveCSS(
    'background-color',
    'rgb(243, 251, 247)',
  )
  await expect(completion.locator('.message-bubble')).toHaveCSS('border-left', '3px solid rgb(8, 165, 109)')
  await expect(completion.locator('.message-bubble')).not.toContainText('验证证据')
  await expect(completion).not.toContainText('CLI Handoff')
  const artifacts = completion.locator('.task-artifact-strip')
  const taskButton = actions.getByRole('button', { name: '打开任务', exact: true })
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 900 })
    await expect(artifacts.locator('summary')).toContainText('Handoff')
    await expect(taskButton).toBeVisible()
    await expect.poll(() => artifacts.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true)
  }
  await page.setViewportSize({ width: 1440, height: 900 })
  await artifacts.locator('summary').click()
  await artifacts.getByRole('button', {name:/Handoff/}).first().click()
  const handoff = page.getByRole('dialog', { name: 'Task Handoff · 实现首选目录回退' })
  await expect(handoff.locator('.sdd-markdown')).toContainText(
    /CLI Handoff|本次按照任务范围完成实现检查/,
  )
  await handoff.getByText('查看完整任务报告').click()
  await expect(handoff.getByText(/验证证据：Deterministic fixture assertion/)).toBeVisible()
  await handoff.getByRole('button', { name: '关闭交接文件', exact: true }).click()
  await expect
    .poll(
      async () => {
        const workflow = await (await request.get('/api/tasks')).json()
        return workflow.messages
          .filter(
            (message: { spec_id: string; kind: string }) =>
              message.spec_id === spec.id && message.kind === 'completed',
          )
          .every((message: { update_done: boolean }) => message.update_done)
      },
      { timeout: 15000 },
    )
    .toBe(true)
  const completedDocument = await (await request.get(`/api/artifacts/${spec.id}/tasks.md`)).json()
  expect(completedDocument.content).toContain('- [x] T-01')
  expect(completedDocument.content).toContain('- [x] T-02')
  expect(completedDocument.content).toContain('## Verification Results')
  await expect(page.locator('.task-group-done .task-card')).toHaveCount(4)
  await expect(
    page.locator('.task-group-done .group-header img[src$="main-MaterialCheck.svg"]'),
  ).toBeVisible()
  const completedCards = page.locator('.task-group-done .task-card')
  for (const card of await completedCards.all()) {
    await card.hover()
    await card.getByRole('button', { name: '展开', exact: true }).click()
    await expect(card.locator('.task-card-drawer')).toContainText('已完成')
    await card.getByRole('button', { name: '收起', exact: true }).click()
  }
  await expect(requirementStatus).toHaveCount(0)
  await expect(specStatus).toHaveCount(0)
  await page
    .locator('.task-group-done')
    .getByRole('button', { name: /Coding Handoff/ })
    .first()
    .click()
  await expect(page.getByRole('dialog', { name: /Task Handoff · .+/ })).toContainText(
    /CLI Handoff|本次按照任务范围完成实现检查/,
  )
  await page.getByRole('button', { name: '关闭交接文件', exact: true }).click()
  await page.setViewportSize({ width: 390, height: 844 })
  await page.getByRole('button', { name: '展开侧栏', exact: true }).click()
  await page.getByRole('button', { name: '打开 Spec 首选目录回退', exact: true }).click()
  await page.getByRole('button', { name: 'Spec', exact: true }).click()
  await page.screenshot({
    path: 'test-results/spec-mobile.png',
    animations: 'disabled',
    fullPage: true,
  })
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBeTruthy()
  expect(errors).toEqual([])

  await page.setViewportSize({ width: 1440, height: 900 })
  const tasksUrl = `/api/artifacts/${spec.id}/tasks.md`
  const { content: previous } = await (await request.get(tasksUrl)).json()
  const addition = '- [ ] T-03 补充目录校验\n  Acceptance: AC-01\n\n'
  const content = previous.includes('## Verification Results')
    ? previous.replace('## Verification Results', addition + '## Verification Results')
    : previous + '\n' + addition
  expect((await request.post(tasksUrl, { data: { content, previous } })).ok()).toBeTruthy()
  const preview = page.getByRole('button', { name: '预览计划变更' })
  await expect(preview).toBeVisible()
  await preview.click()
  const dialog = page.getByRole('dialog', { name: '应用 Spec 计划变更' })
  await expect(dialog).toContainText('新增 T-03 补充目录校验')
  await page.screenshot({
    path: 'test-results/spec-plan-preview-desktop.png',
    animations: 'disabled',
    fullPage: true,
  })
  await dialog.getByRole('button', { name: '确认并应用', exact: true }).click()
  await expect(dialog).toBeHidden()
  await expect
    .poll(async () => {
      const { specs } = await (await request.get('/api/specs')).json()
      return specs.find((item: { id: string }) => item.id === spec.id).plan.tasks.at(-1).id
    })
    .toBe('T-03')
})

test('Spec conversations stay isolated and requirement chat creates direct tasks', async ({
  page,
  request,
}) => {
  let eventStreams = 0
  page.on('request', (request) => {
    if (new URL(request.url()).pathname === '/api/events') eventStreams++
  })
  const { project, requirement } = await projectWithSpec(request, '会话隔离')
  for (const title of ['Spec A', 'Spec B'])
    expect(
      (
        await request.post('/api/specs', {
          data: { requirement_id: requirement.id, title, description: '' },
        })
      ).ok(),
    ).toBeTruthy()
  await select(page, project.name, requirement.title)
  const composer = page.getByRole('textbox', { name: '发送消息', exact: true })
  await composer.fill('需求讨论草稿')
  await page.getByRole('button', { name: '打开 Spec Spec A', exact: true }).click()
  await expect(composer).toHaveValue('')
  await composer.fill('只属于 A 的讨论')
  await page.getByRole('button', { name: '打开 Spec Spec B', exact: true }).click()
  await expect(composer).toHaveValue('')
  await page.getByRole('textbox', { name: '发送消息', exact: true }).fill('只属于 B 的讨论')
  await page.getByRole('button', { name: '发送消息按钮', exact: true }).click()
  await expect(page.getByText('Hello 1', { exact: true })).toBeVisible()
  await page.getByRole('button', { name: '打开 Spec Spec A', exact: true }).click()
  await expect(composer).toHaveValue('只属于 A 的讨论')
  await page.getByRole('button', { name: '发送消息按钮', exact: true }).click()
  await expect(page.getByText('Hello 1', { exact: true })).toBeVisible()
  await expect(page.getByText('只属于 A 的讨论', { exact: true })).toBeVisible()
  await expect(page.getByText('只属于 B 的讨论', { exact: true })).toHaveCount(0)
  await page.getByRole('button', { name: requirement.title, exact: true }).click()
  await expect(composer).toHaveText('需求讨论草稿')
  await page.getByRole('textbox', { name: '发送消息', exact: true }).fill('添加任务：补充配置文档')
  await page.getByRole('button', { name: '发送消息按钮', exact: true }).click()
  const ownAuthor = page.locator('.message.own').filter({ hasText: '添加任务：补充配置文档' })
  await expect(ownAuthor.locator('.message-author')).toHaveCSS('flex-direction', 'row-reverse')
  const directCard = page.locator('.task-card').filter({ hasText: '补充配置文档' })
  await expect(directCard).toBeVisible()
  await directCard.locator('.task-card-expand-btn').click()
  await expect(directCard).toContainText('直接任务')
  const state = await (await request.get('/api/tasks')).json()
  expect(
    state.tasks.find((task: { title: string }) => task.title === '补充配置文档').spec_id,
  ).toBeNull()
  await page.getByRole('button', { name: '需求配置', exact: true }).click()
  await page.getByRole('button', { name: 'Agent 角色', exact: true }).click()
  await expect(page.getByRole('dialog', { name: '为 pi 安装 rein-spec？' })).toHaveCount(0)
  await expect(page.getByRole('checkbox', { name: 'pi Coding角色', exact: true })).toBeChecked()
  await expect(page.getByRole('checkbox', { name: 'codex Review角色', exact: true })).toBeChecked()
  expect(eventStreams).toBe(1)
  await chooseSetting(page, '主 Agent', 'codex')
  await expect(page.getByRole('dialog', { name: '为 codex 安装 rein-spec？' })).toHaveCount(0)
  await page.getByRole('button', { name: '保存角色配置', exact: true }).click()
  await expect
    .poll(async () => (await (await request.get('/api/agents/roles')).json()).settings.main_agent)
    .toBe('codex')
  await page.screenshot({
    path: 'test-results/workflow-settings-desktop.png',
    fullPage: true,
    animations: 'disabled',
  })
})

test('Spec document edits share phase review and next-document choices with chat', async ({
  page,
  request,
}) => {
  const { project, requirement } = await projectWithSpec(request, '统一阶段审阅')
  const { spec } = await (
    await request.post('/api/specs', {
      data: {
        requirement_id: requirement.id,
        title: '计算器',
        description: '基础计算器',
        start: true,
      },
    })
  ).json()
  await select(page, project.name, requirement.title)
  await page.getByRole('button', { name: '打开 Spec 计算器', exact: true }).click()
  const panel = page.locator('.spec-panel')
  const progress = async () =>
    JSON.parse(
      (await (await request.get(`/api/artifacts/${spec.id}/.spec-state.json`)).json()).content,
    )
  await expect(panel.getByRole('button', { name: '确认需求，继续设计', exact: true })).toBeEnabled()
  const original = (await (await request.get(`/api/artifacts/${spec.id}/requirements.md`)).json())
    .content
  const stateBefore = await progress()
  const source = panel.getByRole('button', { name: '编辑', exact: true })
  const preview = panel.getByRole('button', { name: '预览', exact: true })
  const markdown = panel.getByRole('region', { name: 'Markdown 预览' })
  await expect(preview).toHaveAttribute('aria-pressed', 'true')
  await panel.getByRole('button', { name: '编辑', exact: true }).click()
  const editor = panel.getByRole('textbox', { name: 'Spec 文档' })
  await replaceMarkdown(page, editor, '未保存的修改\nalpha beta gamma')
  await preview.click()
  await expect(markdown).toContainText('未保存的修改')
  await source.click()
  const lines = editor.locator('.cm-line')
  await expect(lines).toHaveText(['未保存的修改', 'alpha beta gamma'])
  const lastLine = lines.last()
  const [start, end, word] = await lastLine.evaluate((line) => {
    const range = document.createRange()
    return [0, 5, 8].map((offset) => {
      range.setStart(line.firstChild!, offset)
      range.collapse(true)
      const { x, y, height } = range.getBoundingClientRect()
      return { x, y: y + height / 2 }
    })
  })
  const selectedText = () => page.evaluate(() => window.getSelection()?.toString())
  await page.mouse.move(start.x, start.y)
  await page.mouse.down()
  await page.mouse.move(end.x, end.y, { steps: 6 })
  await page.mouse.up()
  await expect.poll(selectedText).toBe('alpha')
  await page.mouse.dblclick(word.x, word.y)
  await expect.poll(selectedText).toBe('beta')
  await page.mouse.click(word.x, word.y, { clickCount: 3 })
  await expect.poll(selectedText).toBe('alpha beta gamma')
  await page.screenshot({
    path: 'test-results/spec-markdown-selection.png',
    animations: 'disabled',
  })
  // The selection is drawn below the active line, so its background must let it show through.
  await expect(lastLine).toHaveCSS('background-color', /^rgba\(/)
  await expect(panel.getByRole('button', { name: '保存', exact: true })).toBeVisible()
  await expect(panel.getByRole('button', { name: '取消', exact: true })).toBeVisible()
  await panel.getByRole('button', { name: '取消', exact: true }).click()
  expect(
    (await (await request.get(`/api/artifacts/${spec.id}/requirements.md`)).json()).content,
  ).toBe(original)
  expect(await progress()).toEqual(stateBefore)
  await panel.getByRole('button', { name: '编辑', exact: true }).click()
  await replaceMarkdown(
    page,
    editor,
    '# 计算器需求\n\n## Acceptance Criteria\n- AC-01: 支持加减乘除并提示除零错误。',
  )
  await expect(editor.locator('.markdown-token-heading').first()).toBeVisible()
  await expect(panel.locator('.cm-lineNumbers').first()).toBeVisible()
  await page.screenshot({
    path: 'test-results/spec-markdown-source-desktop.png',
    animations: 'disabled',
  })
  await preview.click()
  await expect(markdown.getByRole('heading', { name: '计算器需求', exact: true })).toBeVisible()
  await page.screenshot({
    path: 'test-results/spec-markdown-preview-desktop.png',
    animations: 'disabled',
  })
  await panel.getByRole('button', { name: '保存', exact: true }).click()
  await expect(panel.getByRole('button', { name: '确认需求，继续设计', exact: true })).toBeEnabled()
  expect((await progress()).phase).toBe('requirements')
  await expect(page.getByRole('dialog')).toHaveCount(0)
  await panel.getByRole('button', { name: '确认需求，继续设计', exact: true }).click()
  await expect(panel.locator('.spec-phase-status')).toContainText('设计 · 待确认')
  const currentDot = panel
    .getByRole('tab', { name: '设计', exact: true })
    .locator('.spec-document-state')
  await expect(currentDot).toHaveAttribute('aria-label', '等待确认')
  expect(
    await currentDot.evaluate((dot) => getComputedStyle(dot, '::before').backgroundColor),
  ).toBe('rgb(245, 155, 0)')
  const originalDesign = (await (await request.get(`/api/artifacts/${spec.id}/design.md`)).json())
    .content
  await request.post(`/api/artifacts/${spec.id}/tasks.md`, {
    data: { content: '# 现有任务\n- [ ] T-01 原任务\n  Acceptance: AC-01\n' },
  })
  await source.click()
  await expect(editor).toHaveAttribute('aria-readonly', 'false')
  await expect(editor.locator('.markdown-token-heading').first()).toBeVisible()
  await replaceMarkdown(page, editor, '# 未保存的设计草稿')
  await preview.click()
  await expect(markdown.getByRole('heading', { name: '未保存的设计草稿' })).toBeVisible()
  await expect(panel.getByRole('tab', { name: '设计', exact: true })).toHaveAttribute(
    'aria-selected',
    'true',
  )
  await panel.getByRole('button', { name: '取消', exact: true }).click()
  expect((await (await request.get(`/api/artifacts/${spec.id}/design.md`)).json()).content).toBe(
    originalDesign,
  )
  await page.getByRole('tab', { name: '需求', exact: true }).click()
  await panel.getByRole('button', { name: '编辑', exact: true }).click()
  await replaceMarkdown(
    page,
    editor,
    '# 计算器需求修订\n\n## Acceptance Criteria\n- AC-01: 修改后的验收说明。',
  )
  await panel.getByRole('button', { name: '保存', exact: true }).click()
  await expect(panel.locator('.spec-phase-status')).toContainText('需求 · 待确认')
  expect((await progress()).phase).toBe('requirements')
  expect((await (await request.get(`/api/artifacts/${spec.id}/design.md`)).json()).content).toBe(
    originalDesign,
  )
  await expect(panel.getByRole('button', { name: '确认修改', exact: true })).toHaveCount(0)
  await panel.getByRole('button', { name: '确认需求，继续设计', exact: true }).click()
  const choice = page.getByRole('dialog', { name: '下一阶段文档已存在', exact: true })
  await expect(choice).toContainText('design.md')
  await page.screenshot({
    path: 'test-results/spec-stage-choice-desktop.png',
    animations: 'disabled',
  })
  await page.setViewportSize({ width: 390, height: 844 })
  await page.screenshot({
    path: 'test-results/spec-stage-choice-mobile.png',
    animations: 'disabled',
  })
  await page.setViewportSize({ width: 1440, height: 900 })
  await choice.getByRole('button', { name: '不修改，直接进入', exact: true }).click()
  await expect(panel.locator('.spec-phase-status')).toContainText('设计 · 待确认')
  expect((await (await request.get(`/api/artifacts/${spec.id}/design.md`)).json()).content).toBe(
    originalDesign,
  )
  await panel.getByRole('button', { name: '确认设计，拆分任务', exact: true }).click()
  await expect(choice).toContainText('tasks.md')
  const holdPlanning = join(
    dirname(project.preferred_directory),
    'specs',
    spec.directory,
    'hold-planning',
  )
  writeFileSync(holdPlanning, '')
  try {
    await choice.getByRole('button', { name: '修改后进入', exact: true }).click()
    await expect(panel.locator('.spec-phase-status')).toContainText('任务 · 处理中')
    expect(
      (await (await request.get('/api/specs')).json()).specs.find(
        (item: { id: string }) => item.id === spec.id,
      ).phase,
    ).toBe('design')
    const designTab = panel.getByRole('tab', { name: '设计', exact: true })
    const tasksTab = panel.getByRole('tab', { name: '任务', exact: true })
    await expect(designTab.locator('.spec-document-state.confirmed .lucide-check')).toHaveCount(1)
    await expect(tasksTab).toHaveAttribute('aria-description', '进行中')
    await expect(tasksTab).toHaveAttribute('aria-current', 'step')
    await expect(tasksTab.locator('.lucide-loader-circle')).toHaveClass(/spin/)
    await designTab.click()
    await expect(designTab).toHaveAttribute('aria-selected', 'true')
    await expect(designTab).not.toHaveAttribute('aria-current')
    await expect(tasksTab).toHaveAttribute('aria-current', 'step')
    await tasksTab.click()
    await page.screenshot({
      path: 'test-results/spec-stage-progress-desktop.png',
      animations: 'disabled',
    })
    await page.setViewportSize({ width: 390, height: 844 })
    await page.getByRole('button', { name: 'Spec', exact: true }).click()
    await expect(designTab.locator('.lucide-check')).toBeVisible()
    await expect(tasksTab.locator('.lucide-loader-circle')).toBeVisible()
    await page.screenshot({
      path: 'test-results/spec-stage-progress-mobile.png',
      animations: 'disabled',
    })
    await page.setViewportSize({ width: 1440, height: 900 })
  } finally {
    unlinkSync(holdPlanning)
  }
  await expect(panel.locator('.spec-phase-status')).toContainText('任务 · 待确认')
  await expect(panel).toContainText('修订实现')
  expect((await progress()).phase).toBe('tasks')
  const path = join(
    dirname(project.preferred_directory),
    'specs',
    spec.directory,
    '.spec-state.json',
  )
  const ready = readFileSync(path, 'utf8')
  writeFileSync(path, JSON.stringify({ ...JSON.parse(ready), blocking: '请确认任务边界。' }))
  await expect(panel.locator('.spec-phase-status')).toContainText('等待补充信息')
  await expect(panel.getByRole('button', { name: '开始构建', exact: true })).toBeDisabled()
  writeFileSync(path, ready)
  await expect(panel.getByRole('button', { name: '开始构建', exact: true })).toBeEnabled()
  const savedTasks = (await (await request.get(`/api/artifacts/${spec.id}/tasks.md`)).json())
    .content
  await page.setViewportSize({ width: 390, height: 844 })
  await page.getByRole('button', { name: 'Spec', exact: true }).click()
  await panel.getByRole('button', { name: '编辑', exact: true }).click()
  await replaceMarkdown(page, editor, savedTasks + '\n未保存的任务备注。')
  await expect(editor).toContainText('未保存的任务备注。')
  await page.screenshot({
    path: 'test-results/spec-markdown-source-mobile.png',
    animations: 'disabled',
  })
  await preview.click()
  await expect(markdown).toContainText('未保存的任务备注。')
  await page.screenshot({
    path: 'test-results/spec-markdown-preview-mobile.png',
    animations: 'disabled',
  })
  await panel.getByRole('button', { name: '任务进度', exact: true }).click()
  await expect(panel.locator('.spec-progress-heading')).toBeVisible()
  await source.click()
  await expect(editor).toContainText('未保存的任务备注。')
  expect(
    await panel
      .locator('.spec-document-toolbar')
      .evaluate((element) => element.scrollWidth <= element.clientWidth + 1),
  ).toBeTruthy()
  await panel.getByRole('button', { name: '取消', exact: true }).click()
  expect((await (await request.get(`/api/artifacts/${spec.id}/tasks.md`)).json()).content).toBe(
    savedTasks,
  )
})

test('refresh restores the last Spec tab, mobile panel and task detail, and tolerates stale locations', async ({
  page,
  request,
}) => {
  const { project, requirement } = await projectWithSpec(request, '恢复操作界面')
  const { spec } = await (
    await request.post('/api/specs', {
      data: { requirement_id: requirement.id, title: '保留标签页', description: '恢复导航位置' },
    })
  ).json()
  await select(page, project.name, requirement.title)
  await page.getByRole('button', { name: '打开 Spec 保留标签页', exact: true }).click()
  await page.getByRole('tab', { name: '任务', exact: true }).click()
  await expect(page.locator('.spec-progress-heading')).toBeVisible()
  await page.locator('.spec-panel').getByRole('button', { name: '预览', exact: true }).click()
  await expect(page.locator('.spec-panel .spec-empty')).toBeVisible()
  await page.setViewportSize({ width: 390, height: 844 })
  await page.getByRole('button', { name: 'Spec', exact: true }).click()
  await page.route('**/api/projects', async (route) => {
    await new Promise((resolve) => setTimeout(resolve, 400))
    await route.continue()
  })
  await page.reload()
  await expect(page.locator('.split-layout')).toHaveClass(/mobile-show-tasks/)
  await expect(page.locator('.spec-panel')).toBeVisible()
  await expect(page.getByRole('tab', { name: '任务', exact: true })).toHaveAttribute(
    'aria-selected',
    'true',
  )
  await expect(page.locator('.spec-document-toolbar')).toContainText('tasks.md')
  await expect(page.locator('.spec-progress-heading')).toBeVisible()
  await expect(page.locator('.spec-panel .spec-empty')).toHaveCount(0)
  await expect
    .poll(() =>
      page.evaluate(() => JSON.parse(localStorage.getItem('rein.navigation')!).scope.specId),
    )
    .toBe(spec.id)
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.getByRole('button', { name: requirement.title, exact: true }).click()
  const { task } = await (
    await request.post('/api/tasks', {
      data: {
        requirement_id: requirement.id,
        title: '恢复工作记录页',
        description: '保留详情位置',
        role: 'coding',
      },
    })
  ).json()
  await page.getByRole('button', { name: '打开任务 恢复工作记录页', exact: true }).click()
  await page.getByRole('tab', { name: 'Agent 会话', exact: true }).click()
  await page.reload()
  await expect(page.getByRole('heading', { name: requirement.title, exact: true })).toBeVisible()
  await expect(page.locator('.task-detail')).toBeVisible()
  await expect(page.getByRole('tab', { name: 'Agent 会话', exact: true })).toHaveAttribute(
    'aria-selected',
    'true',
  )
  await expect
    .poll(() =>
      page.evaluate(() => JSON.parse(localStorage.getItem('rein.navigation')!).selectedTask),
    )
    .toBe(task.id)
  await page.evaluate(
    ({ projectId, requirementId }) => {
      localStorage.setItem(
        'rein.navigation',
        JSON.stringify({
          scope: {
            id: 'removed-spec',
            specId: 'removed-spec',
            requirementId,
            projectId,
            title: '过期标题',
            label: 'Spec',
          },
          selectedTask: 'removed-task',
          mobilePanel: 'chat',
        }),
      )
    },
    { projectId: project.id, requirementId: requirement.id },
  )
  await page.reload()
  await expect(page.getByRole('heading', { name: requirement.title, exact: true })).toBeVisible()
  await expect(page.locator('.task-detail')).toHaveCount(0)
  await expect
    .poll(() =>
      page.evaluate(
        () => JSON.parse(localStorage.getItem('rein.navigation')!).scope.specId ?? null,
      ),
    )
    .toBeNull()
  await page.evaluate(() => localStorage.setItem('rein.navigation', '{broken'))
  await page.reload()
  await expect(page.getByRole('heading', { name: '选择需求或 Agent', exact: true })).toBeVisible()
})

test('Spec Builder starts a typed conversation and chat approval matches the panel', async ({
  page,
  request,
}) => {
  const { project, requirement } = await projectWithSpec(request, '创建 Spec')
  await select(page, project.name, requirement.title)
  await page.getByRole('button', { name: `新建 Spec ${requirement.title}`, exact: true }).locator('..').hover()
  await page.getByRole('button', { name: `新建 Spec ${requirement.title}`, exact: true }).click()
  const builder = page.getByRole('dialog', { name: '新建Spec', exact: true })
  await expect(builder.getByRole('radio', { name: '构建新东西', exact: true })).toBeChecked()
  await expect(builder.getByRole('radio')).toHaveCount(2)
  await expect(builder.getByText('快速方案', { exact: true })).toHaveCount(0)
  await expect(builder.getByRole('textbox', { name: /工作目录|项目文件夹/ })).toHaveCount(0)
  await builder.getByRole('textbox', { name: 'Spec 名称', exact: true }).fill('修复导出崩溃')
  await expect(builder.getByRole('button', { name: '开始对话', exact: true })).toBeDisabled()
  await builder
    .getByRole('textbox', { name: '你想做什么？', exact: true })
    .fill('导出大文件时崩溃，需要保留现有格式。')
  await builder.getByRole('radio', { name: '修复 bug', exact: true }).check()
  await page.screenshot({
    path: 'test-results/spec-builder-desktop.png',
    fullPage: true,
    animations: 'disabled',
  })
  await page.setViewportSize({ width: 390, height: 844 })
  await page.screenshot({
    path: 'test-results/spec-builder-mobile.png',
    fullPage: true,
    animations: 'disabled',
  })
  await page.setViewportSize({ width: 1440, height: 900 })
  await builder.getByRole('button', { name: '开始对话', exact: true }).click()
  await expect(builder).toBeHidden()
  const log = page.getByRole('log', { name: 'pi的聊天记录', exact: true })
  await expect(log).toContainText('导出大文件时崩溃，需要保留现有格式。')
  await expect(log).toContainText('工作类型：修复 bug')
  await expect(log).not.toContainText('REIN_SPEC_USER_MESSAGE')
  await expect(page.locator('.spec-panel')).toContainText('大文件导出不会崩溃', { timeout: 8000 })
  await expect(page.locator('.spec-panel')).toContainText('当前文档已就绪', { timeout: 8000 })
  await expect(page.locator('.hub-run-status')).toHaveCount(0)
  const snapshot = await (await request.get('/api/specs')).json()
  const spec = snapshot.specs.find((s: { title: string }) => s.title === '修复导出崩溃')
  expect(spec.kind).toBe('bugfix')
  const stateFile = async () =>
    JSON.parse(
      (await (await request.get(`/api/artifacts/${spec.id}/.spec-state.json`)).json()).content,
    )
  expect(await stateFile()).toMatchObject({
    phase: 'requirements',
    blocking: 'User review of requirements.md',
    context: { template: 'bugfix' },
  })
  await expect(page.getByRole('button', { name: '直接做 Demo', exact: true })).toHaveCount(0)
  const input = page.getByRole('textbox', { name: '发送消息', exact: true })
  const text = '  我是要你做出个demo html。独立的todo list里的卡片。\n'
  await input.fill(text)
  await page.getByRole('button', { name: '发送消息按钮', exact: true }).click()
  const history = async () => (await (await request.get(`/api/specs/${spec.id}/sessions`)).json()).runs[0]
  await expect.poll(async () => (await history()).prompt).toBe(text)
  await expect.poll(async () => (await history()).run.state).toBe('completed')
  expect((await history()).prompt).toBe(text)
  expect((await stateFile()).phase).toBe('requirements')
  await expect(page.locator('.MuiSnackbar-root')).toHaveCount(0)
  await page.screenshot({
    path: 'test-results/spec-conversation-desktop.png',
    fullPage: true,
    animations: 'disabled',
  })
  await page.setViewportSize({ width: 390, height: 844 })
  await page.screenshot({
    path: 'test-results/spec-conversation-mobile.png',
    fullPage: true,
    animations: 'disabled',
  })
  await page.getByRole('button', { name: 'Spec', exact: true }).click()
  await page.screenshot({
    path: 'test-results/spec-document-mobile.png',
    fullPage: true,
    animations: 'disabled',
  })
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.locator('.spec-panel').getByRole('button', { name: '编辑', exact: true }).click()
  await replaceMarkdown(
    page,
    page.locator('.spec-panel').getByRole('textbox', { name: 'Spec 文档' }),
    '# 导出修复需求\n\n## Acceptance Criteria\n- AC-01: 大文件导出不会崩溃，保留现有导出格式\n保留已审阅的草稿。',
  )
  await page.getByRole('textbox', { name: '发送消息', exact: true }).fill('同意')
  await page.getByRole('button', { name: '发送消息按钮', exact: true }).click()
  await expect(page.locator('.hub-alert')).toContainText('请先保存右侧 Spec 草稿')
  expect(
    (await (await request.get('/api/specs')).json()).specs.find(
      (s: { id: string }) => s.id === spec.id,
    ).phase,
  ).toBe('requirements')
  await page.locator('.spec-panel').getByRole('button', { name: '保存', exact: true }).click()
  await expect(
    page.getByText('文档已保存，主 Agent 将在对应阶段审阅', { exact: true }),
  ).toBeVisible()
  await page.getByRole('button', { name: '发送消息按钮', exact: true }).click()
  await expect(page.getByRole('tab', { name: '设计', exact: true })).toHaveAttribute(
    'aria-selected',
    'true',
  )
  await expect(page.locator('.spec-panel')).toContainText('分析内存占用的根因', { timeout: 8000 })
  expect(await stateFile()).toMatchObject({ phase: 'design', blocking: 'User review of design.md' })
  await expect(page.locator('.hub-run-status')).toHaveCount(0)
  await page.getByRole('button', { name: '确认设计，拆分任务', exact: true }).click()
  await expect(page.getByRole('tab', { name: '任务', exact: true })).toHaveAttribute(
    'aria-selected',
    'true',
  )
  await expect(page.locator('.spec-progress-heading')).toBeVisible()
  await expect(page.locator('.spec-task-main')).toContainText('修复大文件导出')
  await page.locator('.spec-panel').getByRole('button', { name: '预览', exact: true }).click()
  await expect(page.getByRole('region', { name: 'Markdown 预览' })).toContainText(
    'T-01 修复大文件导出',
  )
  await page.locator('.spec-panel').getByRole('button', { name: '任务进度', exact: true }).click()
  await expect(log).toContainText('确认设计，拆分任务')
  expect(await stateFile()).toMatchObject({ phase: 'tasks', blocking: 'User review of tasks.md' })
  await expect(page.locator('.hub-run-status')).toHaveCount(0)
  await page.getByRole('textbox', { name: '发送消息', exact: true }).fill('按这份任务计划执行吧')
  await page.getByRole('button', { name: '发送消息按钮', exact: true }).click()
  await expect(page.locator('.spec-phase-status')).toContainText('构建中')
  await expect
    .poll(
      async () =>
        (await (await request.get('/api/tasks')).json()).tasks.filter(
          (t: { spec_id: string }) => t.spec_id === spec.id,
        ).length,
    )
    .toBe(1)
  await page.reload()
  await expandProject(page, project.name)
  await page.getByRole('button', { name: '打开 Spec 修复导出崩溃', exact: true }).click()
  await expect(log).toContainText('导出大文件时崩溃，需要保留现有格式。')
  await expect(page.locator('.spec-phase-status')).toContainText('构建中')
})

test('a failed initial Spec conversation can retry after the main Agent comes online', async ({
  page,
  request,
}) => {
  const { project, requirement } = await projectWithSpec(request, '重试首轮')
  await request.post('/api/agents/pi/availability', { data: { enabled: false } })
  try {
    await select(page, project.name, requirement.title)
    await page.getByRole('button', { name: `新建 Spec ${requirement.title}`, exact: true }).locator('..').hover()
    await page.getByRole('button', { name: `新建 Spec ${requirement.title}`, exact: true }).click()
    await page.getByRole('textbox', { name: 'Spec 名称', exact: true }).fill('离线后恢复')
    await page
      .getByRole('textbox', { name: '你想做什么？', exact: true })
      .fill('为导出功能增加进度提示。')
    await page.getByRole('button', { name: '开始对话', exact: true }).click()
    await expect(page.locator('.spec-panel')).toContainText('开始 Spec 对话失败')
    const retry = page.getByRole('button', { name: '重试开始对话', exact: true })
    await expect(retry).toBeDisabled()
    await request.post('/api/agents/pi/availability', { data: { enabled: true } })
    await expect(retry).toBeEnabled()
    await retry.click()
    await expect(page.getByRole('log')).toContainText('为导出功能增加进度提示。')
    await expect(page.getByRole('log')).toContainText('工作类型：构建新东西')
    const state = await (await request.get('/api/specs')).json()
    expect(
      state.specs.filter((s: { requirement_id: string }) => s.requirement_id === requirement.id),
    ).toHaveLength(1)
    expect(
      state.specs.find((s: { requirement_id: string }) => s.requirement_id === requirement.id)
        .error,
    ).toBeNull()
  } finally {
    await request.post('/api/agents/pi/availability', { data: { enabled: true } })
  }
})

test('main Agent uses bundled rein-spec and supports all three roles', async ({
  page,
  request,
}) => {
  await request.post('/api/agents/roles', {
    data: { main_agent: null, coding_agents: [], review_agents: [], automatic: false },
  })
  await page.goto('/')
  await page.getByRole('button', { name: '个人菜单', exact: true }).click()
  await page.getByRole('menuitem', { name: '设置', exact: true }).click()
  await page.getByRole('button', { name: 'Agent 角色', exact: true }).click()
  await chooseSetting(page, '主 Agent', 'pi')
  await expect(page.getByRole('dialog', { name: '为 pi 安装 rein-spec？' })).toHaveCount(0)
  expect((await (await request.get('/api/agents/pi/skills')).json()).rein_spec_installed).toBe(true)
  await page.getByRole('checkbox', { name: 'pi Coding角色', exact: true }).check()
  await page.getByRole('checkbox', { name: 'pi Review角色', exact: true }).check()
  await page.getByRole('button', { name: '保存角色配置', exact: true }).click()
  await expect
    .poll(async () => (await (await request.get('/api/agents/roles')).json()).settings)
    .toEqual({
      main_agent: 'pi',
      coding_agents: ['pi'],
      review_agents: ['pi'],
      automatic: false,
    })
  await page.setViewportSize({ width: 390, height: 844 })
  const agentRow = page
    .locator('.workflow-agent-row')
    .filter({ has: page.getByRole('checkbox', { name: 'pi Coding角色', exact: true }) })
  const roles = agentRow.getByRole('group', { name: 'pi角色', exact: true })
  const skills = agentRow.getByRole('group', { name: 'pi技能', exact: true })
  for (const label of ['主 Agent', 'Coding', 'Review']) await expect(roles).toContainText(label)
  await expect(roles.locator('.agent-label')).toHaveCount(3)
  await expect(roles).not.toContainText('rein-spec')
  await expect(skills).toContainText('rein-spec')
  await expect(skills.locator('.agent-role-label')).toHaveCount(0)
  expect((await (await request.get('/api/agents/pi/skills')).json()).rein_spec_installed).toBe(true)
  await page.screenshot({
    path: 'test-results/agent-roles-mobile.png',
    fullPage: true,
    animations: 'disabled',
  })
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.screenshot({
    path: 'test-results/agent-roles-desktop.png',
    fullPage: true,
    animations: 'disabled',
  })
  const closeSettings = page.getByRole('button', { name: '关闭配置', exact: true })
  await closeSettings.focus()
  await expect(closeSettings).toBeFocused()
  await closeSettings.press('Escape')
  await expect(page.getByRole('dialog', { name: /配置 关闭配置/ })).toHaveCount(0)
  const roster = page
    .locator('.agent-roster-row')
    .filter({ has: page.getByRole('button', { name: '与pi对话', exact: true }) })
  for (const label of ['主 Agent', 'Coding', 'Review'])
    await expect(roster.locator('.agent-labels')).toContainText(label)
  await expect(roster.locator('.agent-label')).toHaveCount(3)
  await expect(roster).not.toContainText('rein-spec')
  await page.reload()
  for (const label of ['主 Agent', 'Coding', 'Review'])
    await expect(roster.locator('.agent-labels')).toContainText(label)
  await expect(roster.locator('.agent-label')).toHaveCount(3)
  await expect(roster).not.toContainText('rein-spec')
  await page.screenshot({
    path: 'test-results/agent-labels-sidebar.png',
    fullPage: true,
    animations: 'disabled',
  })
})

test('Todo deletion requires stopped execution and survives reload', async ({ page, request }) => {
  const { project, requirement } = await projectWithSpec(request, '删除 Todo')
  const response = await request.post('/api/tasks', {
    data: { requirement_id: requirement.id, title: '可以删除的任务', role: 'coding' },
  })
  const { task } = await response.json()
  const directory = join(dirname(project.directories[0]), 'tasks', task.directory)
  writeFileSync(join(directory, 'hold-running'), '')
  await request.post(`/api/tasks/${task.id}/action`, { data: { action: 'start' } })
  await select(page, project.name, requirement.title)
  const card = page.locator('.task-card').filter({ hasText: task.title })
  const requirementStatus = page
    .getByRole('button', { name: requirement.title, exact: true })
    .locator('.node-status')
  await expect(card.getByRole('button', { name: '停止任务', exact: true })).toBeVisible()
  await expect(requirementStatus).toHaveAttribute('data-state', 'running')
  await expectStatusNextToTitle(page.getByRole('button', { name: requirement.title, exact: true }))
  await expect(card.locator('.node-status')).toHaveAttribute('data-state', 'running')
  await card.getByRole('button', { name: `打开任务 ${task.title}` }).click()
  await expect(requirementStatus).toHaveCount(0)
  await expect(card.locator('.node-status')).toHaveCount(0)
  await page.getByRole('button', { name: '关闭任务详情', exact: true }).click()
  await card.getByRole('button', { name: '更多', exact: true }).click()
  await expect(page.getByRole('menuitem', { name: '删除任务', exact: true })).toBeDisabled()
  expect((await request.delete(`/api/tasks/${task.id}`)).ok()).toBe(false)
  await page.keyboard.press('Escape')
  await card.getByRole('button', { name: '停止任务', exact: true }).click()
  await card.getByRole('button', { name: '展开', exact: true }).click()
  await expect(card.locator('.task-card-drawer')).toContainText('已暂停')
  await expect(card.getByRole('button', { name: '重试任务', exact: true })).toBeVisible()
  await expect(requirementStatus).toHaveCount(0)
  await card.getByRole('button', { name: '更多', exact: true }).click()
  await page.getByRole('menuitem', { name: '删除任务', exact: true }).click()
  await expect(card).toHaveCount(0)
  await expect(requirementStatus).toHaveCount(0)
  await page.reload()
  await expect(page.locator('.task-card').filter({ hasText: task.title })).toHaveCount(0)
  expect((await (await request.get('/api/agents/pi/history')).json()).runs.length).toBeGreaterThan(
    0,
  )
})

test('sidebar follows Spec generation, interaction and failure away from the Spec page', async ({
  page,
  request,
}) => {
  let streams = 0
  page.on('request', (request) => {
    if (new URL(request.url()).pathname === '/api/events') streams++
  })
  const { project, requirement } = await projectWithSpec(request, '侧栏状态')
  const { spec } = await (
    await request.post('/api/specs', {
      data: { requirement_id: requirement.id, title: '后台生成与交互', description: '' },
    })
  ).json()
  const directory = join(dirname(project.directories[0]), 'specs', spec.directory)
  writeFileSync(join(directory, 'hold-planning'), '')
  expect((await request.post(`/api/specs/${spec.id}/start`)).ok()).toBe(true)
  await select(page, project.name, requirement.title)
  const requirementNode = page.getByRole('button', { name: requirement.title, exact: true })
  const specNode = page.getByRole('button', { name: `打开 Spec ${spec.title}`, exact: true })
  const requirementStatus = requirementNode.locator('.node-status')
  const specStatus = specNode.locator('.node-status')
  await expect(specStatus).toHaveAttribute('data-state', 'running')
  await expect(specStatus.locator('svg')).toHaveClass(/spin/)
  await expect(requirementStatus).toHaveCount(0)
  await expect(specNode.locator('.lucide-waypoints')).toHaveCount(1)
  await page.screenshot({
    path: 'test-results/sidebar-generating-desktop.png',
    animations: 'disabled',
    fullPage: true,
  })
  await specNode.click()
  await expect(page.getByRole('button', { name: '停止执行', exact: true })).toBeVisible()
  const composer = page.getByRole('textbox', { name: '发送消息', exact: true })
  await composer.fill('先澄清')
  await composer.press('Enter')
  await expect(page.getByText('已排队，本轮执行结束后发送')).toBeVisible()
  await requirementNode.click()
  const inbox = `/api/sessions/${spec.session_id}/inbox`
  expect(streams).toBe(1)
  streams = 0
  await page.reload()
  await specNode.click()
  await expect(page.getByText('已排队，本轮执行结束后发送')).toBeVisible()
  await expect(page.getByRole('button', { name: '发送指导', exact: true })).toBeDisabled()
  await page.screenshot({ path: 'test-results/spec-queue-restored.png' })
  await requirementNode.click()
  unlinkSync(join(directory, 'hold-planning'))
  await expect.poll(async () => {
    const data = await (await request.get(inbox)).json()
    return data.messages.find((m: { body: string }) => m.body === '先澄清')?.state
  }).toBe('delivered')
  await expect(specStatus).toHaveCount(0)
  expect(
    (
      await request.post(`/api/specs/${spec.id}/chat`, {
        data: { prompt: '信息已补充', request_id: randomUUID() },
      })
    ).ok(),
  ).toBe(true)
  await expect(specStatus).toHaveAttribute('data-state', 'ready')
  expect(
    (await request.post(`/api/specs/${spec.id}/action`, { data: { action: 'pause' } })).ok(),
  ).toBe(true)
  await expect(specStatus).toHaveAttribute('data-state', 'ready')
  await expect(specStatus).toHaveAttribute('aria-label', '可进入下一阶段')
  await expectStatusNextToTitle(specNode)
  await page.screenshot({
    path: 'test-results/sidebar-ready-desktop.png',
    animations: 'disabled',
    fullPage: true,
  })
  await expect(requirementStatus).toHaveCount(0)
  await specNode.click()
  const specWorkspace = page.getByRole('region', { name: 'Spec 工作区', exact: true })
  await expect(specStatus).toHaveAttribute('data-state', 'paused')
  const stoppedDot = specWorkspace
    .getByRole('tab', { name: '需求', exact: true })
    .locator('.spec-document-state')
  await expect(stoppedDot).toHaveAttribute('aria-label', '已停止，未完成')
  expect(
    await stoppedDot.evaluate((dot) => getComputedStyle(dot, '::before').backgroundColor),
  ).toBe(await themeColor(page, 'secondary'))
  await specWorkspace.getByRole('button', { name: '消除已停止或暂停提示' }).click()
  await expect(specStatus).toHaveCount(0)
  await requirementNode.click()
  const { run } = await (
    await request.post(`/api/specs/${spec.id}/chat`, {
      data: {
        prompt: 'fixture-approval',
        request_id: randomUUID(),
      },
    })
  ).json()
  await expect(specStatus).toHaveAttribute('data-state', 'waiting')
  await expect(requirementStatus).toHaveCount(0)
  await page.getByRole('button', { name: '与codex对话', exact: true }).click()
  await expect(specStatus).toHaveAttribute('data-state', 'waiting')
  await page.screenshot({
    path: 'test-results/sidebar-interaction-desktop.png',
    animations: 'disabled',
    fullPage: true,
  })
  await page.setViewportSize({ width: 390, height: 844 })
  await page.getByRole('button', { name: '展开侧栏', exact: true }).click()
  await expect(specStatus).toBeVisible()
  await expect(requirementStatus).toHaveCount(0)
  await page.screenshot({
    path: 'test-results/sidebar-interaction-mobile.png',
    animations: 'disabled',
    fullPage: true,
  })
  const record = await (await request.get(`/api/runs/${run.run_id}`)).json()
  const interaction = record.events.findLast(
    (item: { event: { type: string } }) => item.event.type === 'interaction',
  ).event
  const workflow = await (await request.get('/api/specs')).json()
  expect(workflow.execution_runs[spec.id]).toContainEqual({
    id: run.run_id,
    state: 'waiting_approval',
    interaction_id: interaction.interaction_id,
  })
  expect(
    (
      await request.post(`/api/runs/${run.run_id}/reply`, {
        data: {
          attempt_id: run.attempt_id,
          command_id: randomUUID(),
          interaction_id: interaction.interaction_id,
          response: { option_id: 'allow' },
        },
      })
    ).ok(),
  ).toBe(true)
  await expect(specStatus).toHaveAttribute('data-state', 'ready')
  await expect(requirementStatus).toHaveCount(0)
  await expectStatusNextToTitle(specNode)
  await page.screenshot({
    path: 'test-results/sidebar-ready-mobile.png',
    animations: 'disabled',
    fullPage: true,
  })
  expect(
    (
      await request.post(`/api/specs/${spec.id}/chat`, {
        data: {
          prompt: 'fixture-crash',
          request_id: randomUUID(),
        },
      })
    ).ok(),
  ).toBe(true)
  await expect(specStatus).toHaveAttribute('data-state', 'failed')
  await expect(requirementStatus).toHaveCount(0)
  await specNode.click()
  await page.getByRole('button', { name: 'Spec', exact: true }).click()
  await specWorkspace.getByRole('button', { name: '消除执行异常提示' }).click()
  await expect(specWorkspace.getByText(/主 Agent 执行失败/)).toBeVisible()
  await page.getByRole('button', { name: '展开侧栏', exact: true }).click()
  await expect(specStatus).toHaveCount(0)
  expect(streams).toBe(1)

  await page.setViewportSize({ width: 1440, height: 900 })
  const before = await (await request.get(`/api/specs/${spec.id}/sessions`)).json()
  await page.getByRole('button', { name: '新对话', exact: true }).click()
  await expect(specWorkspace.getByText(/主 Agent 执行失败/)).toHaveCount(0)
  const fresh = await (await request.get(`/api/specs/${spec.id}/sessions`)).json()
  expect(fresh.session_id).not.toBe(before.session_id)
  expect(fresh.runs).toEqual([])
  await page.reload()
  await expect(specWorkspace).toBeVisible()
  await expect(specWorkspace.getByText(/主 Agent 执行失败/)).toHaveCount(0)
  const reloaded = await (await request.get('/api/specs')).json()
  expect(reloaded.specs.find((item: { id: string }) => item.id === spec.id).error).toBeNull()
  const previous = await (
    await request.get(`/api/specs/${spec.id}/sessions?session_id=${before.session_id}`)
  ).json()
  expect(previous.runs[0].run.state).toBe('failed')

  await page.route(
    `**/api/specs/${spec.id}/chat`,
    (route) => route.fulfill({ status: 400, json: { error: '模拟文档审阅失败' } }),
    { times: 1 },
  )
  const artifact = `/api/artifacts/${spec.id}/requirements.md`
  const { content } = await (await request.get(artifact)).json()
  await specWorkspace.getByRole('button', { name: '编辑', exact: true }).click()
  await replaceMarkdown(
    page,
    specWorkspace.getByRole('textbox', { name: 'Spec 文档' }),
    `${content}\n\n保留这次文档编辑。`,
  )
  await specWorkspace.getByRole('button', { name: '保存', exact: true }).click()
  await expect(specWorkspace.getByText(/模拟文档审阅失败/)).toBeVisible()
  await page.getByRole('button', { name: '新对话', exact: true }).click()
  await expect(specWorkspace.getByText(/模拟文档审阅失败/)).toHaveCount(0)
  expect((await (await request.get(artifact)).json()).content).toContain('保留这次文档编辑。')
})

test('a failed Spec task in Todo warns both nodes and clears after retry', async ({
  page,
  request,
}) => {
  const { project, requirement } = await projectWithSpec(request, '异常任务汇总')
  const { spec } = await (
    await request.post('/api/specs', {
      data: {
        requirement_id: requirement.id,
        title: '交接异常',
        description: '验证异常提示',
        start: true,
      },
    })
  ).json()
  await expect
    .poll(async () => {
      const history = await (
        await request.get(`/api/agents/pi/history?session_id=${spec.session_id}`)
      ).json()
      return history.runs[0]?.run.state
    })
    .toBe('completed')
  for (const [action, phase] of [
    ['approve_requirements', 'design'],
    ['approve_design', 'tasks'],
  ]) {
    expect((await request.post(`/api/specs/${spec.id}/action`, { data: { action } })).ok()).toBe(
      true,
    )
    await expect
      .poll(
        async () =>
          (await (await request.get('/api/specs')).json()).specs.find(
            (item: { id: string }) => item.id === spec.id,
          ).phase,
      )
      .toBe(phase)
  }
  const missingHandoff = join(
    dirname(project.directories[0]),
    'specs',
    spec.directory,
    'missing-handoff-once',
  )
  writeFileSync(missingHandoff, '')
  expect(
    (await request.post(`/api/specs/${spec.id}/action`, { data: { action: 'build' } })).ok(),
  ).toBe(true)
  await select(page, project.name, requirement.title)
  const card = page.locator('.task-card')
  await expect(card).toHaveCount(1)
  const requirementStatus = page
    .getByRole('button', { name: requirement.title, exact: true })
    .locator('.node-status')
  const specStatus = page
    .getByRole('button', { name: `打开 Spec ${spec.title}`, exact: true })
    .locator('.node-status')
  await card.getByRole('button', { name: '开始任务', exact: true }).click()
  await expect(card.locator('.queue-error')).toContainText('artifacts are invalid')
  await expect(requirementStatus).toHaveAttribute('data-state', 'failed')
  await expect(specStatus).toHaveAttribute('data-state', 'failed')
  await expect(requirementStatus).toHaveAttribute('aria-label', '执行异常')
  await expect(requirementStatus.locator('svg')).toHaveAttribute(
    'class',
    await specStatus.locator('svg').getAttribute('class'),
  )
  await page.reload()
  await expect(requirementStatus).toHaveAttribute('data-state', 'failed')
  await card.getByRole('button', { name: '消除执行异常提示' }).click()
  await expect(requirementStatus).toHaveCount(0)
  await expect(specStatus).toHaveCount(0)
  await page.reload()
  await expect(card.locator('.queue-error')).toContainText('artifacts are invalid')
  await expect(card.getByRole('button', { name: '消除执行异常提示' })).toHaveCount(0)
  await expect(requirementStatus).toHaveCount(0)
  writeFileSync(missingHandoff, '')
  await page.getByRole('button', { name: `打开 Spec ${spec.title}`, exact: true }).click()
  await page.getByRole('tab', { name: '任务', exact: true }).click()
  const retry = page
    .locator('.spec-task-item')
    .getByRole('button', { name: '重试任务', exact: true })
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 900 })
    if (width === 390) await page.getByRole('button', { name: 'Spec', exact: true }).click()
    await expect(retry).toBeVisible()
    expect(
      await retry.evaluate((button) => {
        const label = button.previousElementSibling
        if (label?.textContent !== '已暂停') return false
        const status = label.getBoundingClientRect()
        const control = button.getBoundingClientRect()
        return (
          control.left >= status.right &&
          Math.abs(control.top + control.height / 2 - status.top - status.height / 2) <= 1
        )
      }),
    ).toBe(true)
  }
  await retry.click()
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.getByRole('button', { name: requirement.title, exact: true }).click()
  await expect(card.getByRole('button', { name: '消除执行异常提示' })).toBeVisible()
  await expect(requirementStatus).toHaveAttribute('data-state', 'failed')
  await card.getByRole('button', { name: '重试任务', exact: true }).click()
  const completed = page.locator('.task-group-done .task-card')
  await expect(completed).toHaveCount(1)
  await completed.getByRole('button', { name: '展开', exact: true }).click()
  await expect(completed.locator('.task-card-drawer')).toContainText('已完成')
  await expect(requirementStatus).toHaveCount(0)
  await expect(specStatus.and(page.locator('[data-state="failed"]'))).toHaveCount(0)
})

test('group mentions and quotes stay in group sessions', async ({ page, request }) => {
  const { project, requirement } = await projectWithSpec(request, '群聊会话路由')
  expect(
    (
      await request.post('/api/agents/roles', {
        data: {
          main_agent: 'codex',
          coding_agents: ['pi'],
          review_agents: ['codex'],
          automatic: false,
        },
      })
    ).ok(),
  ).toBe(true)
  const { task } = await (
    await request.post('/api/tasks', {
      data: { requirement_id: requirement.id, title: '验证指定会话', role: 'coding', agent: 'pi' },
    })
  ).json()
  expect(
    (await request.post(`/api/tasks/${task.id}/action`, { data: { action: 'start' } })).ok(),
  ).toBe(true)
  await expect
    .poll(async () => (await (await request.get(`/api/tasks/${task.id}`)).json()).task.status)
    .toBe('done')
  const path = `/api/requirements/${requirement.id}/chat`
  const history = async () => (await request.get(path)).json()
  await select(page, project.name, requirement.title)
  const group = page.getByRole('region', { name: '需求群聊' })
  const reply = group.getByRole('button', { name: '取消引用' })
  const composer = group.getByRole('textbox', { name: '发送消息', exact: true })
  const send = group.getByRole('button', { name: '发送消息按钮' })
  await expect(group.getByLabel('对话对象', { exact: true })).toHaveCount(0)
  await composer.fill('@pi')
  await group
    .getByRole('listbox', { name: '选择要 @ 的 Agent' })
    .getByRole('option', { name: /(?:^| )pi(?: |$)/ })
    .click()
  await page.keyboard.insertText('@验证指定')
  await group
    .getByRole('listbox', { name: '选择要 @ 的 Agent' })
    .getByRole('option', { name: /验证指定会话/ })
    .click()
  await page.keyboard.insertText('安排任务')
  await send.click()
  await expect
    .poll(async () =>
      (await history()).messages.some(
        (item: { coordinator?: boolean; kind: string; agent_id?: string }) =>
          item.kind === 'assistant' && !item.coordinator && item.agent_id === 'pi',
      ),
    )
    .toBe(true)
  expect(
    (await history()).messages.some((item: { parts?: { type: string; id?: string }[] }) =>
      item.parts?.some((part) => part.type === 'reference' && part.id === task.id),
    ),
  ).toBe(true)
  await composer.fill('直接讨论')
  await send.click()
  await expect
    .poll(async () =>
      (await history()).messages.some(
        (item: { kind: string; agent_id?: string }) =>
          item.kind === 'assistant' && item.agent_id === 'codex',
      ),
    )
    .toBe(true)
  const original = (await history()).messages.find(
    (item: { kind: string; agent_id?: string }) =>
      item.kind === 'assistant' && item.agent_id === 'pi',
  )
  const originalMessage = group.locator(`[data-message-anchor="${original.id}"]`)
  await originalMessage.hover()
  await originalMessage.getByRole('button', { name: '引用消息' }).click()
  await expect(reply).toBeVisible()
  await composer.fill('解释这次任务的结果')
  await send.click()
  await expect
    .poll(async () => {
      const items = (await history()).messages
      const user = items.find((item: { content: string }) => item.content === '解释这次任务的结果')
      return (
        user?.reply_to === original.id &&
        items.some(
          (item: { reply_to: string; agent_id: string; target_task_id?: string }) =>
            item.reply_to === user.id && item.agent_id === 'pi' && !item.target_task_id,
        )
      )
    })
    .toBe(true)
  await expect(reply).toHaveCount(0)
  await page.reload()
  const quoted = group.locator('.own').filter({ hasText: '解释这次任务的结果' })
  await quoted.getByRole('button', { name: /pi/ }).click()
  await expect(originalMessage).toHaveClass(/is-quote-highlighted/)
  const decision = await (await request.get('/api/decision/settings')).json()
  expect(decision.enabled).toBe(false)
  expect(
    (
      await request.put('/api/decision/settings', {
        data: {
          enabled: false,
          url: decision.url,
          model: decision.model,
          headers: decision.headers,
        },
      })
    ).ok(),
  ).toBe(true)
  await composer.fill('新的群聊话题')
  await send.click()
  await expect
    .poll(async () => {
      const items = (await history()).messages
      const user = items.find((item: { content: string }) => item.content === '新的群聊话题')
      return items.some(
        (item: { reply_to: string; agent_id: string }) =>
          item.reply_to === user?.id && item.agent_id === 'codex',
      )
    })
    .toBe(true)
  await composer.fill('通过菜单创建任务')
  await group.getByRole('button', { name: '添加或创建' }).click()
  await page.getByRole('menuitem', { name: /创建任务/ }).click()
  await expect(group.getByLabel('任务标题')).toHaveValue('通过菜单创建任务')
  await group.getByRole('combobox', { name: '执行人' }).click()
  await page.getByRole('option', { name: 'pi', exact: true }).click()
  await group.getByRole('button', { name: '仅创建', exact: true }).click()
  await expect
    .poll(async () => {
      const data = await (await request.get(`/api/tasks?requirement_id=${requirement.id}`)).json()
      return data.tasks.some(
        (item: { title: string; preferred_agent: string }) =>
          item.title === '通过菜单创建任务' && item.preferred_agent === 'pi',
      )
    })
    .toBe(true)
})

test('System One route confirmation creates one task without coordinator dispatch', async ({
  page,
  request,
}, testInfo) => {
  const { project, requirement } = await projectWithSpec(request, '决策群聊')
  expect(
    (
      await request.post('/api/agents/roles', {
        data: {
          main_agent: 'codex',
          coding_agents: ['pi'],
          review_agents: ['codex'],
          automatic: false,
        },
      })
    ).ok(),
  ).toBe(true)
  const original = await request.get('/api/decision/settings')
  expect(original.ok()).toBe(true)
  const saved = await original.json()
  expect(saved.api_key_hint).toBeNull()
  let calls = 0
  const server = createServer(async (req, res) => {
    calls++
    const chunks: Buffer[] = []
    for await (const chunk of req) chunks.push(Buffer.from(chunk))
    const body = JSON.parse(Buffer.concat(chunks).toString())
    const answers = Object.fromEntries(
      Object.entries(body.questions as Record<string, { criteria: Record<string, string> }>).map(
        ([key, question]) => {
          const choice =
            key === 'intent'
              ? 'create_task'
              : key === 'atomic'
                ? 'yes'
                : key === 'interaction'
                  ? 'single'
                  : key === 'continuity'
                    ? 'new'
                    : 'none'
          return [
            key,
            {
              type: 'choice',
              choice,
              confidence: 0.99,
              probabilities: Object.fromEntries(
                Object.keys(question.criteria).map((option) => [option, option === choice ? 1 : 0]),
              ),
            },
          ]
        },
      ),
    )
    res.writeHead(200, { 'content-type': 'application/json' })
    res.end(JSON.stringify({ answers }))
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  const address = server.address()
  if (!address || typeof address === 'string') throw new Error('mock System One server unavailable')
  try {
    expect(
      (
        await request.put('/api/decision/settings', {
          data: {
            enabled: true,
            require_confirmation: true,
            url: `http://127.0.0.1:${address.port}/systemone`,
            api_key: 'mock',
          },
        })
      ).ok(),
    ).toBe(true)
    await select(page, project.name, requirement.title)
    const group = page.getByRole('region', { name: '需求群聊' })
    const composer = group.getByRole('textbox', { name: '发送消息', exact: true })
    await composer.fill('@pi')
    await group
      .getByRole('listbox', { name: '选择要 @ 的 Agent' })
      .getByRole('option', { name: /(?:^| )pi(?: |$)/ })
      .click()
    await page.keyboard.insertText('实现登录')
    await group.getByRole('button', { name: '发送消息按钮' }).click()
    await expect(group.getByRole('button', { name: '仅创建', exact: true })).toBeVisible()
    await page.reload()
    await expect(group.getByRole('button', { name: '仅创建', exact: true })).toBeVisible()
    await page.screenshot({ path: testInfo.outputPath('pending.png') })
    await group.getByRole('button', { name: '仅创建', exact: true }).click()
    await expect(group.getByText('已创建任务，首选执行人 pi', { exact: true })).toBeVisible()
    await expect(group.getByRole('button', { name: '仅创建', exact: true })).toHaveCount(0)
    await expect(group.getByRole('button', { name: '创建并执行', exact: true })).toHaveCount(0)
    await page.screenshot({ path: testInfo.outputPath('confirmed.png') })
    await expect
      .poll(async () => {
        const data = await (await request.get(`/api/tasks?requirement_id=${requirement.id}`)).json()
        return data.tasks.filter(
          (task: { preferred_agent: string; title: string }) =>
            task.preferred_agent === 'pi' && task.title.includes('实现登录'),
        ).length
      })
      .toBe(1)
    const history = await (await request.get(`/api/requirements/${requirement.id}/chat`)).json()
    expect(
      history.messages.filter((message: { kind: string }) => message.kind === 'assistant'),
    ).toHaveLength(0)
    const audit = await (
      await request.get(`/api/requirements/${requirement.id}/chat/decision-audit`)
    ).json()
    expect(audit.entries[0].decision.answers.intent.choice).toBe('create_task')
    expect(audit.entries).toHaveLength(1)
    expect(calls).toBe(1)
  } finally {
    try {
      const restored = await request.put('/api/decision/settings', {
        data: {
          enabled: saved.enabled,
          require_confirmation: saved.require_confirmation,
          url: saved.url,
          model: saved.model,
          headers: saved.headers,
          api_key: '',
        },
      })
      expect(restored.ok()).toBe(true)
      expect(await restored.json()).toEqual(saved)
    } finally {
      server.closeAllConnections()
      await new Promise<void>((resolve) => server.close(() => resolve()))
    }
  }
})

test('requirement group dispatches selected mentions and records one public OpenViking session', async ({
  page,
  request,
}) => {
  const { project, requirement } = await projectWithSpec(request, '群聊协作')
  const { agents } = await (await request.get('/api/agents')).json()
  const runtime = dirname(agents.find((agent: { name: string }) => agent.name === 'pi').directory)
  const settings = await (await request.get('/api/openviking/settings')).json()
  const connection = JSON.parse(
    readFileSync(join(runtime, settings.url ? 'memory.json' : 'ov-connection.json'), 'utf8'),
  )
  if (!settings.url)
    expect((await request.put('/api/openviking/settings', { data: connection })).ok()).toBe(true)
  for (const [name, provider, peer] of [
    ['Chris', 'pi', 'chris-peer'],
    ['Mina', 'codex', 'mina-peer'],
  ]) {
    const { skills: _skills, ...base } = agents.find(
      (agent: { name: string }) => agent.name === provider,
    )
    expect(
      (
        await request.post('/api/agents', {
          data: {
            ...base,
            name,
            memory: { provider: 'openviking', base_path: `viking://~/peers/${peer}/memories` },
          },
        })
      ).ok(),
    ).toBe(true)
    expect(
      (await request.post(`/api/agents/${name}/availability`, { data: { enabled: true } })).ok(),
    ).toBe(true)
  }
  expect(
    (
      await request.post('/api/agents/roles', {
        data: {
          main_agent: null,
          coding_agents: ['pi'],
          review_agents: ['codex'],
          automatic: false,
        },
      })
    ).ok(),
  ).toBe(true)

  await select(page, project.name, requirement.title)
  const group = page.getByRole('region', { name: '需求群聊', exact: true })
  const members = group.getByRole('list', { name: '群聊成员' })
  await expect(members.getByRole('listitem')).toContainText(['Chris', 'Mina', 'codex', 'pi'])
  await expect(group.getByRole('button', { name: /新对话|会话历史/ })).toHaveCount(0)
  const composer = group.getByRole('textbox', { name: '发送消息', exact: true })
  const timeline = group.getByRole('log', { name: '群聊记录', exact: true })
  const pick = group.getByRole('listbox', { name: '选择要 @ 的 Agent' })
  const send = group.getByRole('button', { name: '发送消息按钮', exact: true })
  const path = `/api/requirements/${requirement.id}/chat`
  async function history() {
    return (await request.get(path)).json()
  }

  await composer.fill('@Chris')
  await expect(pick.getByRole('option', { name: /Chris/ })).toBeVisible()
  await composer.press('Escape')
  await expect(send).toBeDisabled()
  await expect(timeline.locator('.group-mention')).toHaveCount(0)
  expect((await history()).executions).toEqual([])
  for (let index = 0; index < 11; index++) {
    expect(
      (
        await request.post(path, {
          data: {
            request_id: randomUUID(),
            parts: [{ type: 'text', text: `最近消息 ${index}` }],
          },
        })
      ).ok(),
    ).toBe(true)
  }
  // Escape intentionally dismisses completion until a new edit occurs.
  await composer.fill('')
  await composer.fill('@Chris')
  await pick.getByRole('option', { name: /Chris/ }).click()
  await page.keyboard.insertText('@Mina')
  await pick.getByRole('option', { name: /Mina/ }).click()
  await page.keyboard.insertText('请分别回复')
  await expect(composer.locator('.group-mention')).toHaveText(['@Chris', '@Mina'])
  const submitted = page.waitForResponse(
    (response) => response.url().endsWith(path) && response.request().method() === 'POST',
  )
  await send.click()
  const response = await submitted
  const { message_id } = await response.json()
  const original = response.request().postDataJSON()
  const replay = await request.post(path, { data: original })
  expect((await replay.json()).message_id).toBe(message_id)
  const changed = { ...original, parts: original.parts.slice(1) }
  expect((await request.post(path, { data: changed })).ok()).toBe(false)
  await expect(timeline.locator('.group-mention')).toHaveText(['@Chris', '@Mina'])

  async function replies(replyTo: string) {
    return (await history()).messages.filter(
      (message: { kind: string; reply_to: string }) =>
        message.kind === 'assistant' && message.reply_to === replyTo,
    )
  }
  await expect.poll(async () => (await replies(message_id)).length).toBe(2)
  const initial = await replies(message_id)
  expect(initial.map((reply: { agent_id: string }) => reply.agent_id).sort()).toEqual([
    'Chris',
    'Mina',
  ])
  for (const reply of initial) {
    const { prompt } = await (await request.get(`/api/runs/${reply.record.run.run_id}`)).json()
    expect(prompt).toBe('@Chris @Mina 请分别回复')
  }
  const resend = await request.post(path, {
    data: {
      request_id: randomUUID(),
      parts: [
        { type: 'mention', agent_id: 'Chris' },
        { type: 'text', text: '继续讨论' },
      ],
    },
  })
  const { message_id: followup } = await resend.json()
  await expect.poll(async () => (await replies(followup)).length).toBe(1)
  const second = (await replies(followup))[0]
  expect(second.record.run.session_id).toBe(
    initial.find((reply: { agent_id: string }) => reply.agent_id === 'Chris').record.run.session_id,
  )
  expect((await (await request.get('/api/agents/Chris/history')).json()).sessions).toEqual([])

  const direct = await request.post(path, {
    data: {
      request_id: randomUUID(),
      parts: [{ type: 'text', text: '添加任务：测试群系统消息' }],
    },
  })
  const { message_id: taskId } = await direct.json()
  expect(
    (await request.post(`/api/tasks/${taskId}/action`, { data: { action: 'start' } })).ok(),
  ).toBe(true)

  async function recordings() {
    const { result } = await (
      await request.get(`${connection.url}/api/v1/sessions`, {
        headers: { 'x-api-key': connection.api_key },
      })
    ).json()
    return result.filter((session: { session_id: string }) =>
      session.session_id.startsWith('rein-group-p-qun-liao-xie-zuo--r-qun-liao-xie-zuo-xu-qiu--'),
    )
  }
  await expect
    .poll(
      async () => {
        const session = (await recordings())[0]
        return session?.messages
          .filter((msg: { peer_id?: string }) => msg.peer_id)
          .map((msg: { peer_id: string }) => msg.peer_id)
      },
      { timeout: 12000 },
    )
    .toEqual(expect.arrayContaining(['chris-peer', 'mina-peer', 'rein-system']))
  const saved = await recordings()
  expect(saved).toHaveLength(1)
  expect(
    saved[0].messages.filter((msg: { turn_id: string }) => msg.turn_id === message_id),
  ).toHaveLength(1)
  expect(
    saved[0].messages.some((msg: { content: string }) =>
      msg.content.includes('RECENT GROUP MESSAGES'),
    ),
  ).toBe(false)
  await page.reload()
  await expect(timeline.locator('.own .group-mention')).toHaveText(['@Chris', '@Mina', '@Chris'])
})

test('task notices stay in requirement chat and out of current, new and historical Spec conversations', async ({ page, request }) => {
  const { project, requirement } = await projectWithSpec(request, 'Spec 任务通知')
  const created = await request.post('/api/specs', {
    data: {
      requirement_id: requirement.id,
      title: '计算器功能',
      description: '实现基础计算器',
      start: true,
    },
  })
  await expect(created).toBeOK()
  const { spec } = await created.json()
  const path = `/api/specs/${spec.id}/sessions`
  const history = async () => await (await request.get(path)).json()
  await expect.poll(async () => (await history()).runs[0]?.run.state).toBe('completed')
  for (const [prompt, phase] of [
    ['确认需求，继续设计', 'design'],
    ['确认设计，拆分任务', 'tasks'],
    ['确认任务，开始构建', 'building'],
  ]) {
    const response = await request.post(`/api/specs/${spec.id}/chat`, {
      data: { prompt, request_id: randomUUID(), session_id: spec.session_id },
    })
    await expect(response).toBeOK()
    await expect.poll(async () => (await history()).runs[0]?.run.state).toBe('completed')
    await expect
      .poll(async () => {
        const workflow = await (await request.get('/api/specs')).json()
        return workflow.specs.find((item: { id: string }) => item.id === spec.id)?.phase
      })
      .toBe(phase)
  }
  const { tasks } = await (await request.get('/api/tasks')).json()
  const task = tasks.find((item: { spec_id: string }) => item.spec_id === spec.id)
  await expect(
    await request.post(`/api/tasks/${task.id}/action`, { data: { action: 'start' } }),
  ).toBeOK()
  await select(page, project.name, requirement.title)
  await expect(page.locator('[data-task-message="started"]').first()).toBeVisible()
  const { messages } = await (await request.get(`/api/tasks?requirement_id=${requirement.id}`)).json()
  const started = messages.find((item: { task_id: string; kind: string }) =>
    item.task_id === task.id && item.kind === 'started')
  expect(started.spec_id).toBe(spec.id)
  expect(started).not.toHaveProperty('session_id')
  expect(started).not.toHaveProperty('memory_sessions')
  await page.getByRole('button', { name: '打开 Spec 计算器功能', exact: true }).click()
  const chat = page.getByRole('region', { name: 'Agent 对话', exact: true })
  const notices = chat.locator('[data-task-message]')
  const planning = chat.getByRole('log').getByText('确认需求，继续设计', { exact: true })
  await expect(planning).toBeVisible()
  await expect(notices).toHaveCount(0)
  await expect(chat.getByRole('log')).not.toContainText(started.content)
  await chat.getByRole('button', { name: '新对话', exact: true }).click()
  await expect.poll(async () => (await history()).session_id).not.toBe(spec.session_id)
  await expect(notices).toHaveCount(0)
  await expect(chat.getByText('与 pi 开始对话', { exact: true })).toBeVisible()
  await page.reload()
  await expect(chat.getByText('与 pi 开始对话', { exact: true })).toBeVisible()
  await expect(notices).toHaveCount(0)
  await chat.getByRole('button', { name: '会话历史', exact: true }).click()
  await chat.getByText('实现基础计算器', { exact: true }).click()
  await expect(planning).toBeVisible()
  await expect(notices).toHaveCount(0)
  await expect(chat.getByRole('log')).not.toContainText(started.content)
})

test('Chinese Spec titles use ASCII OpenViking sessions for new and historical conversations', async ({
  page,
  request,
}) => {
  const { project, requirement } = await projectWithSpec(request, '历史验证')
  const { agents } = await (await request.get('/api/agents')).json()
  const { skills: _skills, ...base } = agents.find((agent: { name: string }) => agent.name === 'pi')
  const settings = await (await request.get('/api/openviking/settings')).json()
  const connection = JSON.parse(
    readFileSync(
      join(dirname(base.directory), settings.url ? 'memory.json' : 'ov-connection.json'),
      'utf8',
    ),
  )
  if (!settings.url)
    expect((await request.put('/api/openviking/settings', { data: connection })).ok()).toBe(true)
  const name = 'spec-ov-chinese'
  expect(
    (
      await request.post('/api/agents', {
        data: {
          ...base,
          name,
          memory: {
            provider: 'openviking',
            base_path: 'viking://~/peers/spec-ov-chinese/memories',
          },
        },
      })
    ).ok(),
  ).toBe(true)
  expect(
    (await request.post(`/api/agents/${name}/availability`, { data: { enabled: true } })).ok(),
  ).toBe(true)
  expect(
    (
      await request.post('/api/agents/roles', {
        data: {
          main_agent: name,
          coding_agents: ['pi'],
          review_agents: ['codex'],
          automatic: false,
        },
      })
    ).ok(),
  ).toBe(true)
  const { spec } = await (
    await request.post('/api/specs', {
      data: {
        requirement_id: requirement.id,
        title: '计算器功能',
        description: '验收历史',
        start: true,
      },
    })
  ).json()
  const path = `/api/specs/${spec.id}/sessions`
  async function history() {
    return (await request.get(path)).json()
  }
  await expect.poll(async () => (await history()).runs[0]?.run.state).toBe('completed')
  const initial = await history()
  const old = initial.session_id
  async function ovSession(turn: string): Promise<string | undefined> {
    const { result } = await (
      await request.get(`${connection.url}/api/v1/sessions`, {
        headers: { 'x-api-key': connection.api_key },
      })
    ).json()
    return result.find((session: { messages: { turn_id: string }[] }) =>
      session.messages.some((message) => message.turn_id === turn),
    )?.session_id
  }
  const pattern =
    /^rein-p-li-shi-yan-zheng--r-li-shi-yan-zheng-xu-qiu--s-ji-suan-qi-gong-neng--[0-9a-f]{32}$/
  const oldRun = initial.runs[0].run.run_id
  await expect.poll(() => ovSession(oldRun)).toMatch(pattern)
  await select(page, project.name, requirement.title)
  await page.getByRole('button', { name: '打开 Spec 计算器功能', exact: true }).click()
  const composer = page.getByRole('textbox', { name: '发送消息', exact: true })
  let releaseSwitch!: () => void
  const pendingSwitch = new Promise<void>((resolve) => {
    releaseSwitch = resolve
  })
  await page.route(`**${path}`, async (route) => {
    if (route.request().method() === 'POST') await pendingSwitch
    await route.continue()
  })
  try {
    await page.getByRole('button', { name: '新对话', exact: true }).click()
    await expect(composer).toBeDisabled()
  } finally {
    releaseSwitch()
  }
  await expect.poll(async () => (await history()).session_id).not.toBe(old)
  await composer.fill('新会话验证')
  await composer.press('Enter')
  await expect.poll(async () => (await history()).runs[0]?.run.state).toBe('completed')
  const current = await history()
  const newRun = current.runs[0].run.run_id
  await expect.poll(() => ovSession(newRun)).toMatch(pattern)
  expect(await ovSession(newRun)).not.toBe(await ovSession(oldRun))
  await page.getByRole('button', { name: '会话历史', exact: true }).click()
  const panel = page.getByRole('region', { name: '会话历史', exact: true })
  const title = '验收历史'
  await panel.getByText(title, { exact: true }).hover()
  await panel.getByRole('button', { name: `删除会话 ${title}`, exact: true }).click()
  await panel.getByRole('checkbox', { name: '同时删除 OpenViking 会话' }).check()
  await panel
    .getByRole('group', { name: '确认删除会话' })
    .getByRole('button', { name: '删除', exact: true })
    .click()
  await expect(panel.getByText(title, { exact: true })).toHaveCount(0)
  expect((await history()).sessions.map((session: { id: string }) => session.id)).toEqual([
    current.session_id,
  ])
  expect(await ovSession(oldRun)).toBeUndefined()
  expect(await ovSession(newRun)).toMatch(pattern)
})

test('settings menus work in roles and data privacy', async ({ page }) => {
  await page.goto('/')
  await page.getByRole('button', { name: '个人菜单', exact: true }).click()
  await page.getByRole('menuitem', { name: '设置', exact: true }).click()
  await page.getByRole('button', { name: 'Agent 角色', exact: true }).click()
  await chooseSetting(page, '自动返修熔断上限', '连续未通过 5 轮后暂停')
  await expect(page.getByRole('combobox', { name: '自动返修熔断上限' })).toContainText('5 轮')
  await page.getByRole('button', { name: '数据与隐私' }).click()
  await chooseSetting(page, '操作日志保留时间', '90 天')
  await expect(page.getByRole('combobox', { name: '操作日志保留时间' })).toHaveText('90 天')
})

test('one main Agent handles planning and system management', async ({ page, request }) => {
  const before = (await (await request.get('/api/agents/roles')).json()).settings
  try {
    await page.goto('/')
    await page.getByRole('button', { name: '个人菜单', exact: true }).click()
    await page.getByRole('menuitem', { name: '设置', exact: true }).click()
    await page.getByRole('button', { name: 'Agent 角色', exact: true }).click()
    await expect(page.getByLabel('系统主 Agent', { exact: true })).toHaveCount(0)
    await chooseSetting(page, '主 Agent', 'codex')
    await expect(page.getByLabel('允许主 Agent 管理系统')).toHaveCount(0)
    await chooseSetting(page, '讨论人数上限', '5 人')
    await expect(page.getByText(/主 Agent 在私聊中管理项目/)).toBeVisible()
    await page.getByRole('button', { name: '保存角色配置', exact: true }).click()
    await expect
      .poll(async () => (await (await request.get('/api/agents/roles')).json()).settings.main_agent)
      .toBe('codex')
    expect((await (await request.get('/api/agents/roles')).json()).settings.max_discussion_members).toBe(5)
  } finally {
    await request.post('/api/agents/roles', {
      data: before,
    })
  }
})

test('sidebar uses summaries and reloads only the changed resource in the open requirement', async ({
  page,
  request,
}) => {
  const { project, requirement } = await projectWithSpec(request, '按需加载')
  const { requirement: other } = await (
    await request.post('/api/requirements', {
      data: { project_id: project.id, title: '另一条需求' },
    })
  ).json()
  const createSpec = (id: string, title: string) =>
    request.post('/api/specs', { data: { requirement_id: id, title, description: '' } })
  expect((await createSpec(other.id, '其他需求规划')).ok()).toBeTruthy()
  const reads: string[] = []
  const legacy: string[] = []
  page.on('request', (req) => {
    const url = new URL(req.url())
    if (url.pathname.startsWith('/api/workflow')) legacy.push(url.pathname)
    if (req.method() === 'GET' && ['/api/specs', '/api/tasks'].includes(url.pathname))
      reads.push(url.pathname + url.search)
  })
  await page.goto('/')
  await expandProject(page, project.name)
  await expect(page.getByRole('button', { name: '打开 Spec 其他需求规划' })).toBeVisible()
  expect(reads).toEqual([])
  await page.getByRole('button', { name: requirement.title, exact: true }).click()
  const specs = '/api/specs?requirement_id=' + requirement.id
  const tasks = '/api/tasks?requirement_id=' + requirement.id
  await expect.poll(() => reads.slice().sort()).toEqual([specs, tasks])
  expect((await createSpec(other.id, '其他需求新规划')).ok()).toBeTruthy()
  await expect(page.getByRole('button', { name: '打开 Spec 其他需求新规划' })).toBeVisible()
  expect(reads).toHaveLength(2)
  expect(
    (
      await request.post('/api/tasks', {
        data: { requirement_id: requirement.id, title: '新增任务', role: 'coding' },
      })
    ).ok(),
  ).toBeTruthy()
  await expect(page.getByRole('button', { name: '打开任务 新增任务', exact: true })).toBeVisible()
  expect(reads.slice(2)).toEqual([tasks])
  expect(legacy).toEqual([])
})

test('open group chat and Spec request data only when their SSE revision changes', async ({
  page,
  request,
}) => {
  const { project, requirement } = await projectWithSpec(request, '实时更新')
  const { spec } = await (
    await request.post('/api/specs', {
      data: { requirement_id: requirement.id, title: '实时规划', description: '' },
    })
  ).json()
  const chatPath = '/api/requirements/' + requirement.id + '/chat'
  const planPath = '/api/specs/' + spec.id + '/plan'
  const filesPath = '/api/artifacts/' + spec.id + '/'
  const reads = { chat: 0, spec: 0 }
  page.on('request', (req) => {
    if (req.method() !== 'GET') return
    const { pathname } = new URL(req.url())
    if (pathname === chatPath) reads.chat++
    if (pathname === planPath || pathname.startsWith(filesPath)) reads.spec++
  })

  await select(page, project.name, requirement.title)
  await expect.poll(() => reads.chat).toBe(1)
  await expect(page.getByRole('heading', { name: requirement.title })).toBeVisible()
  await page.waitForTimeout(1450)
  expect(reads.chat).toBe(1)

  expect(
    (
      await request.post(chatPath, {
        data: {
          request_id: randomUUID(),
          parts: [{ type: 'text', text: '来自另一位用户的群消息' }],
        },
      })
    ).ok(),
  ).toBeTruthy()
  await expect(page.getByText('来自另一位用户的群消息', { exact: true })).toBeVisible()

  await page.getByRole('button', { name: '打开 Spec 实时规划' }).click()
  await expect.poll(() => reads.spec).toBe(5)
  await page.waitForTimeout(2900)
  expect(reads.spec).toBe(5)

  // Agent and file-editor writes do not pass through the artifact HTTP handler.
  writeFileSync(
    join(dirname(project.directories[0]), 'specs', spec.directory, 'requirements.md'),
    '# 外部修改的需求文档\n',
  )
  await expect(page.getByRole('heading', { name: '外部修改的需求文档' })).toBeVisible()
  expect(reads.spec).toBe(10)
})

test('Spec FIFO delivers twice after closing the only page and restores the original messages', async ({
  page,
  request,
  context,
}, testInfo) => {
  const { project, requirement } = await projectWithSpec(request, '离线规划')
  const { spec } = await (
    await request.post('/api/specs', {
      data: { requirement_id: requirement.id, title: '离线排队', description: '明确目标' },
    })
  ).json()
  const hold = join(dirname(project.directories[0]), 'specs', spec.directory, 'hold-planning')
  writeFileSync(hold, '')
  const inbox = `/api/sessions/${spec.session_id}/inbox`
  const bodies = ['先澄清', '请继续说明']
  try {
    expect((await request.post(`/api/specs/${spec.id}/start`)).ok()).toBe(true)
    await select(page, project.name, requirement.title)
    await page.getByRole('button', { name: '打开 Spec 离线排队', exact: true }).click()
    const composer = page.getByRole('textbox', { name: '发送消息', exact: true })
    await expect(page.getByRole('button', { name: '停止执行', exact: true })).toBeVisible()
    for (const body of bodies) {
      await composer.fill(body)
      await composer.press('Enter')
      await expect(composer).toHaveValue('')
      await expect(page.getByText(body, { exact: true })).toBeVisible()
    }
    const queued = await (await request.get(inbox)).json()
    expect(queued.messages.map((m: { state: string }) => m.state)).toEqual(['queued', 'queued'])
    await page.close()
    unlinkSync(hold)
    await expect
      .poll(async () => {
        const data = await (await request.get(inbox)).json()
        return data.messages.map((m: { state: string }) => m.state)
      })
      .toEqual(['delivered', 'delivered'])
    const data = await (await request.get(inbox)).json()
    expect(data.deliveries).toHaveLength(2)
    for (const [index, delivery] of data.deliveries.entries()) {
      const message = queued.messages[index]
      expect(delivery.message_id).toBe(message.id)
      const run = await (await request.get(`/api/runs/${delivery.run_id}`)).json()
      expect(run.run.spec_turn.spec_id).toBe(spec.id)
      expect(run.prompt).toBe(bodies[index])
      console.log(
        JSON.stringify({
          request: message.idempotency_key,
          inbox: message.id,
          delivery: delivery.id,
          run: delivery.run_id,
          attempt: delivery.attempt_id,
          sequence: run.run.last_sequence,
        }),
      )
    }
    const restored = await context.newPage()
    await select(restored, project.name, requirement.title)
    await restored.getByRole('button', { name: '打开 Spec 离线排队', exact: true }).click()
    for (const body of bodies)
      await expect(restored.getByText(body, { exact: true })).toHaveCount(1)
    await restored.screenshot({ path: testInfo.outputPath('offline-fifo.png') })
  } finally {
    if (existsSync(hold)) unlinkSync(hold)
  }
})

test('group delivery icon explains default, named and all-member routes and discussion', async ({ page, request }) => {
  const { project, requirement } = await projectWithSpec(request, '投递信息')
  await select(page, project.name, requirement.title)
  const group = page.getByRole('region', { name: '需求群聊', exact: true })
  const composer = group.getByRole('textbox', { name: '发送消息', exact: true })
  const send = group.getByRole('button', { name: '发送消息按钮', exact: true })
  const tooltip = page.locator('[role=tooltip]:not(.MuiTooltip-popperClose) .group-delivery-details')
  const inspect = async (text: string, explanation: string) => {
    const post = group.locator('article.own').filter({ hasText: text }).last()
    await expect(post).toBeVisible()
    await composer.hover()
    await expect(post.locator('.hub-message-actions')).toHaveCSS('opacity', '0')
    await post.hover()
    await expect(post.locator('.hub-message-actions')).toHaveCSS('opacity', '1')
    await post.getByRole('button', { name: '查看投递信息' }).hover()
    await expect(tooltip).toContainText(explanation)
  }
  await composer.fill('今天的计划')
  await send.click()
  await inspect('今天的计划', '默认交给群聊主 Agent')
  await expect(tooltip).toContainText('pi')
  await composer.fill('codex 帮我看看这个方案')
  await send.click()
  await inspect('codex 帮我看看这个方案', '开头直接点名')
  await expect(tooltip).toContainText('codex')
  await expect(tooltip).not.toContainText('pi')
  await composer.fill('@所有')
  await group.getByRole('option', { name: /所有人/ }).click()
  await page.keyboard.insertText('请分别回应')
  await expect(group.getByRole('button', { name: '发起讨论' })).toBeVisible()
  await send.click()
  await inspect('请分别回应', '全员邀请')
  await expect(tooltip).toContainText('pi')
  await expect(tooltip).toContainText('codex')
  await composer.fill('所有人开始讨论一个问题')
  await send.click()
  await inspect('所有人开始讨论一个问题', '成员轮流发言')
  await expect(tooltip).toContainText('pi')
  await expect(tooltip).toContainText('codex')
  await group.locator('article.own').filter({ hasText: '所有人开始讨论一个问题' })
    .getByRole('button', { name: '查看投递信息' }).click()
  await composer.hover()
  await expect(tooltip.locator('.group-delivery-row').last()).toContainText('总结', { timeout: 15000 })
  await expect(tooltip.locator('.group-delivery-row').last()).toContainText('已回复', { timeout: 15000 })
  await page.reload()
  await inspect('所有人开始讨论一个问题', '成员轮流发言')
  await expect(tooltip.locator('.group-delivery-row').last()).toContainText('已回复')
})
