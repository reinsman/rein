import { expect, test } from '@playwright/test'
import { mkdirSync } from 'node:fs'
import { dirname, join } from 'node:path'

test('Console displays Agent quota refresh, composer context occupancy, session usage & cost popover on desktop and 390px narrow screen', async ({
  page,
  request,
}) => {
  const { agents } = await (await request.get('/api/agents')).json()
  const base = agents.find((a: { name: string }) => a.name === 'codex')
  const qDir = join(dirname(base.directory), 'quota-ui-agent')
  mkdirSync(qDir, { recursive: true })

  expect(
    (
      await request.post('/api/agents', {
        data: {
          name: 'quota-ui',
          provider: 'codex',
          directory: qDir,
          command: base.command,
          env: {
            REIN_FAKE_ACP_VERSION: '2',
            REIN_FAKE_QUOTA: 'multi',
            REIN_FAKE_USAGE_MODE: 'cost_usd',
          },
          env_passthrough: ['REIN_FAKE_CONSOLE'],
        },
      })
    ).ok(),
  ).toBeTruthy()
  expect(
    (await request.post('/api/agents/quota-ui/availability', { data: { enabled: true } })).ok(),
  ).toBeTruthy()

  await page.goto('/')
  // 1. Open Agent Settings -> refresh quota -> verify multi-pool / window / reset display
  await page.getByRole('button', { name: 'quota-ui设置', exact: true }).click()
  const dialog = page.getByRole('dialog', { name: 'Agent 设置 · quota-ui' })
  await dialog.getByRole('button', { name: '刷新额度', exact: true }).click()
  await expect(dialog).toContainText('Plan usage')
  await expect(dialog).toContainText('PT5H')
  await expect(dialog).toContainText('已用 25%')
  await expect(dialog).toContainText('Credits')
  await expect(dialog).toContainText('12.5 USD')
  await dialog.getByRole('button', { name: '关闭 Agent 设置', exact: true }).click()

  // 2. Chat with quota-ui -> composer displays context occupancy & expandable session usage + cost
  await page.getByRole('button', { name: '与quota-ui对话', exact: true }).click()
  await page.getByRole('textbox', { name: '发送消息', exact: true }).fill('check usage')
  await page.getByRole('button', { name: '发送消息按钮' }).click()
  await expect(page.getByRole('log')).toContainText('Hello 1')

  const usageBtn = page.getByRole('button', { name: '会话上下文与用量', exact: true })
  await expect(usageBtn).toContainText('上下文 4.1k / 128.0k')
  await usageBtn.click()
  await expect(page.getByText('上下文与执行用量')).toBeVisible()
  await expect(page.getByText(/会话累计 Token：20/)).toBeVisible()
  await expect(page.getByText('会话费用：USD 0.0500')).toBeVisible()
  await expect(page.getByText('执行明细（1 轮）')).toBeVisible()
  await expect(page.getByText(/#1 .*20 tok/)).toBeVisible()
  await page.keyboard.press('Escape')

  // 3. Narrow 390px viewport stays clean without horizontal overflow
  await page.setViewportSize({ width: 390, height: 844 })
  await expect(usageBtn).toBeVisible()
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1)).toBe(
    true,
  )

  // 4. Unsupported quota + unknown turn usage / cost gracefully show unknown/unsupported states
  await page.setViewportSize({ width: 1280, height: 800 })
  const unkDir = join(dirname(base.directory), 'quota-unknown-agent')
  mkdirSync(unkDir, { recursive: true })
  expect(
    (
      await request.post('/api/agents', {
        data: {
          name: 'quota-unk',
          provider: 'codex',
          directory: unkDir,
          command: base.command,
          env: {
            REIN_FAKE_ACP_VERSION: '1',
            REIN_FAKE_USAGE_MODE: 'no_turn_usage',
          },
          env_passthrough: ['REIN_FAKE_CONSOLE'],
        },
      })
    ).ok(),
  ).toBeTruthy()
  expect(
    (await request.post('/api/agents/quota-unk/availability', { data: { enabled: true } })).ok(),
  ).toBeTruthy()

  await page.reload()
  await page.getByRole('button', { name: 'quota-unk设置', exact: true }).click()
  const unkDialog = page.getByRole('dialog', { name: 'Agent 设置 · quota-unk' })
  await unkDialog.getByRole('button', { name: '刷新额度', exact: true }).click()
  await expect(unkDialog).toContainText('不支持额度查询')
  await unkDialog.getByRole('button', { name: '关闭 Agent 设置', exact: true }).click()

  await page.getByRole('button', { name: '与quota-unk对话', exact: true }).click()
  await page.getByRole('textbox', { name: '发送消息', exact: true }).fill('no usage agent')
  await page.getByRole('button', { name: '发送消息按钮' }).click()
  await expect(page.getByRole('log')).toContainText('Hello 1')
  const unkUsageBtn = page.getByRole('button', { name: '会话上下文与用量', exact: true })
  await expect(unkUsageBtn).toContainText('上下文 2.0k / 64.0k')
  await unkUsageBtn.click()
  await expect(page.getByText(/会话累计 Token：未知/)).toBeVisible()
  await expect(page.getByText(/部分轮次未上报用量/)).toBeVisible()
  await expect(page.getByText('会话费用：未知')).toBeVisible()
  await page.keyboard.press('Escape')
})
