import type { APIRequestContext } from '@playwright/test'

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
