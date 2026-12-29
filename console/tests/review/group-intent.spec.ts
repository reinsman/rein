import { createProject } from '../resources'
import { randomUUID } from 'node:crypto'
import { expect, test, type APIRequestContext, type Page } from '@playwright/test'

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
  await page.getByRole('textbox', { name: '搜索项目和需求', exact: true }).fill(project)
  await page.getByRole('button', { name: requirement, exact: true }).click()
}
import { promptCount } from './fixtures'
for (const reload of [false, true])
  test(`G1 group retry after lost receipt (reload=${reload})`, async ({ page, request }) => {
    const { project, requirement } = await projectWithSpec(request, 'group-' + randomUUID())
    await select(page, project.name, requirement.title)
    const group = page.getByRole('region', { name: '需求群聊' })
    const composer = group.getByRole('textbox', { name: '发送消息', exact: true })
    const btn = (name: string) => page.getByRole('button', { name, exact: true })
    const path = '/api/requirements/' + requirement.id + '/chat'
    const text = 'group-receipt-' + randomUUID()
    const ids: string[] = []
    await page.route('**' + path, async (r) => {
      if (r.request().method() !== 'POST') return r.continue()
      ids.push(r.request().postDataJSON().request_id)
      const response = await r.fetch()
      expect(response.ok()).toBe(true)
      if (ids.length === 1) return r.abort()
      return r.fulfill({ response })
    })
    await composer.fill('@pi')
    await group.getByRole('option', { name: /(?:^| )pi(?: |$)/ }).click()
    await page.keyboard.insertText(text)
    const send = group.getByRole('button', { name: '发送消息按钮' })
    await send.click()
    await expect.poll(() => promptCount(request, text)).toBe(1)
    await expect(btn('重试原消息')).toBeVisible()
    await page.getByRole('textbox', { name: '搜索项目和需求', exact: true }).clear()
    if (reload) await page.reload()
    else {
      await btn('与codex对话').click()
      await btn(requirement.title).click()
    }
    await expect(composer).toContainText(text)
    await send.click()
    await expect(composer).not.toContainText(text)
    expect(ids).toHaveLength(1)
    expect(await promptCount(request, text)).toBe(1)
    expect(
      (await (await request.get(path)).json()).messages.filter(
        (m: { id: string }) => m.id === ids[0],
      ),
    ).toHaveLength(1)
  })

test('G2/G5 abandon an unsent group request after failed lookup and preserve edits', async ({
  page,
  request,
}) => {
  const { project, requirement } = await projectWithSpec(request, 'discard-group-' + randomUUID())
  await select(page, project.name, requirement.title)
  const region = page.getByRole('region', { name: '需求群聊' })
  const composer = region.getByRole('textbox', { name: '发送消息', exact: true })
  const path = '/api/requirements/' + requirement.id + '/chat'
  const button = (name: string) => region.getByRole('button', { name, exact: true })
  await page.route('**' + path, (r) => (r.request().method() === 'POST' ? r.abort() : r.continue()))
  await composer.fill('@pi')
  await region.getByRole('option', { name: /(?:^| )pi(?: |$)/ }).click()
  await page.keyboard.insertText('never-send-' + randomUUID())
  const post = page.waitForRequest((r) => r.method() === 'POST' && r.url().endsWith(path))
  await button('发送消息按钮').click()
  const data = (await post).postDataJSON()
  await expect(button('查结果')).toBeVisible()
  await composer.fill('changed draft')
  const receipt = path + '/requests/' + data.request_id
  await page.route('**' + receipt, (r) => r.abort(), { times: 1 })
  const failed = page.waitForEvent('requestfailed', (r) => r.url().endsWith(receipt))
  await button('查结果').click()
  await failed
  await button('放弃未提交消息').click()
  await expect.poll(async () => (await (await request.get(receipt)).json()).state).toBe('discarded')
  await expect(composer).toContainText('changed draft')
  expect((await request.post(path, { data })).ok()).toBe(false)
  expect((await (await request.get(path)).json()).messages).toHaveLength(0)
})
