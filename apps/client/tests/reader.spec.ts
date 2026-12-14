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
  nav,
  noClipping,
} from './support'
import { openInvite, scan } from './pairing'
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
  await page.addInitScript(() => {
    Reflect.deleteProperty(Promise, 'withResolvers')
    Reflect.deleteProperty(Element.prototype, 'replaceChildren')
    Reflect.deleteProperty(ArrayBuffer.prototype, 'transferToFixedLength')
    Reflect.deleteProperty(window, 'Worker')
  })
  await page.setViewportSize({ width: 390, height: 810 })
  await visitWorkspace(page, host.url)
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
  await expect(dialog(page).locator('.paper-tools')).toHaveCount(1)
  await button(page, '下一页').click()
  await expect(dialog(page)).toContainText('活动在晚上七点开始')
  await expect(dialog(page).locator('.paper-tools')).toHaveCount(1)
  const ink = await dialog(page)
    .locator('canvas')
    .evaluate((canvas: HTMLCanvasElement) => {
      const data = canvas.getContext('2d')!.getImageData(0, 0, canvas.width, canvas.height).data
      // Text selection alone can succeed even if the page is completely white.
      let pixels = 0
      for (let i = 0; i < data.length; i += 4)
        if (data[i] < 180 && data[i + 3] === 255 && ++pixels > 100) return true
      return false
    })
  expect(ink).toBeTruthy()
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

test('手机追问原话时显示本页摘录，可以打开确切页面并返回', async ({ page, host, provider }) => {
  await page.setViewportSize({ width: 360, height: 720 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '资料核对')
  await button(page, '项目资料').click()
  const chooser = page.waitForEvent('filechooser')
  await button(page, '上传资料').click()
  await (await chooser).setFiles(await book(page))
  await expect(dialog(page)).toContainText('共读手册.pdf')
  await button(page, '关闭').click()
  await sendQuestion(page)
  await expect(page.locator('main .passage')).toHaveCount(0)
  await field(page).fill('请引用第二页里写明活动时间的原句')
  await button(page, '发送').click()
  const passage = page.locator('main .passage')
  await expect(passage).toContainText('活动在晚上七点开始')
  await expect(passage).not.toContainText('携带一本')
  await expect(passage).not.toContainText('第 1 页')
  await field(page).fill('记得带书')
  await noClipping(page)
  await snap(page, 'mobile-passage')
  await passage.getByRole('button', { name: /共读手册.pdf.*第 2 页/ }).click()
  await expect(dialog(page).getByRole('img', { name: '第 2 页' })).toBeVisible()
  await button(page, '关闭').click()
  await expect(field(page)).toHaveValue('记得带书')
})

test('错误 PDF 也能保留原件、下载，不能显示虚构页数或正文', async ({ page, host }) => {
  await visitWorkspace(page, host.url)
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

test('阅读器脚本加载失败时可以下载原件、返回资料并继续聊天', async ({ page, host }) => {
  await visitWorkspace(page, host.url)
  await project(page, '资料查阅')
  await field(page).fill('还没发出的消息')
  await button(page, '项目资料').click()
  const chooser = page.waitForEvent('filechooser')
  await button(page, '上传资料').click()
  await (await chooser).setFiles(await book(page))
  const file = dialog(page).getByText('共读手册.pdf', { exact: true })
  await expect(file).toBeVisible()
  await page.route('**/assets/pdf-*.js', (route) => route.abort())
  await file.click()
  await expect(dialog(page)).toContainText('阅读器未加载')
  await expect(button(page, '下载原件')).toBeEnabled()
  await button(page, '返回').click()
  await expect(file).toBeVisible()
  await button(page, '关闭').click()
  await expect(field(page)).toHaveValue('还没发出的消息')
})

test('临时切走并重启，读到一半的对话能回到原消息，不会跳到末尾', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 365, height: 680 })
  await visitWorkspace(page, host.url)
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
  await visitWorkspace(page, host.url)
  await nav(page)
  await page.getByRole('button', { name: '读到一半', exact: true }).click()
  await expect(button(page, '回到最新消息')).toBeVisible()
  await expect.poll(async () => Math.abs((await first.boundingBox())!.y - y)).toBeLessThan(4)
  await button(page, '回到最新消息').click()
  await expect(button(page, '回到最新消息')).toHaveCount(0)
})

test('上传新版后能预览旧内容，取消不覆盖，确认后保留三版', async ({ page, host }) => {
  await page.setViewportSize({ width: 375, height: 749 })
  await visitWorkspace(page, host.url)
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

async function connect(owner: Page, phone: Page) {
  await openInvite(owner)
  await scan(owner, phone)
  await button(owner, '数字一致，允许').click()
  await expect(dialog(phone)).toHaveCount(0, { timeout: 9000 })
  await button(owner, '关闭').click()
  await nav(phone)
  await button(phone, '一起阅读').click()
  await expect(field(phone)).toBeEditable()
}

function savedAt(p: Page, start: string) {
  return p
    .waitForResponse((response) => {
      if (!response.url().endsWith('/api')) return false
      const command = response.request().postDataJSON()
      return command.op === 'save_cursor' && command.key.startsWith(start)
    })
    .then((response) => response.json())
}

test('电脑读到一半，手机打开同一段并发消息，电脑原地等待；主动发送才跟到新回复', async ({
  page,
  host,
  peer,
  browser,
  provider,
}) => {
  test.setTimeout(50000)
  const phone = await browser.newPage({ viewport: { width: 345, height: 695 }, locale: 'zh-CN' })
  try {
    await page.setViewportSize({ width: 1200, height: 715 })
    await visitWorkspace(page, host.url)
    await phone.goto(peer.url)
    await setup(page, provider.url)
    await project(page, '一起阅读')
    for (let i = 1; i <= 6; i++) {
      await field(page).fill(
        '第' +
          i +
          '节。' +
          '从这里开始，先观察同一个街角清晨和傍晚的颜色，再比较不同季节的变化。'.repeat(9),
      )
      await button(page, '发送').click()
      await expect(page.locator('main .assistant .markup')).toHaveCount(i)
    }
    const paragraph = page.locator('main .user').nth(1)
    const saved = savedAt(page, 'chat:')
    await paragraph.evaluate((node) => node.scrollIntoView({ block: 'start' }))
    expect((await saved).accepted).toBe(true)
    const old = (await paragraph.boundingBox())!.y
    await field(page).fill('电脑专用草稿')
    await connect(page, phone)
    await expect(field(phone)).toHaveValue('')
    const resumed = phone.locator('main .user').nth(1)
    await expect(resumed).toBeInViewport()
    const scrollTop = (await phone.getByRole('log').boundingBox())!.y
    await expect
      .poll(async () => Math.abs((await resumed.boundingBox())!.y - scrollTop))
      .toBeLessThan(5)
    await field(phone).fill('手机补充一张雨天照片可以吗？')
    const latest = savedAt(phone, 'chat:')
    await button(phone, '发送').click()
    await expect(phone.locator('main .assistant .markup')).toHaveCount(7)
    expect((await latest).accepted).toBe(true)
    await expect(button(phone, '回到最新消息')).toHaveCount(0)
    await expect(button(page, '回到最新消息')).toContainText('新消息')
    await expect
      .poll(async () => Math.abs((await paragraph.boundingBox())!.y - old))
      .toBeLessThan(4)
    await expect(field(page)).toHaveValue('电脑专用草稿')
    await snap(page, 'read-waiting')
    await noClipping(page)
    await button(page, '回到最新消息').click()
    await expect(page.locator('main .user').last()).toBeInViewport()
    await expect(button(page, '回到最新消息')).toHaveCount(0)
  } finally {
    await phone.close()
  }
})

test('手机接着看第二页，引用第一页后在电脑翻页，核对引用不能抹掉电脑的阅读进度', async ({
  page,
  host,
  peer,
  browser,
  provider,
}) => {
  test.setTimeout(50000)
  const phone = await browser.newPage({ viewport: { width: 320, height: 682 }, locale: 'zh-CN' })
  const see = async (p: Page, n: number) =>
    expect(dialog(p).getByRole('img', { name: '第 ' + n + ' 页' })).toBeVisible()
  const open = async (p: Page) => {
    await button(p, '项目资料').click()
    await dialog(p).getByText('共读手册.pdf', { exact: true }).click()
  }
  const turn = async (p: Page, n: number) => {
    const update = savedAt(p, 'pdf:')
    await button(p, n === 1 ? '上一页' : '下一页').click()
    await see(p, n)
    expect((await update).accepted).toBe(true)
  }
  try {
    await visitWorkspace(page, host.url)
    await phone.goto(peer.url)
    await setup(page, provider.url)
    await project(page, '一起阅读')
    await button(page, '项目资料').click()
    const choose = page.waitForEvent('filechooser')
    await button(page, '上传资料').click()
    await (await choose).setFiles(await book(page))
    await dialog(page).getByText('共读手册.pdf', { exact: true }).click()
    await see(page, 1)
    await turn(page, 2)
    await button(page, '关闭').click()
    await connect(page, phone)
    await field(phone).fill('带哪本书好？')
    await open(phone)
    await see(phone, 2)
    await turn(phone, 1)
    await button(phone, '引用到消息').click()
    const chip = button(phone, '核对引用 共读手册.pdf 第 1 页')
    await expect(chip).toContainText('第 1 页')
    await expect(field(phone)).toHaveValue('带哪本书好？')
    await snap(phone, 'read-citation')
    await noClipping(phone)
    await open(page)
    await see(page, 1)
    await turn(page, 2)
    await button(page, '关闭').click()
    await chip.click()
    await see(phone, 1)
    await button(phone, '关闭').click()
    await open(phone)
    await see(phone, 2)
    await button(phone, '关闭').click()
    await button(phone, '发送').click()
    const file = phone.locator('main .user .file-link')
    await expect(file).toContainText('第 1 页')
    await file.click()
    await see(phone, 1)
    await button(phone, '关闭').click()
    await open(phone)
    await see(phone, 2)
  } finally {
    await phone.close()
  }
})

test('17 MiB 教材按页加载，模型实际收到原页图，追问下一页，引用和下载回到同一版本', async ({
  page,
  host,
  provider,
}) => {
  test.setTimeout(120_000)
  await page.setViewportSize({ width: 390, height: 810 })
  const ranges: string[] = []
  page.on('request', (r) => {
    if (r.url().includes('/api/download/') && r.headers()['range'])
      ranges.push(r.headers()['range'])
  })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '光电学')
  await button(page, '项目资料').click()
  const pdf = await book(page)
  const raw = pdf.buffer
  // Add legal whitespace before xref, leaving the original object offsets intact.
  const xref = raw.lastIndexOf(Buffer.from('\nxref\n'))
  expect(xref).toBeGreaterThan(0)
  const extra = Buffer.alloc(17 * 1024 * 1024, 32)
  const tail = raw
    .subarray(xref + 1)
    .toString('latin1')
    .replace(/startxref\s+(\d+)/, (_m, n) => 'startxref\n' + (Number(n) + extra.length))
  const bytes = Buffer.concat([raw.subarray(0, xref + 1), extra, Buffer.from(tail, 'latin1')])
  const select = page.waitForEvent('filechooser')
  await button(page, '上传资料').click()
  await (await select).setFiles({ ...pdf, buffer: bytes })
  const row = dialog(page).getByText(pdf.name, { exact: true })
  await expect(row).toBeVisible({ timeout: 60000 })
  // A range failure after upload must not be confused with a corrupt file.
  // Retry the same stored version in place, without selecting it again.
  let interrupted = false
  await page.route('**/api/download/**', async (route) => {
    if (!interrupted && route.request().headers().range) {
      interrupted = true
      await route.fulfill({ status: 503, body: '' })
    } else await route.continue()
  })
  await row.click()
  await expect(dialog(page)).toContainText('原页读取中断')
  await expect(button(page, '下载原件')).toBeEnabled()
  await button(page, '重试预览').click()
  await expect(dialog(page)).toContainText('六月共读计划', { timeout: 18000 })
  expect(ranges.length).toBeGreaterThan(1)
  const dl = page.waitForEvent('download')
  await button(page, '下载原件').click()
  const { readFile } = await import('node:fs/promises')
  const original = await readFile(await (await dl).path())
  expect(original.equals(bytes)).toBeTruthy()
  await button(page, '关闭').click()
  for (const [i, text] of ['看一下原文第1页的标题', '下一页呢'].entries()) {
    await button(page, '选择本条消息的模型和联网').click()
    await page.locator('.model-name').click()
    await dialog(page)
      .getByRole('button', { name: /长名称用于/ })
      .click()
    await page.keyboard.press('Escape')
    await field(page).fill(text)
    await button(page, '发送').click()
    await expect.poll(() => provider.calls.length, { timeout: 20000 }).toBe(i + 1)
    const messages = provider.calls[i].messages as { role: string; content: unknown }[]
    const last = messages.at(-1)!.content as { text?: string; image_url?: { url: string } }[]
    expect(last[0].text).toBe(text)
    const pixels = last[1].image_url!.url
    expect(pixels.startsWith('data:image/jpeg;base64,')).toBeTruthy()
    const context = messages.find((m) => String(m.content).startsWith('【应用资料】'))!
    expect(context.content).toContain('第 ' + (i + 1) + ' 页的原页图')
    expect(context.content).not.toContain('"url":""')
    const color = await page.evaluate(async (url) => {
      const img = new Image()
      img.src = url
      await img.decode()
      const canvas = document.createElement('canvas')
      canvas.width = img.width
      canvas.height = img.height
      const ctx = canvas.getContext('2d')!
      ctx.drawImage(img, 0, 0)
      const data = ctx.getImageData(0, 0, img.width, img.height).data
      let n = 0
      for (let j = 0; j < data.length; j += 4) if (data[j + 1] > data[j] + 30) n++
      return n
    }, pixels)
    expect(color).toBeGreaterThan(100)
    await expect(button(page, '查看依据')).toHaveCount(i + 1)
    await button(page, '查看依据').last().click()
    await expect(dialog(page)).toContainText('第 ' + (i + 1) + ' 页 · 原页图')
    await snap(page, 'pdf-evidence-' + (i + 1))
    await dialog(page)
      .getByText(/共读手册/)
      .first()
      .click()
    await expect(dialog(page).getByRole('img', { name: '第 ' + (i + 1) + ' 页' })).toBeVisible()
    await button(page, '关闭').click()
  }
})

test('在 PDF 原件中跨页查找，标亮后返回先收起查找，停留在结果页', async ({ page, host }) => {
  await page.setViewportSize({ width: 320, height: 655 })
  await visitWorkspace(page, host.url)
  await project(page, '校对手册')
  await button(page, '项目资料').click()
  const chooser = page.waitForEvent('filechooser')
  await button(page, '上传资料').click()
  await (await chooser).setFiles(await book(page))
  const sheet = dialog(page)
  await sheet
    .getByRole('button', { name: /共读手册.pdf/ })
    .first()
    .click()
  await expect(sheet.getByRole('img', { name: '第 1 页' })).toBeVisible()
  await button(page, '在 PDF 中查找').click()
  const input = sheet.getByLabel('查找文档中的文字')
  await input.fill('the LIBRARY')
  await input.press('Enter')
  await expect(sheet.getByRole('img', { name: '第 2 页' })).toBeVisible()
  await expect(sheet.locator('.paper-match').first()).toBeVisible()
  await noClipping(page)
  await expect(sheet.locator('.paper-match').first()).toBeInViewport()
  await expect(sheet.locator('.paper-match').first()).toHaveCSS(
    'background-color',
    'rgba(255, 200, 66, 0.5)',
  )
  await snap(page, 'pdf-find')
  await input.fill('不在文档中')
  await sheet.getByRole('button', { name: '查找', exact: true }).click()
  await expect(sheet).toContainText('在可读文字中未找到')
  await input.fill('活动在晚上')
  await input.press('Enter')
  await expect(sheet.locator('.paper-match').first()).toBeVisible()
  await page.keyboard.press('Escape')
  await expect(input).toHaveCount(0)
  await expect(sheet.getByRole('img', { name: '第 2 页' })).toBeVisible()
  await expect(sheet.locator('.paper-match')).toHaveCount(0)
})
