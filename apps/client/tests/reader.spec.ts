import { test, expect, button, field, dialog, setup, project, snap, nav } from './support'
import { writeFile } from 'node:fs/promises'
import { join } from 'node:path'
import type { Page } from '@playwright/test'

async function book(page: Page) {
  const doc = await page.context().newPage()
  await doc.setContent(
    '<!DOCTYPE html><html lang="zh-CN"><meta charset=utf-8><style>body{margin:32px;font:17px/1.8 sans-serif} section+section{break-before:page} h1{font-size:24px;color:#146855}p{white-space:normal}</style><section><h1>六月共读计划</h1><p>携带一本喜欢的书。</p><p>带上写有疑问的便签。</p></section><section><h1>周三的时间</h1><p>活动在晚上七点开始。</p><p>Meet in the library.</p></section>',
  )
  const pdf = await doc.pdf({ format: 'A5', printBackground: true })
  await doc.close()
  if (process.env.PA_SHOTS) await writeFile(join(process.env.PA_SHOTS, 'reader-fixture.pdf'), pdf)
  return { name: '共读手册.pdf', buffer: pdf, mimeType: 'application/pdf' }
}

test('手机上打开两页中英手册，看完第 2 页返回，草稿和阅读位置还在', async ({
  page,
  host,
  provider,
}) => {
  const errors: string[] = []
  page.on('pageerror', (e) => errors.push(e.message))
  await page.setViewportSize({ width: 390, height: 810 })
  await page.goto(host.url)
  await setup(page, provider.url)
  await project(page, '阅读组')
  await field(page).fill('在几点集合')
  await button(page, '项目资料').click()
  const chooser = page.waitForEvent('filechooser')
  await button(page, '上传资料').click()
  await (await chooser).setFiles(await book(page))
  await dialog(page).getByText('共读手册.pdf', { exact: true }).click()
  await expect(dialog(page).getByRole('img', { name: '第 1 页' })).toBeVisible()
  await expect(dialog(page)).toContainText('六月共读计划')
  await button(page, '下一页').click()
  await expect(dialog(page)).toContainText('活动在晚上七点开始')
  await snap(page, 'pdf-page')
  await button(page, '放大页面').click()
  await button(page, '适合宽度').click()
  await button(page, '返回').click()
  await dialog(page).getByText('共读手册.pdf', { exact: true }).click()
  await expect(dialog(page).getByRole('img', { name: '第 2 页' })).toBeVisible()
  await button(page, '关闭').click()
  await expect(field(page)).toHaveValue('在几点集合')
  await sendQuestion(page)
  expect(JSON.stringify(provider.calls[0])).toContain('活动在晚上七点开始')
  await button(page, '查看依据').click()
  await expect(dialog(page).locator('.source-excerpt').first()).toContainText('活动在晚上七点开始')
  await dialog(page)
    .getByText(/共读手册/)
    .first()
    .click()
  await expect(dialog(page)).toContainText('活动在晚上七点开始')
  expect(errors).toEqual([])
  await button(page, '关闭').click()
  await nav(page)
  await button(page, '搜索').first().click()
  await page.getByRole('textbox', { name: /搜索对话/ }).fill('library')
  await dialog(page)
    .getByRole('button', { name: /共读手册/ })
    .click()
  await expect(dialog(page)).toContainText('Meet in the library')
})

async function sendQuestion(page: Page) {
  await field(page).fill('请参考项目资料，周三几点？')
  await button(page, '发送').click()
  await expect(page.locator('main .assistant .markup')).toContainText('七点')
}

test('错误 PDF 也能保留原件、下载，不能显示虚构页数或正文', async ({ page, host }) => {
  await page.goto(host.url)
  await project(page, '文件收集')
  await button(page, '项目资料').click()
  const picker = page.waitForEvent('filechooser')
  await button(page, '上传资料').click()
  await (
    await picker
  ).setFiles({
    name: '损坏文件.pdf',
    mimeType: 'application/pdf',
    buffer: Buffer.from('%PDF-1.5 broken'),
  })
  await dialog(page).getByText('损坏文件.pdf', { exact: true }).click()
  await expect(dialog(page)).toContainText('无法预览')
  await expect(button(page, '下载原件')).toBeEnabled()
  await expect(button(page, '下一页')).toHaveCount(0)
})

test('临时切走并重启，读到一半的对话能回到原消息，不会跳到末尾', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 365, height: 680 })
  await page.goto(host.url)
  await setup(page, provider.url)
  await project(page, '读到一半')
  for (let i = 0; i < 5; i++) {
    await field(page).fill('第' + i + '节。' + '请问这段话该如何理解？'.repeat(12))
    await button(page, '发送').click()
    await expect(page.locator('main .assistant .markup')).toHaveCount(i + 1)
  }
  const first = page.locator('main .user').nth(1)
  await first.evaluate((node) => node.scrollIntoView({ block: 'start' }))
  await expect(button(page, '回到最新消息')).toBeVisible()
  const y = (await first.boundingBox())!.y
  await page.waitForTimeout(440)
  await host.stop()
  await host.start()
  await page.goto(host.url)
  await nav(page)
  await page.getByRole('button', { name: '读到一半', exact: true }).click()
  await expect(button(page, '回到最新消息')).toBeVisible()
  await expect.poll(async () => Math.abs((await first.boundingBox())!.y - y)).toBeLessThan(4)
  await button(page, '回到最新消息').click()
  await expect(button(page, '回到最新消息')).toHaveCount(0)
})

test('上传新版后能预览旧内容，取消不覆盖，确认后保留三版', async ({ page, host }) => {
  await page.setViewportSize({ width: 375, height: 749 })
  await page.goto(host.url)
  await project(page, '课程笔记')
  await button(page, '项目资料').click()
  async function upload(action: string, text: string) {
    const pick = page.waitForEvent('filechooser')
    await button(page, action).click()
    await (
      await pick
    ).setFiles({ name: '日程.txt', mimeType: 'text/plain', buffer: Buffer.from(text) })
  }
  await upload('上传资料', '上午听讲')
  await dialog(page).getByText('日程.txt', { exact: true }).click()
  await expect(dialog(page)).toContainText('上午听讲')
  await button(page, '管理资料').click()
  await upload('上传同名新版本', '下午实践')
  await expect(dialog(page)).toContainText('下午实践')
  await button(page, '来源与历史版本').click()
  await dialog(page)
    .getByRole('button', { name: /第 1 版/ })
    .click()
  await expect(dialog(page)).toContainText('上午听讲')
  await button(page, '恢复这个版本').click()
  await button(page, '取消').click()
  await expect(button(page, '恢复这个版本')).toBeVisible()
  await button(page, '恢复这个版本').click()
  await button(page, '确认恢复').click()
  await expect(dialog(page)).toContainText('第 3 版 · 当前')
  await expect(dialog(page)).toContainText('第 2 版')
  await button(page, '返回').click()
  await expect(dialog(page)).toContainText('上午听讲')
  await expect(dialog(page)).not.toContainText('下午实践')
})
