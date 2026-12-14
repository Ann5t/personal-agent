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

test('关闭持续推进或改变主模型不会暗中保留后台模型', async ({ page, host, provider }) => {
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
  await page.waitForTimeout(480)
  await page.reload()
  await expect(field(page)).toHaveValue('还没发出')
  await button(page, pick).click()
  await expect(mode).toBeChecked()
  await expect(page.getByLabel('分工时用')).toHaveValue('')
  expect(provider.calls).toHaveLength(0)
})

test('跨服务分工可取消，两家同名模型逐个标明，只给本条，不夹带旧消息', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 360, height: 740 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '授权范围')
  await nav(page)
  await button(page, '设置').click()
  await setup(page, provider.url, '另一家', 'responses')
  await dialog(page).getByRole('button', { name: '关闭' }).click()
  await field(page).fill('我的内部编号不应交给其他服务 S-89112')
  await button(page, '发送').click()
  await expect(page.locator('main article.assistant .markup')).toHaveCount(1)
  await field(page).fill('核对日期和费用')
  await button(page, pick).click()
  await page.getByRole('checkbox', { name: '持续推进' }).check()
  const workers = page.getByLabel('分工时用')
  const group = workers.locator('optgroup[label="另一家"]')
  const secondary = await group
    .locator('option')
    .filter({ hasText: '阅读模型' })
    .getAttribute('value')
  expect(secondary).toBeTruthy()
  await workers.selectOption(secondary!)
  await button(page, '关闭选择').click()
  await button(page, '发送').click()
  await expect(dialog(page)).toContainText('分工 · 另一家 · 阅读模型')
  await noClipping(page)
  await snap(page, 'confirm-contributor')
  await button(page, '取消').last().click()
  await expect(field(page)).toHaveValue('核对日期和费用')
  expect(provider.calls).toHaveLength(1)
  await button(page, '发送').click()
  await page.getByLabel('只发本条、引用和所选附件').check()
  await button(page, '允许这一次').click()
  await expect(page.locator('main article.assistant .markup').last()).toContainText(
    '周五截止，费用 30 元',
  )
  expect(provider.calls).toHaveLength(5)
  expect(provider.calls.slice(1).map((call) => !!call.input)).toEqual([false, true, true, false])
  expect(JSON.stringify(provider.calls.slice(1))).not.toMatch(
    /S-89112|run_on_device|recall|list_files/,
  )
  await field(page).fill('下一题')
  await button(page, '发送').click()
  await expect(page.locator('main article.assistant .markup')).toHaveCount(3)
  expect(provider.calls.at(-1)?.input).toBeUndefined()
})

test('普通对话可自动分头核对，关闭后只发一轮，记录不挤占正文', async ({ page, host, provider }) => {
  await page.setViewportSize({ width: 320, height: 670 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '核对邀请函')
  await field(page).fill('普通核对测试')
  await button(page, pick).click()
  await dialog(page).locator('.message-team summary').click()
  await page.getByRole('combobox', { name: '分工模型' }).selectOption('alternate')
  await button(page, '关闭选择').click()
  await button(page, '发送').click()
  await expect(page.locator('main article.assistant .markup').last()).toContainText('结果已汇总。')
  expect(provider.calls.map((c) => c.model)).toEqual(['reader', 'alternate', 'alternate', 'reader'])
  for (const c of provider.calls.slice(1, 3))
    expect(JSON.stringify(c.tools || [])).not.toMatch(
      /write_file|review_in_parallel|propose_python|edit_file|run_python/,
    )
  await button(page, '查看依据').last().click()
  await dialog(page).locator('summary').filter({ hasText: '分工记录' }).click()
  await expect(dialog(page)).toContainText('五天')
  await expect(dialog(page)).toContainText('包住宿')
  await noClipping(page)
  await snap(page, 'ordinary-reviews')
  await button(page, '关闭').click()
  await field(page).fill('普通核对测试单次')
  await button(page, pick).click()
  const summary = dialog(page).locator('.message-team summary')
  await expect(summary).toContainText('自动')
  await summary.click()
  await page.getByLabel('允许分头核对').uncheck()
  await button(page, '关闭选择').click()
  await button(page, '发送').click()
  await expect(page.locator('main article.assistant .markup').last()).toContainText('独立回答。')
  expect(provider.calls.length).toBe(5)
})

test('项目偏好只给资料整理指定模型，重开仍按用途分配，一次只能选同一服务已接入的模型', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 340, height: 710 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '会务分工')
  await page.locator('main .title').click()
  await button(page, '项目默认模型与联网').click()
  await dialog(page).locator('.message-team summary').click()
  const box = page.getByRole('combobox', { name: '整理资料', exact: true })
  await box.selectOption('alternate')
  await box.scrollIntoViewIfNeeded()
  await noClipping(page)
  await snap(page, 'role-defaults')
  await button(page, '保存').click()
  await expect(dialog(page)).toContainText('项目选项')
  await button(page, '关闭').click()
  await expect(dialog(page)).toHaveCount(0)
  await page.reload()
  await nav(page)
  await button(page, '会务分工').click()
  await field(page).fill('普通核对测试指定用途')
  await button(page, '发送').click()
  await expect(page.locator('main article.assistant .markup').last()).toContainText('结果已汇总。')
  expect(provider.calls.length).toBe(4)
  expect(JSON.stringify(provider.calls[0].tools)).toContain('research')
  const worker = (task: string) =>
    provider.calls.slice(1, 3).find((v) => JSON.stringify(v.messages).includes(task))
  expect(worker('核对时间')?.model).toBe('alternate')
  expect(worker('核对待遇')?.model).toBe('reader')
})
