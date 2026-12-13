import { visitWorkspace } from './support'
import {
  test,
  expect,
  button,
  field,
  dialog,
  nav,
  setup,
  project,
  snap,
  noClipping,
} from './support'
import { openInvite, scan } from './pairing'
import { titleFrom } from '../src/note-title'
test('笔记名称优先使用标题或具体内容，不把客套话和链接当成名称', () => {
  expect(titleFrom('已按补充要求调整。只保留周末的课程。')).toBe('只保留周末的课程')
  expect(titleFrom('好的，以下是建议。\n## 基础选项\n- 说明')).toBe('基础选项')
  expect(titleFrom('收到。\n[最新说明](https://example.org/a/b)')).toBe('最新说明')
  expect(titleFrom('OK.\nDone.', '出行')).toBe('出行')
})
import type { Page } from '@playwright/test'

async function ask(p: Page, question: string) {
  await field(p).fill(question)
  await button(p, '发送').click()
  await expect(field(p)).toHaveValue('')
  await expect(p.locator('main .assistant .markup').last()).toBeVisible()
}
async function openEditor(p: Page) {
  await button(p, '回答选项').last().click()
  await button(p, '存为项目笔记').click()
}
async function openNote(p: Page) {
  await button(p, '项目资料').click()
  await dialog(p).getByText('周三安排.md', { exact: true }).first().click()
  await expect(button(p, '修改笔记')).toBeVisible()
}

test('手机整理一条回答，放弃时不产生资料，保存和修改后能查看依据、恢复及回到原文', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 390, height: 780 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '读书会')
  await ask(page, '是不是七点开始')
  await field(page).fill('还想问下一周')
  await openEditor(page)
  await button(page, '关闭').click()
  await expect(field(page)).toHaveValue('还想问下一周')
  await openEditor(page)
  const input = dialog(page).getByRole('textbox', { name: '内容', exact: true })
  await expect(input).toHaveValue(/七点/)
  await dialog(page).getByLabel('名称', { exact: true }).fill('周三安排')
  await input.fill('周三提前半小时到东门，带两本书。')
  await noClipping(page)
  await snap(page, 'project-note')
  await button(page, '存入项目').click()
  await expect(dialog(page)).toHaveCount(0)
  await expect(field(page)).toHaveValue('还想问下一周')
  expect(provider.calls.length).toBe(1)
  await openNote(page)
  await button(page, '修改笔记').click()
  await input.fill('周三改到西门，带三本书。')
  await button(page, '保存新版').click()
  await expect(dialog(page)).toContainText('带三本书')
  await button(page, '回到原回答').click()
  await expect(page.locator('main .assistant')).toBeInViewport()
  await button(page, '回答选项').last().click()
  await button(page, '查看项目笔记').click()
  await expect(dialog(page)).toContainText('西门')
  await button(page, '关闭').click()
  await ask(page, '按项目笔记，需要提前到吗')
  expect(JSON.stringify(provider.calls.at(-1))).toContain('带三本书')
  expect(JSON.stringify(provider.calls.at(-1))).not.toContain('带两本书')
  await button(page, '查看依据').click()
  await dialog(page).getByText('周三安排.md', { exact: false }).first().click()
  await expect(dialog(page)).toContainText('西门')
  await button(page, '来源与历史版本').click()
  await dialog(page)
    .getByRole('button', { name: /第 1 版/ })
    .click()
  await expect(dialog(page)).toContainText('东门')
  await button(page, '恢复这个版本').click()
  await button(page, '确认恢复').click()
  await expect(dialog(page)).toContainText('第 3 版')
  await button(page, '关闭').click()
  await openNote(page)
  await expect(dialog(page)).toContainText('东门')
  expect(provider.calls.length).toBe(2)
})

test('从对话把回答带到项目，两边草稿互不挤占；已发文字留在项目，未发的引用移出后失效', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 320, height: 645 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '行程')
  await field(page).fill('整理成清单')
  await nav(page)
  await button(page, '新建独立对话').click()
  await ask(page, '七点确认 私下的问题')
  await field(page).fill('这句先别发')
  await page.locator('main .title').click()
  await button(page, '移入项目').click()
  await dialog(page).getByRole('button', { name: '行程' }).click()
  await button(page, '回答选项').last().click()
  await button(page, '引用到项目「行程」').click()
  await expect(field(page)).toHaveValue('整理成清单')
  await expect(button(page, '查看引用内容')).toContainText('七点')
  await noClipping(page)
  await snap(page, 'project-quote')
  expect(provider.calls.length).toBe(1)
  await button(page, '查看引用内容').click()
  await expect(dialog(page)).toContainText('只引用这段文字')
  await button(page, '关闭').click()
  await button(page, '发送').click()
  await expect(page.locator('main .assistant .markup')).toContainText('七点')
  expect(JSON.stringify(provider.calls[1])).toContain('读书会')
  expect(JSON.stringify(provider.calls[1])).not.toContain('私下的问题')
  await button(page, '查看引用内容').click()
  await dialog(page)
    .getByRole('button', { name: /私下的问题/ })
    .click()
  await expect(field(page)).toHaveValue('这句先别发')
  await button(page, '回答选项').last().click()
  await button(page, '引用到项目「行程」').click()
  await field(page).fill('等明天再决定')
  await expect(button(page, '查看引用内容')).toHaveCount(2)
  await page.waitForTimeout(420)
  await host.stop()
  await host.start()
  await visitWorkspace(page, host.url)
  await nav(page)
  await button(page, '行程').click()
  await expect(field(page)).toHaveValue('等明天再决定')
  await expect(button(page, '查看引用内容')).toHaveCount(2)
  await page.locator('main .title').click()
  await dialog(page)
    .getByRole('button', { name: /私下的问题/ })
    .click()
  await expect(field(page)).toHaveValue('这句先别发')
  await page.locator('main .title').click()
  await button(page, '移动对话').click()
  await button(page, '移回独立对话').click()
  await nav(page)
  await button(page, '行程').click()
  await button(page, '发送').click()
  await expect(page.getByRole('alert')).toContainText('取消引用')
  await expect(field(page)).toHaveValue('等明天再决定')
  expect(provider.calls.length).toBe(2)
  await button(page, '取消引用回答').click()
  await button(page, '发送').click()
  await expect(field(page)).toHaveValue('')
  await expect(button(page, '查看引用内容')).toHaveCount(1)
})

test('笔记同时在两台设备打开，更新不覆盖，旧窗口保留用户输入', async ({
  page: owner,
  host,
  peer,
  browser,
  provider,
}) => {
  test.setTimeout(48000)
  const phone = await browser.newPage({ viewport: { width: 320, height: 612 }, locale: 'zh-CN' })
  try {
    await visitWorkspace(owner, host.url)
    await phone.goto(peer.url)
    await setup(owner, provider.url)
    await project(owner, '出发安排')
    await ask(owner, '是不是七点开始')
    await openInvite(owner)
    await scan(owner, phone)
    await button(owner, '数字一致，允许').click()
    await expect(dialog(phone)).toHaveCount(0, { timeout: 9000 })
    await button(owner, '关闭').click()
    await nav(phone)
    await button(phone, '出发安排').click()
    await openEditor(phone)
    await dialog(phone).getByLabel('名称', { exact: true }).fill('周三安排')
    const phoneInput = dialog(phone).getByRole('textbox', { name: '内容', exact: true })
    await phoneInput.fill('最初约在南门见')
    await button(phone, '存入项目').click()
    await expect(dialog(phone)).toHaveCount(0)
    await openNote(owner)
    await openNote(phone)
    await button(phone, '修改笔记').click()
    await phoneInput.fill('手机里还没发的内容')
    await button(owner, '修改笔记').click()
    await dialog(owner)
      .getByRole('textbox', { name: '内容', exact: true })
      .fill('家里决定改在北门见')
    await button(owner, '保存新版').click()
    await expect(dialog(owner)).toContainText('改在北门见')
    await button(phone, '保存新版').click()
    const mine = dialog(phone).getByRole('textbox', { name: '我的内容', exact: true })
    await expect(dialog(phone).getByRole('region', { name: '笔记有了新版' })).toBeInViewport()
    await expect(dialog(phone)).toContainText('改在北门见')
    await expect(mine).toHaveValue('手机里还没发的内容')
    await snap(phone, 'note-conflict')
    await noClipping(phone)
    await button(owner, '修改笔记').click()
    await dialog(owner)
      .getByRole('textbox', { name: '内容', exact: true })
      .fill('七点北门见，带上雨伞')
    await button(owner, '保存新版').click()
    await expect(dialog(owner)).toContainText('带上雨伞')
    await button(phone, '存为第 3 版').click()
    await expect(dialog(phone)).toContainText('七点北门见，带上雨伞')
    await expect(mine).toHaveValue('手机里还没发的内容')
    await mine.fill('七点北门见，带上雨伞和周三的书')
    await button(phone, '存为第 4 版').click()
    await expect(dialog(phone)).toContainText('雨伞和周三的书')
    await expect(dialog(owner)).toContainText('雨伞和周三的书')
    await button(phone, '来源与历史版本').click()
    await expect(dialog(phone)).toContainText('第 2 版')
    await expect(dialog(phone)).toContainText('第 4 版')
    expect(provider.calls).toHaveLength(1)
  } finally {
    await phone.close()
  }
})
