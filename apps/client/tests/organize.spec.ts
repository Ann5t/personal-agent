import {
  test,
  expect,
  button,
  dialog,
  field,
  visitWorkspace,
  setup,
  project,
  snap,
  noClipping,
} from './support'
import type { Space, Overview } from '../src/schema'

test('电脑可直接拖拽进项目，右键管理其他对话不覆盖当前草稿', async ({ page, host }) => {
  const [origin, token] = host.url.split('#')
  const api = async (data: object) => {
    const r = await page.request.post(origin + 'api', {
      headers: { Authorization: 'Bearer ' + token },
      data,
    })
    expect(r.ok()).toBeTruthy()
    return r.json()
  }
  const a: Space = await api({ op: 'create', kind: 'project', title: '大学课程' })
  const c: Space = await api({ op: 'create', kind: 'chat', title: '试题订正' })
  await visitWorkspace(page, host.url)
  const list = page.locator('nav:visible .nav-list')
  const row = (name: string) => list.getByRole('button', { name, exact: true })
  await field(page).fill('草稿不应消失')
  await row(c.title).dragTo(row(a.title))
  const find = async () =>
    ((await api({ op: 'overview' })) as Overview).spaces.find((s) => s.id === c.id)
  await expect.poll(async () => (await find())?.parent).toBe(a.id)
  await row(c.title).click({ button: 'right' })
  await button(page, '置顶').click()
  await expect.poll(async () => (await find())?.pinned).toBe(true)
  await list
    .getByRole('button', { name: /试题订正/ })
    .dragTo(list.getByText('独立对话', { exact: true }))
  await expect.poll(async () => (await find())?.parent).toBeNull()
  await expect(field(page)).toHaveValue('草稿不应消失')
})

test('项目要求只作用于本项目，删除后可恢复、彻底删除不牵连独立对话，代码能单独复制', async ({
  page,
  host,
  provider,
  context,
}) => {
  await visitWorkspace(page, host.url)
  await context.grantPermissions(['clipboard-read', 'clipboard-write'])
  await setup(page, provider.url)
  await project(page, '模型课')
  await page.locator('main .title').click()
  await button(page, '项目设置').click()
  await button(page, '项目要求').click()
  await dialog(page).locator('textarea').fill('保留三位小数 YK1284')
  await button(page, '保存').click()
  await field(page).fill('只要代码')
  await button(page, '发送').click()
  await button(page, '复制代码').click()
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe('print(6 * 7)')
  expect(JSON.stringify(provider.calls[0])).toContain('YK1284')
  await page.locator('main .title').click()
  await noClipping(page)
  await snap(page, 'space-menu')
  await button(page, '删除项目').click()
  await button(page, '移到最近删除').click()
  await expect(page.locator('nav:visible .nav-list')).not.toContainText('模型课')
  await field(page).fill('另一个问题')
  await button(page, '发送').click()
  await expect(page.locator('main .assistant .markup')).toHaveCount(1)
  expect(JSON.stringify(provider.calls[1])).not.toContain('YK1284')
  async function bin() {
    await button(page, '已归档').click()
    await dialog(page)
      .getByRole('button', { name: /最近删除/ })
      .click()
  }
  await bin()
  await button(page, '恢复 模型课').click()
  await button(page, '关闭').click()
  await button(page, '模型课').click()
  await expect(button(page, '复制代码')).toBeVisible()
  await page.locator('main .title').click()
  await button(page, '删除项目').click()
  await button(page, '移到最近删除').click()
  // The delete click starts an async edit+refresh and a later effect clears the old selection.
  // A real user sees the project leave the nav first; opening the archive before that effect
  // races with the effect's close() and loses the dialog. Wait for visible deletion completion.
  await expect(page.locator('nav:visible .nav-list')).not.toContainText('模型课')
  await bin()
  await button(page, '彻底删除 模型课').click()
  await button(page, '确认彻底删除').click()
  await expect(dialog(page)).toContainText('没有已删除')
  await button(page, '关闭').click()
  await expect(button(page, '另一个问题')).toBeVisible()
})

test('导出当前对话时可选可读文本或带原件的压缩包，保留输入框草稿', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 360, height: 720 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '演示与核对')
  const chooser = page.waitForEvent('filechooser')
  await button(page, '添加附件').click()
  await (
    await chooser
  ).setFiles({
    name: '签收单.xyz',
    mimeType: 'application/octet-stream',
    buffer: Buffer.from('a-PNm341'),
  })
  await field(page).fill('请提取签收时间')
  await button(page, '发送').click()
  await expect(page.locator('main .assistant .markup')).toHaveCount(1)
  await field(page).fill('未发送的备忘')
  await page.locator('main .title').click()
  for (const fmt of ['md', 'zip']) {
    await button(page, '存储与导出').click()
    await noClipping(page)
    const saved = page.waitForEvent('download')
    await dialog(page)
      .getByRole('button', { name: fmt === 'md' ? /对话记录/ : /对话和文件/ })
      .click()
    const doc = await saved
    expect(doc.suggestedFilename()).toBe('演示与核对.' + fmt)
    const data = await (await import('node:fs/promises')).readFile(await doc.path())
    expect(data.toString('utf8')).toContain('请提取签收时间')
    expect(data.toString('utf8')).not.toContain('未发送的备忘')
    expect(data.includes(Buffer.from('a-PNm341'))).toEqual(fmt === 'zip')
    await expect(button(page, '存储与导出')).toBeVisible()
  }
  await button(page, '关闭').click()
  await expect(field(page)).toHaveValue('未发送的备忘')
  await button(page, '项目资料').click()
  const picker = page.waitForEvent('filechooser')
  await button(page, '上传资料').click()
  await (
    await picker
  ).setFiles({ name: '试验.txt', mimeType: 'text/plain', buffer: Buffer.from('CURRENT-ONLY') })
  await button(page, '资料位置与导出').click()
  await button(page, '查看存储位置').click()
  await expect(dialog(page).locator('.path')).not.toBeEmpty()
  await noClipping(page)
  await snap(page, 'project-storage')
  const save = page.waitForEvent('download')
  await dialog(page)
    .getByRole('button', { name: /只下载项目资料/ })
    .click()
  const archive = await save
  expect(archive.suggestedFilename()).toBe('演示与核对-资料.zip')
  const bytes = await (await import('node:fs/promises')).readFile(await archive.path())
  expect(bytes.toString('utf8')).toContain('CURRENT-ONLY')
  for (const hidden of ['a-PNm341', '请提取签收时间', '未发送的备忘', '对话.md'])
    expect(bytes.toString('utf8')).not.toContain(hidden)
  await expect(button(page, '资料位置与导出')).toBeVisible()
  await button(page, '关闭').click()
  await expect(field(page)).toHaveValue('未发送的备忘')
})
