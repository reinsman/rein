import { expect, type Page, type APIRequestContext } from '@playwright/test'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'

export async function waitingForApproval(page: Page) {
  await page.goto('/')
  await page.getByRole('button', { name: '与pi对话', exact: true }).click()
  await page.getByRole('button', { name: '新对话', exact: true }).click()
  const composer = page.getByRole('textbox', { name: '发送消息', exact: true })
  await composer.fill('approval')
  await page.getByRole('button', { name: '发送消息按钮' }).click()
  await expect(page.getByRole('button', { name: '停止执行', exact: true })).toBeVisible()
  const url = await page.evaluate(
    () => `/api/sessions/${localStorage.getItem('rein.session.pi')}/inbox`,
  )
  return { composer, url }
}

export async function promptCount(request: APIRequestContext, text: string) {
  const { agents } = await (await request.get('/api/agents')).json()
  const pi = agents.find((a: { name: string }) => a.name === 'pi')
  const trace = readFileSync(join(dirname(pi.directory), 'agent-trace.jsonl'), 'utf8')
  return trace.split('\n').filter((line) => line.includes('session/prompt') && line.includes(text))
    .length
}
