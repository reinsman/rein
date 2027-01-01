import { createProject, expandProject } from './resources'
import { randomUUID } from 'node:crypto'
import { mkdirSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { test, expect, type Locator } from '@playwright/test'

for (const provider of ['pi', 'codex']) {
  test(`task description and live ${provider} guidance share the current execution`, async ({
    page,
    request,
  }) => {
    const errors: string[] = []
    page.on('pageerror', (error) => errors.push(error.message))
    const { agents } = await (await request.get('/api/agents')).json()
    const directory = agents.find((agent: { name: string }) => agent.name === provider).directory
    const requirement = { id: randomUUID(), title: `指导 ${provider}`, description: '' }
    const project = {
      id: randomUUID(),
      name: `任务会话 ${provider}`,
      description: '',
      directories: [directory],
      preferred_directory: directory,
      requirements: [requirement],
    }
    await createProject(request, project)
    await request.post('/api/agents/roles', {
      data: { coding_agents: [provider], automatic: false },
    })
    const { task } = await (
      await request.post('/api/tasks', {
        data: {
          requirement_id: requirement.id,
          title: '修复配置回退',
          description:
            '## 目标\n恢复有效的工作目录。\n\n- 保留已有配置\n- 验证空目录边界\n\n```ts\nconst directory = preferred ?? directories[0]\n```',
          role: 'coding',
        },
      })
    ).json()
    writeFileSync(join(dirname(directory), 'tasks', task.directory, 'hold-running'), '')
    await page.goto('/')
    await expandProject(page, project.name)
    await page.getByRole('button', { name: requirement.title, exact: true }).click()
    await page.getByRole('button', { name: '打开任务 修复配置回退', exact: true }).click()
    const detail = page.getByRole('region', { name: '任务详情', exact: true })
    await expect(detail.getByRole('heading', { name: '目标', exact: true })).toBeVisible()
    await expect(detail.getByRole('textbox', { name: '任务说明', exact: true })).toHaveCount(0)
    await detail.getByRole('button', { name: '编辑说明', exact: true }).click()
    const description = detail.getByRole('textbox', { name: '任务说明', exact: true })
    await description.fill('## 目标\n恢复有效的工作目录。\n\n- 保留已有配置\n- 验证空目录边界')
    await detail.getByRole('button', { name: '保存草稿', exact: true }).click()
    await expect(detail.getByRole('button', { name: '保存草稿', exact: true })).toBeDisabled()
    await detail.getByRole('button', { name: '预览说明', exact: true }).click()
    if (provider === 'pi') {
      for (const width of [1440, 390]) {
        await page.setViewportSize({ width, height: 900 })
        await page.waitForTimeout(250)
        await expect
          .poll(() =>
            detail.evaluate((element) => element.getBoundingClientRect().right <= innerWidth + 1),
          )
          .toBe(true)
        await page.screenshot({
          path: `test-results/task-description-${width}.png`,
          animations: 'disabled',
          fullPage: true,
        })
      }
      await page.setViewportSize({ width: 1440, height: 900 })
    }
    await detail.getByRole('tab', { name: 'Agent 会话', exact: true }).click()
    const input = detail.getByRole('textbox', { name: '给任务 Agent 发消息', exact: true })
    await expect(input).toBeDisabled()
    await detail.getByRole('button', { name: '开始任务', exact: true }).click()
    await expect(input).toBeEnabled()
    await expect(detail.getByRole('combobox', { name: '负责人', exact: true })).toHaveText(provider)
    const state = await (await request.get('/api/tasks')).json()
    const running = state.tasks.find((item: { id: string }) => item.id === task.id)
    const readRun = async () => (await request.get(`/api/runs/${running.run_id}`)).json()
    await expect.poll(async () => (await readRun()).run.state).toBe('running')
    const original = await readRun()
    await input.fill('先补齐空目录的测试，再修改回退逻辑。')
    await detail.getByRole('tab', { name: '任务说明', exact: true }).click()
    await expect(detail.getByRole('button', { name: '编辑说明', exact: true })).toHaveCount(0)
    await detail.getByRole('tab', { name: 'Agent 会话', exact: true }).click()
    await expect(input).toHaveValue('先补齐空目录的测试，再修改回退逻辑。')
    await page.keyboard.press('Escape')
    await expect(detail).toHaveCount(0)
    await expect(page.getByRole('dialog', { name: '草稿尚未保存', exact: true })).toHaveCount(0)
    const taskCard = page.getByRole('button', { name: '打开任务 修复配置回退', exact: true })
    await taskCard.click()
    await expect(input).toHaveValue('先补齐空目录的测试，再修改回退逻辑。')
    await page.getByRole('button', { name: `与${provider}对话`, exact: true }).click()
    await expect(detail).toHaveCount(0)
    await page.getByRole('button', { name: requirement.title, exact: true }).click()
    await taskCard.click()
    await expect(input).toHaveValue('先补齐空目录的测试，再修改回退逻辑。')
    async function sendWhileReopening(send: Locator, url: string, submit: () => Promise<void>) {
      const pending = Promise.withResolvers<void>()
      await page.route(
        url,
        async (route) => {
          await pending.promise
          await route.continue()
        },
        { times: 1 },
      )
      try {
        await expect(send).toBeEnabled()
        await submit()
        await detail.getByRole('button', { name: '关闭任务详情', exact: true }).click()
        await taskCard.click()
        await expect(detail.getByRole('button', { name: '排队发送', exact: true })).toBeVisible()
        await expect(detail.getByText('正在发送…', { exact: true })).toBeVisible()
        await expect(send).toBeDisabled()
      } finally {
        pending.resolve()
      }
    }
    // v1 task session disables Steer and routes Queue through backend Session Inbox
    await expect(detail.getByRole('button', { name: '发送指导', exact: true })).toBeDisabled()
    await sendWhileReopening(
      detail.getByRole('button', { name: '排队发送', exact: true }),
      `**/api/sessions/${original.run.session_id}/inbox`,
      () => input.press('Enter'),
    )
    await expect(input).toHaveValue('')
    await expect(
      detail.getByText('先补齐空目录的测试，再修改回退逻辑。', { exact: true }),
    ).toBeVisible()
    await expect(detail.getByText('已排队，本轮执行结束后发送')).toBeVisible()
    const after = await readRun()
    expect(after.run.session_id).toBe(original.run.session_id)
    expect(after.run.attempt_id).toBe(original.run.attempt_id)
    expect(after.run.state).toBe('running')
    const inboxBefore = await (
      await request.get(`/api/sessions/${original.run.session_id}/inbox`)
    ).json()
    expect(
      inboxBefore.messages.some(
        (m: { body: string; state: string }) =>
          m.body === '先补齐空目录的测试，再修改回退逻辑。' && m.state === 'queued',
      ),
    ).toBe(true)
    if (provider === 'pi') {
      for (const width of [1440, 390]) {
        await page.setViewportSize({ width, height: 900 })
        await page.waitForTimeout(250)
        await expect
          .poll(() =>
            input.evaluate((element) => element.getBoundingClientRect().bottom < innerHeight),
          )
          .toBe(true)
        await expect
          .poll(() => detail.evaluate((element) => element.scrollWidth <= element.clientWidth + 1))
          .toBe(true)
        await page.screenshot({
          path: `test-results/task-session-${width}.png`,
          animations: 'disabled',
          fullPage: true,
        })
      }
      await page.setViewportSize({ width: 1440, height: 900 })
    }
    await input.fill('刷新时清空的草稿')
    const reloadDialogs: string[] = []
    page.once('dialog', async (dialog) => {
      reloadDialogs.push(dialog.type())
      await dialog.accept()
    })
    await page.reload()
    expect(reloadDialogs).toEqual([])
    await expect(detail.getByRole('tab', { name: 'Agent 会话', exact: true })).toHaveAttribute(
      'aria-selected',
      'true',
    )
    // Backend Inbox queue survives full page reload!
    await expect(detail.getByText('已排队，本轮执行结束后发送')).toBeVisible()
    await expect(input).toHaveValue('')
    await expect(
      detail.getByText('先补齐空目录的测试，再修改回退逻辑。', { exact: true }),
    ).toBeVisible()
    // Withdraw restores message to input draft
    await detail.getByRole('button', { name: '撤回', exact: true }).click()
    await expect(input).toHaveValue('先补齐空目录的测试，再修改回退逻辑。')
    await input.fill('停止以后保留在队列中')
    await input.press('Enter')
    await expect(detail.getByText('已排队，本轮执行结束后发送')).toBeVisible()
    await expect(input).toHaveValue('')
    const checkHistory = async () =>
      (
        await (
          await request.get(`/api/agents/${provider}/history?session_id=${original.run.session_id}`)
        ).json()
      ).runs
    expect(await checkHistory()).toHaveLength(1)
    // Stopping the task pauses auto-dispatch and preserves queued message without auto-sending
    await detail.getByRole('button', { name: '停止任务', exact: true }).click()
    await expect(detail.getByRole('button', { name: '开始任务', exact: true })).toBeEnabled()
    await detail.getByRole('button', { name: '关闭任务详情', exact: true }).click()
    await expect(detail).toHaveCount(0)
    await taskCard.click()
    await expect(detail.getByText('停止以后保留在队列中', { exact: true })).toBeVisible()
    await expect(detail.getByText(/自动投递已暂停.*已保留 1 条排队消息/)).toBeVisible()
    await expect(detail.getByText(/stopped_by_user|task_stopped_or_failed/)).toHaveCount(0)
    expect(await checkHistory()).toHaveLength(1)
    const stopped = (await (await request.get('/api/tasks')).json()).tasks.find(
      (item: { id: string }) => item.id === task.id,
    )
    expect(stopped).toMatchObject({ status: 'todo', paused: true, last_run_id: running.run_id })
    expect(errors).toEqual([])
  })
}

for (const terminal of ['completed', 'failed']) {
  test(`task chat resumes a ${terminal} session without changing the task`, async ({
    page,
    request,
  }) => {
    const provider = terminal === 'completed' ? 'pi' : 'codex'
    const { agents } = await (await request.get('/api/agents')).json()
    const agentDirectory = agents.find(
      (agent: { name: string }) => agent.name === provider,
    ).directory
    const requirement = { id: randomUUID(), title: `续聊 ${terminal}`, description: '' }
    const directory = join(dirname(agentDirectory), requirement.id)
    mkdirSync(directory)
    const project = {
      id: randomUUID(),
      name: `任务续聊 ${terminal}`,
      description: '',
      directories: [directory, agentDirectory],
      preferred_directory: directory,
      requirements: [requirement],
    }
    expect((await createProject(request, project)).ok()).toBeTruthy()
    await request.post('/api/agents/roles', {
      data: { coding_agents: [provider], automatic: false },
    })
    const title = '检查保存配置'
    const { task } = await (
      await request.post('/api/tasks', {
        data: {
          requirement_id: requirement.id,
          title,
          description: '验证保存配置。',
          role: 'coding',
        },
      })
    ).json()
    if (terminal === 'failed')
      writeFileSync(join(dirname(directory), 'tasks', task.directory, 'crash-execution'), '')
    await page.goto('/')
    await expandProject(page, project.name)
    await page.getByRole('button', { name: requirement.title, exact: true }).click()
    await page.getByRole('button', { name: `打开任务 ${title}`, exact: true }).click()
    const detail = page.getByRole('region', { name: '任务详情', exact: true })
    await detail.getByRole('tab', { name: 'Agent 会话', exact: true }).click()
    await detail.getByRole('button', { name: '开始任务', exact: true }).click()
    async function taskState() {
      return (await (await request.get('/api/tasks')).json()).tasks.find(
        (item: { id: string }) => item.id === task.id,
      )
    }
    await expect.poll(async () => (await taskState()).execution_state).toBe(terminal)
    const before = await taskState()
    expect(before).toMatchObject({
      status: terminal === 'completed' ? 'done' : 'todo',
      paused: terminal === 'failed',
      run_id: null,
    })
    const original = (await (await request.get(`/api/runs/${before.last_run_id}`)).json()).run
    const sessionState = await (
      await request.get(`/api/sessions/${original.session_id}/state`)
    ).json()
    expect(sessionState.auto_dispatch_paused).toBe(false)
    await expect(detail.getByText(/自动投递已暂停/)).toHaveCount(0)
    const changed = { ...project, preferred_directory: agentDirectory }
    expect(
      (
        await request.post('/api/projects', {
          data: {
            project: { ...changed, requirements: undefined },
            previous: { ...project, requirements: undefined },
          },
        })
      ).ok(),
    ).toBeTruthy()
    const input = detail.getByRole('textbox', { name: '给任务 Agent 发消息', exact: true })
    // The original completed run may already render "Hello 1".
    const reply = page.waitForResponse(
      (r) => r.request().method() === 'POST' && r.url().endsWith(`/api/tasks/${task.id}/chat`),
    )
    await input.fill('请说明刚才发生了什么。')
    await detail.getByRole('button', { name: '发送消息', exact: true }).click()
    const response = await reply
    expect(response.ok()).toBe(true)
    const { run } = await response.json()
    await expect
      .poll(async () => (await (await request.get(`/api/runs/${run.run_id}`)).json()).run.state)
      .toBe('completed')
    await expect(detail.getByText(/^Hello [12]$/).last()).toBeVisible()
    const history = await (
      await request.get(`/api/agents/${provider}/history?session_id=${original.session_id}`)
    ).json()
    expect(history.runs).toHaveLength(2)
    expect(history.runs[0].run).toMatchObject({
      run_id: run.run_id,
      session_id: original.session_id,
      acp_session_id: original.acp_session_id,
      working_directory: original.working_directory,
    })
    expect(history.runs[0].run.run_id).not.toBe(original.run_id)
    expect(await taskState()).toEqual(before)
    await page.reload()
    await expect(detail.getByText('请说明刚才发生了什么。', { exact: true })).toBeVisible()
    await expect(detail.getByText(/^Hello [12]$/).last()).toBeVisible()
    await expect(input).toBeEnabled()
    if (terminal === 'completed') {
      const completion = page.locator('[data-task-message="completed"]').filter({
        hasText: title,
      })
      await expect(completion).toBeVisible()
      await expect(completion.getByRole('button', { name: title, exact: true })).toBeVisible()
      await expect(completion.locator('.message-bubble')).not.toContainText('验证证据')
      await input.fill('slow')
      await detail.getByRole('button', { name: '发送消息', exact: true }).click()
      const stopReply = detail.getByRole('button', { name: '停止回复', exact: true })
      await expect(stopReply).toBeEnabled()
      expect((await request.delete(`/api/tasks/${task.id}`)).ok()).toBe(false)
      await stopReply.click()
      await expect(stopReply).toHaveCount(0)
      await expect(input).toBeEnabled()
      expect(await taskState()).toEqual(before)
      const endpoint = `/api/tasks/${task.id}/changes`
      const snapshot = await (await request.get(endpoint)).json()
      expect(snapshot.changes).toEqual([])
      expect(await (await request.get(endpoint + '?revision=' + snapshot.revision)).json()).toEqual(
        { revision: snapshot.revision },
      )
      const path = `${original.working_directory}/src/config.ts`
      const versions = ['const n = 1', 'const n = 2', 'const n = 3\nconst extra = true']
      const changes = versions.slice(1).map((newText, i) => ({
        path,
        directory: original.working_directory,
        oldText: versions[i],
        newText,
        kind: 'modify',
        format: 'unified',
        text: `@@ -1 +1 @@\n-${versions[i]}\n+${newText}`,
      }))
      await page.route('**' + endpoint, (route) => route.fulfill({ json: { changes } }))
      await page.route('**/api/agents/pi/history?**', async (route) => {
        const response = await route.fetch()
        const data = await response.json()
        for (const [i, id] of [original.run_id, run.run_id].entries()) {
          const record = data.runs.find(
            (item: { run: { run_id: string } }) => item.run.run_id === id,
          )
          if (!record) continue
          if (i === 0)
            record.events.push(
              {
                sequence: record.run.last_sequence + 1,
                event: {
                  type: 'tool',
                  call_id: 'same-id',
                  name: 'edit',
                  complete: true,
                  file_changes: [
                    {
                      ...changes[0],
                      path: 'temporary.ts',
                      lines: [{ text: '+temporary', kind: 'add', next: 1 }],
                    },
                  ],
                },
              },
              { sequence: record.run.last_sequence + 2, event: { type: 'turn_started' } },
            )
          record.events.push({
            sequence: record.run.last_sequence + 3,
            event: {
              type: 'tool',
              call_id: 'same-id',
              name: 'edit',
              complete: true,
              file_changes: [
                {
                  ...changes[i],
                  lines: [
                    { text: '-' + versions[i], kind: 'delete', old: 1 },
                    ...versions[i + 1]
                      .split('\n')
                      .map((line, index) => ({ text: '+' + line, kind: 'add', next: index + 1 })),
                  ],
                },
              ],
            },
          })
        }
        await route.fulfill({ response, json: data })
      })
      await page.reload()
      const earlier = detail
        .locator('.task-run-history .hub-file-change')
        .filter({ hasText: 'temporary.ts' })
      await earlier.locator('summary').click()
      await expect(earlier.locator('diffs-container pre')).toContainText('temporary')
      const historical = detail
        .locator('.task-run-history .hub-file-change')
        .filter({ hasText: 'config.ts' })
      await expect(historical).toHaveCount(2)
      for (const row of [historical.first(), historical.last()])
        await row.locator('summary').click()
      const firstDiff = historical.first().locator('diffs-container pre')
      const after = historical.last().locator('diffs-container pre')
      await expect(firstDiff).toContainText('const n = 2')
      await expect(firstDiff).not.toContainText('const n = 3')
      await expect(after).toContainText('const n = 2')
      await expect(after).not.toContainText('const n = 1')
      await expect(after).toContainText('const n = 3')
      await historical.last().scrollIntoViewIfNeeded()
      await detail.screenshot({
        path: 'test-results/task-historical-diff.png',
        animations: 'disabled',
      })
      await detail.getByRole('tab', { name: 'Handoff', exact: true }).click()
      const handoff = detail.getByRole('tabpanel', { name: 'Handoff' })
      const handoffToggle = handoff.getByRole('button', { name: 'Coding Handoff · pi' })
      await expect(handoffToggle.locator('svg.lucide-hand-helping')).toBeVisible()
      await expect(handoffToggle).toHaveAttribute('aria-expanded', 'false')
      await handoffToggle.press('Enter')
      await expect(handoffToggle).toHaveAttribute('aria-expanded', 'true')
      await expect(handoff.locator('.sdd-markdown')).toContainText(
        /CLI Handoff|本次按照任务范围完成实现检查/,
      )
      await expect(page.getByRole('dialog', { name: /Task Handoff/ })).toHaveCount(0)
      await handoffToggle.press('Space')
      await expect(handoffToggle).toHaveAttribute('aria-expanded', 'false')
      await expect(handoff.locator('.sdd-markdown')).toHaveCount(0)
      await detail.getByRole('tab', { name: '变更', exact: true }).click()
      const panel = detail.getByRole('tabpanel', { name: '变更' })
      await expect(panel.getByText('src/config.ts', { exact: true })).toBeVisible()
      await expect(panel.locator('header svg.lucide-file-code')).toBeVisible()
      await expect(panel.locator('header .hub-count-add')).toHaveText('+2')
      await expect(panel.locator('header .hub-count-delete')).toHaveText('−1')
      const code = panel.locator('diffs-container pre').first()
      await expect(code).toContainText('const n = 1')
      await expect(code).toContainText('const n = 3')
      await expect(code).not.toContainText('const n = 2')
      await panel.getByRole('button', { name: '并排' }).click()
      await expect(panel.getByRole('button', { name: '并排' })).toHaveAttribute(
        'aria-pressed',
        'true',
      )
      await panel.getByRole('button', { name: '全部折叠' }).click()
      await expect(code).toHaveCount(0)
      await panel.getByRole('button', { name: '全部展开' }).click()
      await expect(code).toBeVisible()
      await expect(input).toHaveCount(0)
      await page.reload()
      await expect(detail.getByRole('tab', { name: '变更', exact: true })).toHaveAttribute(
        'aria-selected',
        'true',
      )
      await expect(panel.getByText('src/config.ts', { exact: true })).toBeVisible()
      for (const width of [1440, 390]) {
        await page.setViewportSize({ width, height: 900 })
        await page.waitForTimeout(250)
        for (const [tab, glyph] of [
          ['变更', 'files'],
          ['Handoff', 'hand-helping'],
        ]) {
          const tabButton = detail.getByRole('tab', { name: tab, exact: true })
          await tabButton.click()
          await expect(tabButton.locator(`svg.lucide-${glyph}`)).toBeVisible()
          if (tab === 'Handoff') {
            await handoffToggle.click()
            await expect(handoff.locator('.sdd-markdown')).toBeVisible()
          }
          await expect
            .poll(() =>
              detail.evaluate((element) => element.scrollWidth <= element.clientWidth + 1),
            )
            .toBe(true)
          await page.screenshot({
            path: `test-results/task-outputs-${tab === '变更' ? 'artifacts' : 'handoff'}-${width}.png`,
            animations: 'disabled',
            fullPage: true,
          })
        }
      }
      await page.getByRole('button', { name: '关闭任务详情', exact: true }).click()
      await page.setViewportSize({ width: 1440, height: 900 })
      const artifacts = completion.locator('.task-artifact-strip')
      await expect(artifacts.locator('summary svg.lucide-hand-helping')).toBeVisible()
      await artifacts.locator('summary').click()
      const previewLink = artifacts.getByRole('button', { name: /Handoff/ }).first()
      await previewLink.click()
      const preview = page.getByRole('dialog', { name: `Task Handoff · ${title}` })
      await expect(preview.locator('svg.lucide-hand-helping')).toBeVisible()
      await expect(preview.locator('.sdd-markdown')).toContainText(
        /CLI Handoff|本次按照任务范围完成实现检查/,
      )
    }
  })
}
