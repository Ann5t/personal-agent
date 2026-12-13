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

const send = async (page: Page, text: string) => {
  await field(page).fill(text)
  await button(page, '发送').click()
  await expect(field(page)).toHaveValue('')
}
test('正在生成时还能补充问题，只停止指定的回答', async ({ page, host, provider }) => {
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await send(page, '慢回答')
  await expect(button(page, '停止')).toBeVisible()
  await send(page, '接着问')
  await expect(page.locator('main .markup')).toHaveCount(1)
  await page.locator('main .assistant').first().getByRole('button', { name: '停止' }).click()
  await expect(page.getByText('已停止', { exact: true })).toBeVisible()
  await expect(page.locator('main .markup')).toHaveCount(1)
  await expect(page.getByRole('link', { name: '原文' })).toHaveAttribute(
    'href',
    'https://example.org/info',
  )
  await button(page, '回答选项').last().click()
  await button(page, '引用回答').click()
  await expect(button(page, '取消引用回答')).toBeVisible()
  await button(page, '取消引用回答').click()
  await send(page, '拒绝访问')
  await expect(page.getByText(/密钥无效/)).toBeVisible()
  await expect(page.locator('body')).not.toContainText('never-show-this')
  await button(page, '重新编辑').last().click()
  await expect(field(page)).toHaveValue('拒绝访问')
})

test('在路上中断，重开后仍能发已选附件，发送成功不再留下旧草稿', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 320, height: 640 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '有点长的图书馆借阅资料准备和公益活动筹备项目')
  const choose = page.waitForEvent('filechooser')
  await button(page, '添加附件').click()
  await (
    await choose
  ).setFiles([
    { name: '备忘.txt', mimeType: 'text/plain', buffer: Buffer.from('会议七点') },
    { name: '仅这次.txt', mimeType: 'text/plain', buffer: Buffer.from('第二份材料') },
  ])
  await button(page, '同时存入项目资料 备忘.txt').click()
  await field(page).fill('还没发出')
  await page.waitForTimeout(600)
  await host.stop()
  await host.start()
  await visitWorkspace(page, host.url)
  await nav(page)
  await page.getByRole('button', { name: /有点长的图书馆/ }).click()
  await expect(button(page, '移除 备忘.txt')).toBeVisible()
  await expect(field(page)).toHaveValue('还没发出')
  await button(page, '发送').click()
  await expect(page.locator('main .assistant .markup')).toContainText('七点')
  await button(page, '项目资料').click()
  await expect(dialog(page)).toContainText('备忘.txt')
  await expect(dialog(page)).not.toContainText('仅这次.txt')
  await button(page, '关闭').click()
  await button(page, '仅这次.txt').click()
  await button(page, '存入项目资料').click()
  await button(page, '关闭').click()
  await button(page, '项目资料').click()
  await expect(dialog(page)).toContainText('仅这次.txt')
  await button(page, '关闭').click()
  await page.reload()
  await nav(page)
  await page.getByRole('button', { name: /有点长的图书馆/ }).click()
  await expect(field(page)).toBeEditable()
  await expect(field(page)).toHaveValue('')
  await expect(page.locator('.attachment')).toHaveCount(0)
  await noClipping(page)
})

test('一条独立对话可以移入项目、移出、归档、搜索并恢复', async ({ page, host, provider }) => {
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '课外阅读')
  await button(page, '新建独立对话').click()
  await send(page, '书单要不要分组')
  await page.locator('main .title').click()
  await button(page, '移入项目').click()
  await dialog(page).getByRole('button', { name: '课外阅读' }).click()
  await expect(dialog(page)).not.toBeVisible()
  await page.getByRole('navigation').getByRole('button', { name: '课外阅读' }).click()
  await page.locator('main .title').click()
  await dialog(page).getByRole('button', { name: '书单要不要分组' }).click()
  await page.locator('main .title').click()
  await button(page, '移动对话').click()
  await button(page, '移回独立对话').click()
  await page.locator('main .title').click()
  await button(page, '归档').click()
  await button(page, '搜索历史').click()
  await page.getByRole('textbox', { name: '搜索对话、项目和资料' }).fill('书单')
  await expect(dialog(page)).toContainText('独立对话')
  await dialog(page).getByRole('button', { name: /书单/ }).last().click()
  await expect(button(page, '恢复对话')).toBeVisible()
  await button(page, '恢复对话').click()
  await expect(field(page)).toBeEditable()
  await expect(page.locator('main .assistant .markup')).toBeVisible()
})

test('手机改变模型后取消外发，草稿保留，确认只执行一次', async ({ page, host, provider }) => {
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '我的笔记')
  await button(page, '设置').click()
  await setup(page, provider.url, '另一个接入', 'responses')
  await dialog(page).getByRole('button', { name: '关闭' }).click()
  await page.setViewportSize({ width: 360, height: 740 })
  await field(page).fill('只发给我选定的服务')
  await button(page, '选择本条消息的模型和联网').click()
  await page.locator('.model-name').click()
  await dialog(page).getByRole('button', { name: '阅读模型' }).last().click()
  await button(page, '模型联网').click()
  await button(page, '关闭选择').click()
  await button(page, '发送').click()
  await expect(dialog(page)).toContainText('另一个接入')
  await snap(page, 'consent')
  await button(page, '取消').last().click()
  expect(provider.calls).toHaveLength(0)
  await expect(field(page)).toHaveValue('只发给我选定的服务')
  await button(page, '发送').click()
  await button(page, '允许这一次').click()
  await expect(page.locator('main .assistant .markup')).toBeVisible()
  expect(provider.calls).toHaveLength(1)
  expect(provider.calls[0].tools).toEqual([{ type: 'web_search' }])
  await send(page, '再问一次')
  await expect(page.locator('main .assistant .markup')).toHaveCount(2)
  expect(provider.calls[1].messages).toBeDefined()
})

test('中文输入法和长名字不占掉发送按钮，收起浮窗保留输入', async ({ page, host, provider }) => {
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await field(page).fill('先记录，再继续')
  await field(page).dispatchEvent('compositionstart')
  await field(page).dispatchEvent('keydown', { key: 'Enter', code: 'Enter', isComposing: true })
  await field(page).dispatchEvent('compositionend')
  expect(provider.calls).toHaveLength(0)
  await button(page, '选择本条消息的模型和联网').click()
  await page.locator('.model-name').click()
  await page.getByRole('button', { name: /长名称用于/ }).click()
  await page.keyboard.press('Escape')
  for (const width of [320, 360, 390, 430, 800, 930, 1120, 1366]) {
    await page.setViewportSize({ width, height: 708 })
    await expect(field(page)).toHaveValue('先记录，再继续')
    await noClipping(page)
    await button(page, '全部资料').click()
    await page.keyboard.press('Escape')
  }
  await expect(button(page, '发送')).toBeEnabled()
})

test('更换项目的默认服务前能看见发送范围，取消不改设置', async ({ page, host, provider }) => {
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '读书会')
  await button(page, '设置').click()
  await setup(page, provider.url, '自己的服务', 'responses')
  await dialog(page).getByRole('button', { name: '关闭' }).click()
  await page.setViewportSize({ width: 360, height: 740 })
  await page.locator('main .title').click()
  await button(page, '项目默认模型与联网').click()
  await page.locator('.model-name').click()
  await dialog(page).getByRole('button', { name: '阅读模型' }).last().click()
  await expect(dialog(page).getByRole('note')).toContainText('近期对话')
  await expect(dialog(page)).toContainText(provider.url)
  await expect(button(page, '确认更换服务')).toBeVisible()
  await button(page, '关闭选择').click()
  if (await dialog(page).isVisible()) await button(page, '关闭').last().click()
  await send(page, '接着聊')
  await expect(page.locator('main .assistant .markup')).toBeVisible()
  expect(provider.calls).toHaveLength(1)
  expect(provider.calls[0].messages).toBeDefined()
})
