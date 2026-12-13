import { visitWorkspace } from './support'
import {
  test,
  expect,
  button,
  field,
  dialog,
  setup,
  project,
  snap,
  noClipping,
  nav,
} from './support'
import type { Page } from '@playwright/test'

const choose = '选择本条消息的模型和联网'
async function send(page: Page, text: string) {
  await field(page).fill(text)
  await button(page, '发送').click()
}
async function goal(page: Page, text: string, calls = '6', shot = false) {
  await field(page).fill(text)
  await button(page, choose).click()
  await page.getByRole('checkbox', { name: '持续推进' }).check()
  await page.getByLabel('最多调用模型').selectOption(calls)
  await page.getByLabel('持续推进限时').selectOption('5')
  if (shot) await snap(page, 'goal-limit')
  await noClipping(page)
  await button(page, '关闭选择').click()
  await expect(field(page)).toHaveValue(text)
  await expect(button(page, choose)).toContainText('持续推进')
  await button(page, '发送').click()
}

test('新手只开启一次。合到一条回答，点开看工作经过，下一条仍是普通提问', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 360, height: 690 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '暑期课程')
  await goal(page, '核对日期和费用', '6', true)
  await expect(page.locator('main article.assistant')).toHaveCount(1)
  await expect(page.locator('main article.assistant .markup')).toContainText('周五截止，费用 30 元')
  await expect(button(page, choose)).not.toContainText('持续推进')
  await button(page, '回答选项').click()
  await button(page, '查看推进过程').click()
  await expect(dialog(page)).toContainText('4/6')
  await expect(dialog(page)).toContainText('对照费用')
  await noClipping(page)
  await snap(page, 'goal-finished')
  await button(page, '关闭').click()
  await send(page, '谢谢')
  await expect(page.locator('main article.assistant .markup')).toHaveCount(2)
  expect(provider.calls).toHaveLength(5)
  expect(JSON.stringify(provider.calls[4])).not.toContain('这项工作的记录')
})

test('同一项目同时进行两件事。询问进度不再调用模型，改口不丢草稿也不接受迟到的结果', async ({
  page,
  host,
  provider,
}) => {
  test.setTimeout(48000)
  await page.setViewportSize({ width: 390, height: 795 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '课程进度')
  await goal(page, '稍等，先核对两份说明')
  await expect.poll(() => provider.calls.length).toBe(3)
  await goal(page, '另做一份简介')
  await expect.poll(() => provider.calls.length).toBe(4)
  await send(page, '现在跑到哪了？')
  await expect(dialog(page)).toContainText('稍等，先核对')
  await expect(dialog(page)).toContainText('另做一份简介')
  expect(provider.calls).toHaveLength(4)
  await button(page, '关闭').click()
  await field(page).fill('下一件事，仍在编辑')
  await button(page, '当前进度').click()
  await dialog(page)
    .getByRole('button', { name: /稍等，先核对/ })
    .click()
  await expect(dialog(page)).toContainText('周五截止')
  await noClipping(page)
  await snap(page, 'goal-active')
  await button(page, '补充要求').click()
  await page.getByLabel('补充要求').fill('只列周末')
  await button(page, '取消').click()
  await button(page, '补充要求').click()
  await expect(page.getByLabel('补充要求')).toHaveValue('只列周末')
  await button(page, '应用要求').click()
  await expect(dialog(page)).toContainText('已交付回答')
  await button(page, '关闭').click()
  await expect(field(page)).toHaveValue('下一件事，仍在编辑')
  await expect(page.locator('main .markup').first()).toContainText('按新要求')
  await page.getByRole('button', { name: /补充要求.*只列周末/ }).click()
  await expect(dialog(page)).toContainText('只列周末')
  await button(page, '关闭').click()
  await expect(field(page)).toHaveValue('下一件事，仍在编辑')
  await noClipping(page)
  await expect(page.locator('main .markup').last()).toContainText('另一份简介已经返回', {
    timeout: 9000,
  })
  expect(provider.calls).toHaveLength(5)
  await expect(page.locator('main .markup').first()).not.toContainText('费用 30 元')
})

test('手机上说先停一下不直接取消。关闭进度继续阅读，重启后只恢复指定的一项', async ({
  page,
  host,
  provider,
}) => {
  test.setTimeout(47000)
  await page.setViewportSize({ width: 320, height: 652 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '用户选择')
  await goal(page, '稍等，核对说明')
  await expect.poll(() => provider.calls.length).toBe(3)
  await send(page, '先停一下')
  await expect(dialog(page)).toContainText('要暂停哪一项')
  await dialog(page)
    .getByRole('button', { name: /核对说明/ })
    .click()
  await expect(dialog(page)).toContainText('周五截止')
  await button(page, '暂停').click()
  await expect(dialog(page)).toContainText('已暂停')
  await noClipping(page)
  await host.stop()
  await host.start()
  await visitWorkspace(page, host.url)
  await nav(page)
  await page.getByRole('button', { name: /^用户选择 .*确认/ }).click()
  await expect(page.locator('.pause-reason')).toBeVisible()
  expect(provider.calls).toHaveLength(3)
  await button(page, '当前进度').click()
  await button(page, '继续').click()
  await expect(dialog(page)).toContainText('实际费用未知')
  await button(page, '确认继续').click()
  await expect(dialog(page)).toContainText('已交付回答')
  expect(provider.calls).toHaveLength(4)
  expect(JSON.stringify(provider.calls[3])).toContain('周五截止')
})

test('调用上限不足时没有擅自拆分。电脑上加三次，遇到重复工作自动暂停', async ({
  page,
  host,
  provider,
}) => {
  await visitWorkspace(page, host.url)
  await setup(page, provider.url, '本机验证', 'responses')
  await goal(page, '反复核对课程信息', '3')
  await expect(page.locator('.pause-reason')).toContainText('剩余调用次数不足')
  expect(provider.calls).toHaveLength(1)
  await button(page, '查看进度').click()
  await button(page, '继续').click()
  await page.getByLabel('增加模型调用').selectOption('3')
  await button(page, '确认继续').click()
  await expect(dialog(page)).toContainText('没有新的依据')
  await expect(dialog(page)).toContainText('5/6')
  expect(provider.calls).toHaveLength(5)
  await button(page, '结束这项工作').click()
  await button(page, '确认结束').click()
  await expect(dialog(page)).toContainText('已停止后续工作')
  await noClipping(page)
})

test('确认设备运行，收到真实输出后才自动汇总给同一模型', async ({ page, host, provider }) => {
  test.skip(!process.env.PA_TEST_SANDBOX, '需要支持隔离运行的完整版')
  test.setTimeout(56000)
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await button(page, '设置').click()
  await button(page, '我的设备').click()
  await page.getByRole('button', { name: /在本机运行 Python/ }).click()
  await button(page, '检查并开启').click()
  await expect(button(page, '关闭本机执行')).toBeVisible({ timeout: 12000 })
  await button(page, '关闭').click()
  await page.setViewportSize({ width: 390, height: 780 })
  await goal(page, '请算平均流量')
  await page.getByRole('button', { name: /等你确认/ }).click()
  await expect(dialog(page)).toContainText('自动发送给本机阅读')
  expect(provider.calls).toHaveLength(1)
  await button(page, '仅允许这次').click()
  await expect(page.locator('.result-entry').first()).toContainText('已完成', { timeout: 15000 })
  await expect(page.locator('.markup').last()).toContainText('平均值为 77')
  expect(provider.calls).toHaveLength(2)
  expect(JSON.stringify(provider.calls[1])).toContain('completed')
  await noClipping(page)
})
