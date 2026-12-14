import {
  test,
  expect,
  button,
  dialog,
  field,
  setup,
  project,
  nav,
  noClipping,
  snap,
  visitWorkspace,
} from './support'
import type { Page } from '@playwright/test'

const doc = (name: string, text: string) => ({
  name,
  mimeType: 'text/plain',
  buffer: Buffer.from(text),
})
const select = async (page: Page, label: string, items: ReturnType<typeof doc>[]) => {
  const picker = page.waitForEvent('filechooser')
  await button(page, label).click()
  await (await picker).setFiles(items)
}

test('从独立对话只保存一份原件到新项目，删除源附件后按来源找到副本', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 320, height: 640 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  const name = '定位单.txt'
  await select(page, '添加附件', [doc(name, '装货车位 5756'), doc('其他.txt', '仅在原对话')])
  await field(page).fill('核对两份信息')
  await button(page, '发送').click()
  await expect(page.locator('main .assistant .markup')).toHaveCount(1)
  await button(page, '对话附件').click()
  await dialog(page).getByText(name, { exact: true }).first().click()
  await button(page, '另存到项目').click()
  await page.getByLabel('新项目名称').fill('仓库清点')
  await noClipping(page)
  await snap(page, 'library-copy')
  await button(page, '新建并保存').click()
  await expect(dialog(page)).toContainText('5756')
  await button(page, '删除附件').click()
  await button(page, '确认删除').click()
  await dialog(page)
    .getByRole('button', { name: /最近删除/ })
    .click()
  await button(page, '彻底删除 ' + name).click()
  await button(page, '永久删除').click()
  await expect(dialog(page)).toContainText('最近删除为空')
  await button(page, '关闭').click()
  await nav(page)
  await button(page, '仓库清点').click()
  await button(page, '项目资料').click()
  await expect(dialog(page)).toContainText(name)
  await expect(dialog(page)).not.toContainText('其他.txt')
  await select(page, '上传', [doc('二次核对.txt', '装货车位更改至 5760')])
  const filter = page.getByLabel('按资料来源筛选')
  await filter.selectOption('upload')
  await expect(dialog(page)).toContainText('二次核对')
  await expect(dialog(page)).not.toContainText(name)
  await filter.selectOption('saved')
  await expect(dialog(page)).not.toContainText('二次核对')
  await noClipping(page)
  await snap(page, 'library-origin')
  await dialog(page).getByText(name, { exact: true }).first().click()
  await expect(dialog(page)).toContainText('装货车位 5756')
})

test('整批导入多于十二份项目资料，丢掉上传回执后重开浮窗从该段继续', async ({ page, host }) => {
  await page.setViewportSize({ width: 360, height: 730 })
  await visitWorkspace(page, host.url)
  await project(page, '光学资料')
  await button(page, '项目资料').click()
  const size = 1024 * 1024
  const offsets: number[] = []
  const committed: string[] = []
  let lose = true
  await page.route('**/api', async (r) => {
    const body = r.request().postDataJSON()
    if (body.op === 'stage' && body.input?.action === 'append') {
      const offset = body.input.offset
      offsets.push(offset)
      if (offset === size && lose) {
        if (offsets.length === 2) await r.fetch()
        return r.abort('failed')
      }
    }
    if (body.op === 'upload') for (const f of body.files) committed.push(f.name)
    await r.continue()
  })
  const files = Array.from({ length: 12 }, (_, i) =>
    doc('光路' + i + '.txt', '光学实验第' + (i + 1) + '份'),
  )
  const large = doc('结果.log', 'x'.repeat(2 * size + 17))
  const all = [...files, large, doc('备注.txt', '最后一份备注')]
  await select(page, '上传资料', all)
  await expect(button(page, '继续上传')).toBeVisible({ timeout: 30000 })
  await expect(dialog(page)).toContainText('已保存 12 / 14')
  expect(committed).toEqual(files.map((f) => f.name))
  expect(offsets).toEqual([0, size, size])
  await noClipping(page)
  await snap(page, 'library-interrupted')
  await button(page, '关闭').click()
  await button(page, '项目资料').click()
  lose = false
  await button(page, '继续上传').click()
  // “备注.txt”也出现在“正在保存”的提示里。等它成为真正的资料按钮再核对请求，
  // 否则高负载下会在最后一份仍上传时就提前断言。
  await expect(dialog(page).getByRole('button', { name: /备注\.txt/ })).toBeVisible({ timeout: 30000 })
  expect(committed).toEqual(all.map((f) => f.name))
  expect(offsets).toEqual([0, size, size, size, 2 * size])
  await expect(button(page, '继续上传')).toHaveCount(0)
  await dialog(page).getByText(large.name, { exact: true }).first().click()
  const download = page.waitForEvent('download')
  await button(page, '下载原件').click()
  const content = await (await import('node:fs/promises')).readFile(await (await download).path())
  expect(content.equals(large.buffer)).toBeTruthy()
})

test('暂停后可取消未完成的分块，遇到单个打不开的文件也能只跳过该份', async ({ page, host }) => {
  await page.setViewportSize({ width: 360, height: 720 })
  await visitWorkspace(page, host.url)
  await project(page, '文献积累')
  await button(page, '项目资料').click()
  let paused = () => {}
  const holding = new Promise<void>((resolve) => {
    paused = resolve
  })
  let resume = () => {}
  const gate = new Promise<void>((resolve) => {
    resume = resolve
  })
  let discarded = false
  await page.route('**/api', async (route) => {
    const body = route.request().postDataJSON()
    if (body.op === 'stage' && body.input.action === 'append') {
      paused()
      await gate
      return route.abort().catch(() => {})
    }
    if (body.op === 'stage' && body.input.action === 'discard') discarded = true
    if (body.op === 'upload' && body.files.some((f: { name: string }) => f.name === '打不开.txt')) {
      return route.fulfill({ status: 400, json: { error: '无法提取测试文件。' } })
    }
    await route.continue()
  })
  await select(page, '上传资料', [doc('不需要了.txt', 'x'.repeat(1024 * 1024 + 1))])
  await holding
  await button(page, '暂停上传').click()
  resume()
  await button(page, '取消剩余').click()
  await expect.poll(() => discarded).toBeTruthy()
  await expect(dialog(page)).not.toContainText('不需要了.txt')
  await select(page, '上传资料', [doc('打不开.txt', '这份跳过'), doc('保留.txt', '找到下一个')])
  await button(page, '继续上传').click()
  await button(page, '跳过这份').click()
  await expect(dialog(page)).toContainText('找到下一个')
  await expect(dialog(page)).not.toContainText('打不开.txt')
})

test('上传中切到新项目不改目标，完成后原来的资料在原来位置', async ({ page, host }) => {
  await page.setViewportSize({ width: 375, height: 760 })
  await visitWorkspace(page, host.url)
  await project(page, '原来的项目')
  await button(page, '项目资料').click()
  let resume = () => {}
  const gate = new Promise<void>((resolve) => {
    resume = resolve
  })
  await page.route('**/api', async (route) => {
    if (route.request().postDataJSON().op === 'upload') await gate
    await route.continue()
  })
  const files = Array.from({ length: 15 }, (_, i) => doc('留在原来' + i + '.txt', '原项目内容' + i))
  await select(page, '上传资料', files)
  await expect(dialog(page)).toContainText('已保存 0 / 15')
  await button(page, '关闭').click()
  await project(page, '新建的位置')
  await button(page, '项目资料').click()
  const responded = page.waitForResponse(
    (r) =>
      r.url().endsWith('/api') &&
      r.request().postDataJSON()?.op === 'upload' &&
      r.request().postDataJSON()?.files.length === 3,
  )
  resume()
  await responded
  await expect(button(page, '上传资料')).toBeVisible()
  await expect(dialog(page)).not.toContainText('留在原来')
  await button(page, '关闭').click()
  await nav(page)
  await button(page, '原来的项目').click()
  await button(page, '项目资料').click()
  await expect(dialog(page)).toContainText('留在原来14.txt')
  await expect(dialog(page)).toContainText('留在原来0.txt')
})

test('大量资料按正文搜索能翻到最早一份，改查中文短词后不保留旧结果', async ({ page, host }) => {
  await page.setViewportSize({ width: 330, height: 702 })
  await visitWorkspace(page, host.url)
  await project(page, '专题摘录')
  await button(page, '项目资料').click()
  const files = Array.from({ length: 67 }, (_, i) =>
    doc('文档-' + i + '.txt', '含水率的实验记录 ' + i + (i === 0 ? ' 鄂州' : ' 南京')),
  )
  await select(page, '上传资料', files)
  await expect(dialog(page)).toContainText('文档-66.txt', { timeout: 20000 })
  const input = page.getByLabel('搜索资料名或正文')
  await input.fill('含水率')
  await expect(dialog(page)).toContainText('文档-33.txt')
  await expect(dialog(page)).not.toContainText('文档-0.txt')
  await button(page, '查看更多资料').click()
  await expect(dialog(page)).toContainText('文档-0.txt')
  await input.fill('鄂州')
  await expect(dialog(page)).toContainText('文档-0.txt')
  await expect(dialog(page)).not.toContainText('文档-66.txt')
  await expect(button(page, '查看更多资料')).toHaveCount(0)
  await noClipping(page)
  await input.fill('南京')
  await input.fill('不存在的结果')
  await expect(dialog(page)).toContainText('没有找到匹配的资料')
  await expect(dialog(page)).not.toContainText('文档-0.txt')
})

test('刚选资料就提问时等原件存好，改写、取消和出错都不能偷偷发送', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 340, height: 730 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '边上传边提问')
  let resume = () => {}
  let gate = Promise.resolve()
  let fail = false
  await page.route('**/api', async (route) => {
    if (route.request().postDataJSON().op === 'upload') {
      await gate
      if (fail) return route.fulfill({ status: 400, json: { error: '未能保存测试原件。' } })
    }
    await route.continue()
  })
  let id = 0
  const early = async (text: string) => {
    gate = new Promise<void>((resolve) => {
      resume = resolve
    })
    await button(page, '项目资料').click()
    await select(page, id ? '上传' : '上传资料', [
      doc('第' + ++id + '份.txt', '进度代号 VR_' + id + ' 山地气候编号'),
    ])
    await expect(dialog(page)).toContainText('已保存 0 / 1')
    await button(page, '关闭').click()
    await field(page).fill(text)
    await button(page, '发送').click()
    await expect(button(page, '取消等待发送')).toBeVisible()
    await noClipping(page)
    expect(provider.calls).toHaveLength(0)
  }
  await early('项目资料里的进度代号')
  await snap(page, 'library-pending')
  await field(page).fill('改成只看序号')
  await expect(button(page, '取消等待发送')).toHaveCount(0)
  resume()
  await expect(page.locator('.upload-reference')).toHaveCount(0)
  await expect(field(page)).toHaveValue('改成只看序号')
  await early('取消这一条')
  await button(page, '取消等待发送').click()
  resume()
  await expect(page.locator('.upload-reference')).toHaveCount(0)
  await expect(field(page)).toHaveValue('取消这一条')
  await early('出错保留问题')
  fail = true
  resume()
  await expect(button(page, '项目资料未传完')).toBeVisible()
  await expect(field(page)).toHaveValue('出错保留问题')
  await button(page, '项目资料未传完').click()
  await button(page, '取消剩余').click()
  await button(page, '关闭').click()
  fail = false
  await early('请查项目资料第四份里的山地气候编号，第4份.txt')
  resume()
  await expect(page.locator('main .assistant .markup')).toHaveCount(1)
  expect(provider.calls).toHaveLength(1)
  expect(JSON.stringify(provider.calls)).toContain('VR_4')
  expect(JSON.stringify(provider.calls)).not.toContain('VR_1')
  await expect(field(page)).toHaveValue('')
})

test('从跨块的中文带符号原文查到最后一行，不将括号当正则表达式', async ({ page, host }) => {
  await page.setViewportSize({ width: 355, height: 715 })
  await visitWorkspace(page, host.url)
  await project(page, '原文查找')
  await button(page, '项目资料').click()
  const term = '标记(Δ3).*'
  const text =
    'a'.repeat(320 * 1024 - 4) + term + '第一处' + '换行\n'.repeat(165000) + term + '最后一行'
  await select(page, '上传资料', [doc('记录.mydata', text)])
  const sheet = dialog(page)
  await sheet
    .getByRole('button', { name: /记录.mydata/ })
    .first()
    .click()
  await button(page, '查找正文').click()
  const box = sheet.getByRole('searchbox')
  await box.fill('标记(δ3).*')
  await button(page, '查找').click()
  const mark = sheet.locator('.preview-text mark')
  await expect(mark).toHaveText(term)
  await expect(mark).toBeInViewport()
  await expect(sheet.locator('.preview-text')).toContainText('第一处')
  await noClipping(page)
  await button(page, '下一处匹配').click()
  await expect(sheet.locator('.preview-text')).toContainText('最后一行')
  await expect(mark).toHaveText(term)
  await expect(mark).toBeInViewport()
  await expect(button(page, '下一处匹配')).toBeDisabled()
  await snap(page, 'text-find')
  await button(page, '上一处匹配').click()
  await expect(sheet.locator('.preview-text')).toContainText('第一处')
  await button(page, '收起查找').click()
  await expect(mark).toHaveCount(0)
})

test('重启后只传剩余内容，同名同大小但内容不同时不拼接', async ({ host, page }) => {
  await page.setViewportSize({ width: 320, height: 675 })
  await visitWorkspace(page, host.url)
  await project(page, '大文件续传')
  await button(page, '项目资料').click()
  const unit = 1024 * 1024
  let stop = true
  const sent: number[] = []
  await page.route('**/api', async (r) => {
    const data = r.request().postDataJSON()
    if (data.op === 'stage' && data.input.action === 'append') {
      if (stop && data.input.offset >= unit) return r.abort('failed')
      sent.push(data.input.offset)
    }
    await r.continue()
  })
  const name = '很长的测量记录.txt'
  const sample = doc(name, 'q'.repeat(2 * unit) + 'z')
  const end = doc('小结.txt', '这份也要保存')
  await select(page, '上传资料', [sample, end])
  await expect(button(page, '继续上传')).toBeVisible()
  expect(sent).toEqual([0])
  await host.stop()
  await host.start()
  await visitWorkspace(page, host.url)
  await nav(page)
  await button(page, '大文件续传').click()
  await button(page, '项目资料').click()
  await expect(button(page, '选择原件')).toBeVisible()
  await expect(dialog(page)).toContainText('已传 49%')
  await noClipping(page)
  await snap(page, 'project-resume')
  stop = false
  await select(page, '选择原件', [doc(name, 'q'.repeat(2 * unit) + 'y')])
  await expect(dialog(page)).toContainText('这份文件的内容与上次不同')
  expect(sent).toEqual([0])
  await select(page, '选择原件', [end, sample])
  await expect(dialog(page)).toContainText('这份也要保存', { timeout: 18000 })
  expect(sent).toEqual([0, unit, unit * 2])
  await expect(button(page, '选择原件')).toHaveCount(0)
  await dialog(page).getByText(name, { exact: true }).first().click()
  const downloading = page.waitForEvent('download')
  await button(page, '下载原件').click()
  const bytes = await (await import('node:fs/promises')).readFile(await (await downloading).path())
  expect(bytes.equals(sample.buffer)).toBeTruthy()
})

test('文件传完后重启不用再选，保存回执丢失也只会存一份', async ({ page, host }) => {
  await page.setViewportSize({ width: 345, height: 688 })
  await visitWorkspace(page, host.url)
  await project(page, '只差保存')
  await button(page, '项目资料').click()
  let commits = 0,
    appends = 0
  await page.route('**/api', async (r) => {
    const data = r.request().postDataJSON()
    if (data.op === 'stage' && data.input.action === 'append') appends++
    if (data.op === 'upload') {
      commits++
      if (commits === 1) return r.abort()
      if (commits === 2) {
        await r.fetch()
        return r.abort()
      }
    }
    await r.continue()
  })
  const name = '最后的记录.txt'
  await select(page, '上传资料', [doc(name, 'a'.repeat(1024 * 1024 + 21))])
  await expect(button(page, '继续上传')).toBeVisible()
  await host.stop()
  await host.start()
  await visitWorkspace(page, host.url)
  await nav(page)
  await button(page, '只差保存').click()
  await button(page, '项目资料').click()
  await button(page, '继续保存').click()
  await expect(dialog(page).getByText(name, { exact: true })).toHaveCount(1)
  await expect(button(page, '继续保存')).toHaveCount(0)
  expect(appends).toBe(2)
  expect(commits).toBe(2)
})
