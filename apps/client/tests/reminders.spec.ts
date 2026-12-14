import {
  test,
  expect,
  button,
  field,
  setup,
  visitWorkspace,
  nav,
  snap,
  noClipping,
} from './support'
import { suggestReminder, display, wantsReminder, datetime } from '../src/reminder-time'

test('只对明确的定时请求提供可修改的时间，不执行普通的问答', () => {
  const now = new Date(2028, 0, 24, 14, 5, 53, 0)
  for (const [text, title, when] of [
    ['明早八点提醒我看结果', '看结果', '2028-01-25 08:00 · 仅一次'],
    ['提醒我明天上午十点检查报告', '检查报告', '2028-01-25 10:00 · 仅一次'],
    ['二十分钟后提醒我关窗', '关窗', '2028-01-24 14:25 · 仅一次'],
    ['每周五晚上九点半提醒我回顾这周', '回顾这周', '2028-01-28 21:30 · 每周'],
    ['每天早上8:15提醒我出门', '出门', '2028-01-25 08:15 · 每天'],
    ['下周一下午五点提醒我提交', '提交', '2028-01-31 17:00 · 仅一次'],
  ]) {
    expect(wantsReminder(text)).toBe(true)
    const t = suggestReminder(text, now)
    expect(t.title).toEqual(title)
    expect(display(t)).toEqual(when)
  }
  for (const t of [
    '他昨天是怎么提醒我的',
    '明天别提醒我了',
    '明天可以提醒我吗？',
    '如何提醒我',
    '请总结这条通知',
    '今天搜索一下 AI 资讯',
    '今天查一下哪家便宜',
    '明天搜索会议有什么计划吗？',
  ])
    expect(wantsReminder(t)).toBe(false)
  expect(datetime('2028-02-30T11:11', 480)).toBe(0)
  expect(suggestReminder('明天25:61提醒我吃饭', now).due).toBe(0)
  expect(suggestReminder('2月30日提醒我提交', now).due).toBe(0)
  expect(display(suggestReminder('每月31号上午10点提醒我收款', new Date(2028, 1, 10)))).toBe(
    '2028-03-31 10:00 · 每月',
  )
  expect(display(suggestReminder('半小时后提醒我吃饭', now))).toBe('2028-01-24 14:35 · 仅一次')
})

test('手机定时提醒能取消、保存、重开修改、暂停和移除，不向模型发送本地记录', async ({
  host,
  page,
  provider,
}) => {
  await page.setViewportSize({ width: 360, height: 740 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  const draft = '明早八点提醒我查看私密测试结果'
  await field(page).fill(draft)
  await button(page, '发送').click()
  const title = page.getByLabel('提醒内容', { exact: true })
  await expect(title).toHaveValue('查看私密测试结果')
  await snap(page, 'reminder-confirm')
  await noClipping(page)
  await button(page, '关闭').click()
  await expect(field(page)).toHaveValue(draft)
  await button(page, '发送').click()
  await page.getByLabel('重复', { exact: true }).selectOption('daily')
  await button(page, '确认提醒').click()
  await expect(page.locator('main .assistant')).toContainText('已设置提醒')
  await expect(field(page)).toHaveValue('')
  expect(provider.calls.length).toEqual(0)
  await page.reload()
  await nav(page)
  await button(page, '助手').click()
  await button(page, '助手设置').click()
  await button(page, '提醒与简报').click()
  const row = page.getByRole('button', { name: /查看私密测试结果.*每天/ })
  await row.click()
  await title.fill('查看私密测试结果B')
  await button(page, '保存并启用').click()
  await expect(row).toContainText('结果B')
  await row.click()
  await button(page, '暂停提醒').click()
  await expect(row).toContainText('已暂停')
  await snap(page, 'reminder-list')
  await noClipping(page)
  await row.click()
  await button(page, '恢复提醒').click()
  await expect(row).not.toContainText('已暂停')
  await row.click()
  await button(page, '移除提醒').click()
  await button(page, '确认移除').click()
  await expect(button(page, '添加提醒')).toBeVisible()
  await button(page, '关闭').click()
  await nav(page)
  const old = page.locator('.drawer button').filter({ hasText: '查看私密测试结果' }).first()
  if (await old.count()) await old.click()
  await expect(page.locator('main .assistant')).toContainText('已设置提醒')
  await field(page).fill('帮我解释一下光电效应')
  await button(page, '发送').click()
  await expect.poll(() => provider.calls.length).toBe(1)
  expect(JSON.stringify(provider.calls)).not.toContain('私密测试结果')
})
test('用户可将含提醒的内容作为普通消息交给模型，或稍后在回复上设提醒', async ({
  host,
  page,
  provider,
}) => {
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await field(page).fill('提醒我整理数据')
  await button(page, '发送').click()
  await button(page, '作为普通消息发送').click()
  await expect(page.locator('main .assistant .markup')).toHaveCount(1)
  await button(page, '回答选项').first().click()
  await button(page, '提醒我').click()
  await page.getByLabel('提醒内容', { exact: true }).fill('回看这里')
  await button(page, '确认提醒').click()
  await expect(page.locator('main .assistant')).toHaveCount(1)
  expect(provider.calls.length).toEqual(1)
})

test('手机上约明早的简报，确认模型与到期时间，取消时没有任何调用，保存后能重新找到', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 340, height: 705 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  const prompt = '每天早上八点汇总今日 AI 资讯'
  await field(page).fill(prompt)
  await button(page, '发送').click()
  await expect(page.getByLabel('简报要求', { exact: true })).toHaveValue('汇总今日 AI 资讯')
  await expect(page.getByLabel('重复', { exact: true })).toHaveValue('daily')
  await expect(page.getByLabel('提醒时间', { exact: true })).toHaveValue(/T08:00$/)
  await button(page, '关闭').click()
  await expect(field(page)).toHaveValue(prompt)
  expect(provider.calls).toHaveLength(0)
  await button(page, '发送').click()
  await button(page, '只提醒').click()
  await expect(page.getByLabel('提醒内容', { exact: true })).toHaveValue('汇总今日 AI 资讯')
  await button(page, '定时简报').click()
  await page.getByRole('combobox', { name: '简报模型', exact: true }).scrollIntoViewIfNeeded()
  await expect(button(page, '确认定时简报')).toBeDisabled()
  await button(page, '接入搜索来源').click()
  await button(page, '返回').last().click()
  await expect(page.getByLabel('简报要求', { exact: true })).toHaveValue('汇总今日 AI 资讯')
  await noClipping(page)
  await snap(page, 'brief-options')
  await page.getByLabel('简报要求', { exact: true }).fill('为我出一道微积分练习题')
  await button(page, '确认定时简报').click()
  await expect(page.locator('main .assistant')).toContainText('已设置定时简报')
  await field(page).fill('打开定时简报')
  await button(page, '发送').click()
  await expect(page.locator('.reminder-row')).toContainText('简报 · ')
  await page.locator('.reminder-row').click()
  await expect(page.getByLabel('简报要求')).toHaveValue('为我出一道微积分练习题')
  await button(page, '暂停提醒').click()
  await expect(page.locator('.reminder-row')).toContainText('已暂停')
  expect(provider.calls).toHaveLength(0)
})
