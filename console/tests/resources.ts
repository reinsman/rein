import type { APIRequestContext, Page } from '@playwright/test'

export async function createProject(
  request: APIRequestContext,
  input: { id: string; requirements: { id: string; title: string; description: string }[] },
) {
  const { requirements, ...project } = input
  const response = await request.post('/api/projects', { data: { project } })
  if (!response.ok()) throw new Error(await response.text())
  for (const item of requirements) {
    const saved = await request.post('/api/requirements', {
      data: { project_id: project.id, title: item.title, description: item.description },
    })
    if (!saved.ok()) throw new Error(await saved.text())
    Object.assign(item, (await saved.json()).requirement)
  }
  return response
}

export async function expandProject(page: Page, name: string) {
  const list = page.getByRole('region', { name: '项目列表' })
  await list.waitFor()
  const collapsed = list.getByRole('button', { name: `展开项目 ${name}`, exact: true })
  const expanded = list.getByRole('button', { name: `收起项目 ${name}`, exact: true })
  const more = list.getByRole('button', { name: '展示更多' })
  while (!(await expanded.or(collapsed).count()) && (await more.isVisible())) await more.click()
  await expanded.or(collapsed).waitFor()
  if (await collapsed.isVisible()) await collapsed.click()
}

export async function themeColor(page: Page, token: string) {
  return page.evaluate((name) => {
    const probe = document.createElement('span')
    probe.style.color = 'var(--' + name + ')'
    document.body.append(probe)
    const color = getComputedStyle(probe).color
    probe.remove()
    return color
  }, token)
}
