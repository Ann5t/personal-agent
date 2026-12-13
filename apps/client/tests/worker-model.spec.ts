import { visitWorkspace } from './support'
import {
  button,
  dialog,
  expect,
  field,
  nav,
  noClipping,
  project,
  setup,
  snap,
  test,
} from './support'
import type { Page } from '@playwright/test'
const pick = '选择本条消息的模型和联网'

async function chooseWorker(page: Page) {
  await button(page, pick).click()
  await page.getByRole('checkbox', { name: '持续推进' }).check()
  const input = page.getByLabel('分工时用')
  await expect(input).toHaveValue('')
  await input.selectOption('alternate')
  await noClipping(page)
  await button(page, '关闭选择').click()
}

test('临时指定同一服务的另一个模型，重开草稿，实际只在分工时使用，下一条自动恢复', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 320, height: 704 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '课程核对')
  await field(page).fill('核对日期和费用')
  await chooseWorker(page)
  await page.waitForTimeout(500)
  await page.reload()
  await nav(page)
  await button(page, '课程核对').click()
  await expect(field(page)).toHaveValue('核对日期和费用')
  await button(page, pick).click()
  await expect(page.getByLabel('分工时用')).toHaveValue('alternate')
  await snap(page, 'worker-selection')
  await button(page, '关闭选择').click()
  await button(page, '发送').click()
  await expect(page.locator('main article.assistant .markup')).toContainText('周五截止，费用 30 元')
  expect(provider.calls.map((c) => c.model)).toEqual(['reader', 'alternate', 'alternate', 'reader'])
  for (const c of provider.calls.slice(1, 3)) expect(c.tools).toBeUndefined()
  await button(page, '回答选项').click()
  await button(page, '查看推进过程').click()
  await expect(dialog(page)).toContainText('分工模型 · 长名称用于')
  await expect(dialog(page)).toContainText('4/6')
  await noClipping(page)
  await button(page, '关闭').click()
  await field(page).fill('谢谢')
  await button(page, '发送').click()
  await expect(page.locator('main article.assistant .markup')).toHaveCount(2)
  expect(provider.calls.map((c) => c.model)).toEqual([
    'reader',
    'alternate',
    'alternate',
    'reader',
    'reader',
  ])
})

test('关闭持续推进、改变主模型或连到旧服务不会暗中保留后台模型', async ({
  page,
  host,
  provider,
}) => {
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await field(page).fill('还没发出')
  await chooseWorker(page)
  await button(page, pick).click()
  const mode = page.getByRole('checkbox', { name: '持续推进' })
  await mode.uncheck()
  await expect(page.getByLabel('分工时用')).toHaveCount(0)
  await mode.check()
  await expect(page.getByLabel('分工时用')).toHaveValue('')
  await page.getByLabel('分工时用').selectOption('alternate')
  await dialog(page).locator('.model-name').click()
  await dialog(page)
    .getByRole('button', { name: /长名称用于/ })
    .click()
  await expect(page.getByLabel('分工时用')).toHaveValue('')
  await button(page, '恢复默认选择').click()
  await expect(field(page)).toHaveValue('还没发出')
  await page.route('**/api', async (route) => {
    if (route.request().postDataJSON().op !== 'overview') return route.continue()
    const response = await route.fetch()
    const json = await response.json()
    delete json.worker_models
    await route.fulfill({ response, json })
  })
  await page.waitForTimeout(480)
  await page.reload()
  await expect(field(page)).toHaveValue('还没发出')
  await button(page, pick).click()
  await expect(mode).toBeChecked()
  await expect(page.getByLabel('分工时用')).toHaveCount(0)
  expect(provider.calls).toHaveLength(0)
})
