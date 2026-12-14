import { visitWorkspace } from './support'
import {
  test,
  expect,
  nav,
  button,
  field,
  setup,
  dialog,
  noClipping,
  snap,
  project,
} from './support'
import type { Page } from '@playwright/test'
import { createHash, randomUUID } from 'node:crypto'
import { join } from 'node:path'

test.beforeEach(async ({ page }) => {
  page.setDefaultTimeout(6200)
})
const editor = '选择本条消息的模型和联网'
async function openInbox(page: Page) {
  await nav(page)
  await button(page, '助手').click()
  await expect(dialog(page).getByRole('heading', { name: '助手', exact: true })).toBeVisible()
}
async function say(page: Page, text: string) {
  await field(page).fill(text)
  await button(page, '发送').click()
  await expect(page.locator('main article.assistant .markup').last()).toBeVisible()
}

test('随口提过的竞赛也可查新，能先看检索词或停止，私密内容留在原讨论里', async ({
  page,
  host,
  provider,
}) => {
  test.setTimeout(40000)
  await page.setViewportSize({ width: 360, height: 740 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '研究计划')
  await say(page, '今天讨论光纤，还想问问星光杯。我的安排还没定下来。')
  await say(page, '另外，按内部要求准备深空杯。')
  await openInbox(page)
  await button(page, '助手设置').click()
  await expect(page.getByRole('checkbox', { name: '留意聊天里提过的事' })).not.toBeChecked()
  await button(page, '接入搜索来源').click()
  await page.getByRole('combobox', { name: '搜索服务' }).selectOption('searxng')
  await page.getByLabel('显示名称').fill('公开搜索')
  await page.getByLabel('服务地址').fill(provider.url + '/engineContest')
  await button(page, '保存').click()
  await page.getByRole('checkbox', { name: '留意聊天里提过的事' }).check()
  await expect(page.getByRole('combobox', { name: '查新用的搜索来源' })).toContainText('公开搜索')
  await page.getByRole('checkbox', { name: /过去 180 天/ }).check()
  await noClipping(page)
  await snap(page, 'assistant-interests')
  await button(page, '保存').click()
  await button(page, '助手设置').click()
  await page.getByText('跟进中的话题').click()
  await expect(dialog(page)).toContainText('星光杯 报名 通知')
  await expect(dialog(page)).not.toContainText('深空杯')
  await dialog(page)
    .getByRole('button', { name: /星光杯.*停止/ })
    .click()
  await expect(button(page, '现在查一次')).toHaveCount(0)
  await page.getByText('不再跟进的话题').click()
  await dialog(page)
    .getByRole('button', { name: /星光杯.*恢复/ })
    .click()
  expect(provider.lookups).toEqual([])
  await button(page, '现在查一次').click()
  await expect(dialog(page)).toContainText('已用 1/3 次')
  await button(page, '返回').click()
  await expect(dialog(page)).toContainText('关于星光杯报名的通知')
  await expect(dialog(page)).not.toContainText('2020年')
  await expect(dialog(page)).not.toContainText('星海杯')
  await expect(dialog(page)).toContainText('研究计划')
  await expect(dialog(page).getByRole('link')).toHaveAttribute(
    'href',
    'https://event.example.org/news',
  )
  expect(provider.lookups).toEqual([{ source: 'engineContest', q: '星光杯 报名 通知' }])
  // Simulate a completed background transfer in this disposable database.
  // The separate Rust test runs the download pipeline with a fixture transport.
  await button(page, '助手设置').click()
  await page.getByRole('checkbox', { name: '提前下载通知里的附件' }).check()
  const doc = await page.context().newPage()
  await doc.setContent(
    '<!doctype html><meta charset="utf-8"><h1>星光杯报名说明</h1><p>请通过组委会公布的官网提交材料。</p><h2 style="break-before:page">第二页</h2>',
  )
  const pdf = await doc.pdf({ format: 'A5' })
  const png = await doc.screenshot()
  await doc.close()
  const { DatabaseSync } = await import('node:sqlite')
  const db = new DatabaseSync(join(host.data, 'assistant.sqlite3'))
  try {
    db.exec('PRAGMA busy_timeout=4000')
    const add = db.prepare(
      'INSERT INTO inbox_files SELECT ?,id,?,?,?,?,?,?,NULL FROM notices WHERE url=?',
    )
    add.run(
      randomUUID(),
      '报名说明.pdf',
      'https://event.example.org/apply.pdf',
      createHash('sha256').update(pdf).digest('hex'),
      'application/pdf',
      pdf.length,
      pdf,
      'https://event.example.org/news',
    )
    add.run(
      randomUUID(),
      '会场图.png',
      'https://event.example.org/map.png',
      createHash('sha256').update(png).digest('hex'),
      'image/png',
      png.length,
      png,
      'https://event.example.org/news',
    )
  } finally {
    db.close()
  }
  await button(page, '保存').click()
  await expect(dialog(page)).toContainText('报名说明.pdf')
  await noClipping(page)
  await snap(page, 'assistant-notice')
  await dialog(page)
    .getByRole('button', { name: /报名说明.pdf/ })
    .click()
  await expect(dialog(page).locator('.page-text')).toContainText('星光杯报名说明')
  await noClipping(page)
  await snap(page, 'assistant-pdf')
  await button(page, '下一页').click()
  await expect(dialog(page).locator('.page-text')).toContainText('第二页')
  await page.keyboard.press('Escape')
  await expect(dialog(page)).toContainText('关于星光杯报名的通知')
  await button(page, '助手设置').click()
  await page.keyboard.press('Escape')
  await dialog(page)
    .getByRole('button', { name: /会场图.png/ })
    .click()
  await expect(dialog(page).getByRole('img', { name: '会场图.png' })).toBeVisible()
  await noClipping(page)
  await snap(page, 'cached-image')
  await button(page, '存入项目').click()
  await dialog(page).getByRole('button', { name: '研究计划', exact: true }).click()
  await expect(dialog(page)).toContainText('管理资料')
  await button(page, '关闭').click()
  await openInbox(page)
  await button(page, '助手设置').click()
  await page.getByRole('checkbox', { name: '提前下载通知里的附件' }).uncheck()
  await button(page, '保存').click()
  await expect(dialog(page)).not.toContainText('报名说明.pdf')
  await expect(dialog(page)).not.toContainText('会场图.png')
  await expect(dialog(page)).toContainText('关于星光杯报名的通知')
  await button(page, '关闭').click()
  await button(page, '项目资料').click()
  await expect(dialog(page)).toContainText('会场图.png')
  await expect(dialog(page)).not.toContainText('报名说明.pdf')
})
test('手机只核实新链接，回复可取消，发出第一句才建对话，再移入项目', async ({
  page,
  host,
  provider,
}) => {
  test.setTimeout(45500)
  await page.setViewportSize({ width: 390, height: 820 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '假期阅读')
  await button(page, editor).click()
  await button(page, '多源搜索').click()
  await page.getByRole('combobox', { name: '搜索服务' }).selectOption('searxng')
  await page.getByLabel('显示名称').fill('公开检索')
  await page.getByLabel('服务地址').fill(provider.url + '/engineNews')
  await button(page, '保存').click()
  await expect(page.getByRole('checkbox', { name: '公开检索' })).toBeChecked()
  await page.keyboard.press('Escape')
  await field(page).fill('我的私人安排，请查一下图书馆 时间')
  await button(page, '发送').click()
  await expect(dialog(page)).toHaveCount(0)
  await expect(button(page, '查看依据')).toBeVisible()
  await openInbox(page)
  await expect(dialog(page).getByRole('textbox')).toHaveCount(0)
  await button(page, '选择要开启的帮助').click()
  await page.getByRole('checkbox', { name: '跟进公开搜索' }).check()
  await page.getByRole('checkbox', { name: /包括开启前/ }).check()
  await snap(page, 'inbox-permission')
  await noClipping(page)
  await button(page, '保存').click()
  await button(page, '助手设置').click()
  await button(page, '现在查一次').click()
  await expect(dialog(page)).toContainText('已用 1/3 次')
  await button(page, '返回').click()
  await expect(dialog(page)).toContainText('新馆周五延长开放')
  await expect(dialog(page).getByRole('link')).toHaveAttribute(
    'href',
    'https://library.example.org/latest',
  )
  await snap(page, 'inbox-phone')
  await noClipping(page)
  await page
    .context()
    .route('https://library.example.org/latest', (route) => route.fulfill({ body: '测试官网' }))
  const opened = page.waitForEvent('popup')
  await dialog(page).getByRole('link').click()
  const external = await opened
  await expect(external).toHaveURL('https://library.example.org/latest')
  await external.close()
  await button(page, '回复').click()
  await page.getByLabel('回复内容').fill('周五能看书到几点')
  await button(page, '取消').click()
  expect(provider.calls.length).toBe(1)
  expect(provider.lookups).toEqual([1, 2].map(() => ({ source: 'engineNews', q: '图书馆 时间' })))
  await button(page, '回复').click()
  await expect(page.getByLabel('回复内容')).toHaveValue('周五能看书到几点')
  await snap(page, 'inbox-first-reply')
  await dialog(page).getByRole('button', { name: '发送', exact: true }).click()
  await expect(page.locator('main .title')).toContainText('新馆周五延长开放')
  await expect(page.locator('article.assistant')).toHaveCount(2)
  await expect.poll(() => provider.calls.length).toBe(2)
  expect(JSON.stringify(provider.calls[1])).toContain('https://library.example.org/latest')
  expect(JSON.stringify(provider.calls[1])).not.toContain('我的私人安排')
  await page.locator('main .title').click()
  await button(page, '移入项目').click()
  await dialog(page).getByRole('button', { name: '假期阅读' }).click()
  await openInbox(page)
  await button(page, '消息选项').click()
  await button(page, '归档消息').click()
  await expect(dialog(page)).toContainText('还没有新线索')
  await button(page, '已归档的消息').click()
  await button(page, '消息选项').click()
  await button(page, '恢复消息').click()
  await button(page, '返回').click()
  await button(page, '打开回复对话').click()
  await expect(page.locator('main .title')).toContainText('新馆周五延长开放')
  // Bring the conclusion, not the rest of the inbox conversation, into the project.
  await button(page, '回答选项').last().click()
  await button(page, '引用到项目「假期阅读」').click()
  await expect(page.locator('main .title')).toContainText('假期阅读')
  await expect(button(page, '查看引用内容')).toBeVisible()
  expect(provider.calls).toHaveLength(2)
  await field(page).fill('整理周五计划')
  await button(page, '发送').click()
  await expect(field(page)).toHaveValue('')
  await expect.poll(() => provider.calls.length).toBe(3)
  expect(JSON.stringify(provider.calls[2])).not.toContain('周五能看书到几点')
  await button(page, '查看引用内容').click()
  await dialog(page)
    .getByRole('button', { name: /新馆周五延长开放/ })
    .click()
  await page.locator('main .title').click()
  await button(page, '移动对话').click()
  await button(page, '移回独立对话').click()
  await expect(dialog(page)).toHaveCount(0)
  await page.locator('main .title').click()
  await button(page, '归档').click()
  await nav(page)
  await expect(page.locator('main')).toHaveJSProperty('inert', true)
  await page.keyboard.press('Tab')
  await expect(button(page, '关闭导航')).toBeFocused()
  await dialog(page).getByRole('button', { name: '搜索', exact: true }).click()
  await page.getByRole('textbox', { name: '搜索对话、项目和资料' }).fill('周五能看书到几点')
  await dialog(page)
    .getByRole('button', { name: /周五能看书到几点/ })
    .click()
  await button(page, '恢复对话').click()
  await expect(field(page)).toBeEditable()
  await page.locator('main .title').click()
  await expect(button(page, '移入项目')).toBeVisible()
  await expect(button(page, '移动对话')).toHaveCount(0)
})
test('两段相关讨论在助手里相遇，搜索可跳转，排除后不再展示关联', async ({
  page,
  host,
  provider,
}) => {
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '仪器课程')
  await say(page, '本周学习非线性滤波器的原理')
  await button(page, '新建独立对话').click()
  await say(page, '能否比较非线性滤波器结构')
  await openInbox(page)
  await button(page, '助手设置').click()
  await page.getByRole('checkbox', { name: '发现相关讨论' }).check()
  await page.getByRole('checkbox', { name: /包括开启前/ }).check()
  await button(page, '保存').click()
  await expect(dialog(page)).toContainText('两次讨论都提到了')
  await expect(dialog(page)).toContainText('仪器课程')
  await snap(page, 'inbox-related')
  await noClipping(page)
  await button(page, '关闭').click()
  await button(page, '搜索').first().click()
  await page.getByRole('textbox', { name: '搜索对话、项目和资料' }).fill('非线性滤波器')
  await dialog(page)
    .getByRole('button', { name: /两次讨论都提到了/ })
    .click()
  await dialog(page).getByRole('button', { name: '仪器课程' }).click()
  await expect(page.locator('main .title')).toContainText('仪器课程')
  await page.locator('main .title').click()
  await button(page, '项目设置').click()
  await button(page, '从助手参考范围排除').click()
  await button(page, '排除').click()
  await expect(button(page, '重新允许助手参考')).toBeVisible()
  await button(page, '关闭').click()
  await openInbox(page)
  await expect(dialog(page)).toContainText('还没有新线索')
  expect(provider.calls).toHaveLength(2)
  expect(provider.lookups).toHaveLength(0)
})

test('窄屏按实际停留标记，设置遮住列表时和屏幕以外的来信保持未读', async ({
  page,
  host,
  provider,
  request,
}) => {
  test.setTimeout(42000)
  await page.setViewportSize({ width: 342, height: 604 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  async function call(op: string, args = {}) {
    const result = await request.post(host.base + 'api', {
      headers: { Authorization: 'Bearer ' + host.url.split('#')[1] },
      data: { op, ...args },
    })
    expect(result.status()).toEqual(200)
    return result.json()
  }
  const choice = (await call('overview')).defaults
  const { policy, generation } = await call('inbox')
  await call('set_inbox', { policy: { ...policy, local: true }, generation })
  for (const topic of [
    '干涉测量仪器',
    '电动汽车续航',
    '非线性滤波器',
    '数字信号处理',
    '分布式数据库',
    '周末徒步计划',
    '动态规划算法',
  ]) {
    for (const text of ['怎么理解' + topic, '比较' + topic + '的区别']) {
      await call('send', { input: { choice, request: crypto.randomUUID(), text } })
    }
  }
  await expect.poll(async () => (await call('overview')).inbox.unread).toBe(7)
  await openInbox(page)
  await expect(page.locator('.letter.unseen')).toHaveCount(7)
  await button(page, '助手设置').click()
  await page.waitForTimeout(1200)
  expect((await call('overview')).inbox.unread).toBe(7)
  await button(page, '返回').click()
  const first = page.locator('.letter').first(),
    last = page.locator('.letter').last()
  await expect(first).not.toHaveClass(/unseen/)
  await expect(last).toHaveClass(/unseen/)
  await last.evaluate((el) => el.scrollIntoView({ block: 'end' }))
  await expect(last).not.toHaveClass(/unseen/)
  expect((await call('overview')).inbox.unread).toBeGreaterThan(0)
  await noClipping(page)
})

test('可选的模型识别列出接收服务和独立限额，关闭后不再显示授权', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 330, height: 700 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await openInbox(page)
  await button(page, '助手设置').click()
  await button(page, '接入搜索来源').click()
  await page.getByRole('combobox', { name: '搜索服务' }).selectOption('searxng')
  await page.getByLabel('显示名称').fill('技术资料')
  await page.getByLabel('服务地址').fill(provider.url + '/engineContest')
  await button(page, '保存').click()
  await page.getByRole('checkbox', { name: '留意聊天里提过的事' }).check()
  const choose = page.getByRole('combobox', { name: '识别话题', exact: true })
  await expect(choose).toHaveValue('-1')
  await choose.selectOption('0')
  const daily = page.getByLabel('每天识别话题最多调用模型')
  await daily.selectOption('3')
  await expect(dialog(page)).toContainText('已发给这家服务')
  await noClipping(page)
  await snap(page, 'topic-model')
  await button(page, '保存').click()
  await button(page, '助手设置').click()
  await expect(daily).toHaveValue('3')
  await expect(choose).toHaveValue('0')
  await page.getByRole('checkbox', { name: '留意聊天里提过的事' }).uncheck()
  await button(page, '保存').click()
  await button(page, '助手设置').click()
  await page.getByRole('checkbox', { name: '留意聊天里提过的事' }).check()
  await expect(choose).toHaveValue('-1')
  expect(provider.calls).toHaveLength(0)
  expect(provider.lookups).toHaveLength(0)
})
