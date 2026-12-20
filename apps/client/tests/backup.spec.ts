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
import type { Page } from '@playwright/test'
import { readFile } from 'node:fs/promises'

const phrase = '这是一份换机演练 🌿 123'
async function settings(p: Page) {
  await nav(p)
  await button(p, '设置').click()
  await button(p, '本机与版本').click()
}
async function save(p: Page) {
  await settings(p)
  await button(p, '导出备份').click()
  await p.getByLabel('备份密码', { exact: true }).fill(phrase)
  const second = p.getByLabel('再次输入密码')
  await second.fill('不同的密码')
  await button(p, '保存加密备份').click()
  await expect(dialog(p)).toContainText('两次输入')
  await second.fill(phrase)
  await noClipping(p)
  await snap(p, 'backup-password')
  const offer = p.waitForEvent('download')
  await button(p, '保存加密备份').click()
  const item = await offer
  const name = item.suggestedFilename()
  expect(name).toMatch(/^个人助手-\d{8}-\d{6}\.pabackup$/)
  const buffer = await readFile(await item.path())
  expect(buffer.subarray(0, 4).toString()).toBe('PABK')
  expect(buffer.includes(Buffer.from('读书会'))).toBeFalsy()
  expect(buffer.includes(Buffer.from(phrase))).toBeFalsy()
  return { name, buffer, mimeType: 'application/octet-stream' }
}
async function open(p: Page, file: Awaited<ReturnType<typeof save>>) {
  await settings(p)
  await button(p, '从备份恢复').click()
  const picker = p.waitForEvent('filechooser')
  await button(p, '选择备份文件').click()
  await (await picker).setFiles(file)
}
async function inspect(p: Page, password = phrase) {
  await p.getByLabel('备份密码', { exact: true }).fill(password)
  await button(p, '查看备份内容').click()
}
test('未绑定安卓恢复备份后只回接入页，可以再导出，不打开资料侧栏', async ({ page, host, peer }) => {
  await visitWorkspace(page, host.url)
  await project(page, '仅有备份的项目')
  const file = await save(page)
  await page.setViewportSize({ width: 360, height: 740 })
  await page.route('**/api', async (r) => {
    if (r.request().postDataJSON().op !== 'overview') return r.continue()
    const response = await r.fetch()
    const view = await response.json()
    await r.fulfill({
      response,
      json: { ...view, platform: 'android', has_local_data: !!view.spaces.length, spaces: [] },
    })
  })
  await page.goto(peer.url)
  await button(page, '本机与版本').click()
  await button(page, '从备份恢复').click()
  const picker = page.waitForEvent('filechooser')
  await button(page, '选择备份文件').click()
  await (await picker).setFiles(file)
  await inspect(page)
  await expect(dialog(page)).toContainText('不会自动上传')
  await button(page, '恢复到本机').click()
  await expect(dialog(page)).toContainText('对话和资料已恢复')
  await expect(button(page, '查看项目和对话')).toHaveCount(0)
  await button(page, '返回接入页').click()
  await expect(button(page, '连接电脑或服务器')).toBeVisible()
  await expect(page.locator('.drawer, .rail')).toHaveCount(0)
  await expect(field(page)).toHaveCount(0)
  await page.reload()
  await button(page, '本机与版本').click()
  await expect(button(page, '导出备份')).toBeEnabled()
  await expect(button(page, '从备份恢复')).toBeDisabled()
})

test('用旧电脑导出笔记和对话，在另一台小屏电脑核对再恢复。没有导入密钥、草稿或自动重发', async ({
  page,
  host,
  peer,
  provider,
}) => {
  await page.setViewportSize({ width: 1220, height: 820 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '读书会')
  await field(page).fill('是不是七点开始')
  await button(page, '发送').click()
  await expect(page.locator('main .assistant .markup')).toContainText('七点')
  await button(page, '回答选项').click()
  await button(page, '存为项目笔记').click()
  await dialog(page).getByLabel('名称', { exact: true }).fill('周三安排')
  await dialog(page).getByRole('textbox', { name: '内容', exact: true }).fill('先去东门。')
  await button(page, '存入项目').click()
  // The editor closes only after the note has been persisted. Do not race its
  // asynchronous close with navigation to the project files panel.
  await expect(dialog(page)).toHaveCount(0)
  await button(page, '项目资料').click()
  await dialog(page).getByText('周三安排.md', { exact: true }).first().click()
  await button(page, '修改笔记').click()
  await dialog(page).getByRole('textbox', { name: '内容', exact: true }).fill('后来改到西门。')
  await button(page, '保存新版').click()
  await expect(dialog(page)).toContainText('后来改到西门')
  await button(page, '关闭').click()
  await field(page).fill('只属于原设备的草稿')
  const file = await save(page)
  await page.setViewportSize({ width: 390, height: 796 })
  await visitWorkspace(page, peer.url)
  await field(page).fill('新手机还没问的问题')
  await open(page, file)
  await inspect(page, '这次试一下输错密码的效果')
  await expect(dialog(page)).toContainText('密码不正确')
  await inspect(page)
  await expect(dialog(page)).toContainText('核对备份内容')
  await expect(dialog(page).getByText('文件版本').locator('..')).toContainText('2')
  await expect(dialog(page).locator('input[type=password]')).toHaveCount(0)
  await noClipping(page)
  await snap(page, 'backup-review')
  await page.keyboard.press('Escape')
  await button(page, '关闭').click()
  await expect(field(page)).toHaveValue('新手机还没问的问题')
  await open(page, file)
  await inspect(page)
  await button(page, '恢复到本机').click()
  await button(page, '查看项目和对话').click()
  await button(page, '读书会').click()
  await expect(field(page)).toHaveValue('')
  await expect(page.locator('main .assistant .markup')).toContainText('七点')
  await expect(button(page, '选择本条消息的模型和联网')).toContainText('选择模型')
  await button(page, '项目资料').click()
  await dialog(page).getByText('周三安排.md', { exact: true }).first().click()
  await expect(dialog(page)).toContainText('后来改到西门')
  await button(page, '来源与历史版本').click()
  await dialog(page)
    .getByRole('button', { name: /第 1 版/ })
    .click()
  await expect(dialog(page)).toContainText('先去东门')
  await peer.stop()
  await peer.start()
  await visitWorkspace(page, peer.url)
  await expect(field(page)).toHaveValue('新手机还没问的问题')
  await settings(page)
  await expect(button(page, '从备份恢复')).toBeDisabled()
  await expect(button(page, '导出备份')).toBeVisible()
  expect(provider.calls.length).toBe(1)
})
test('小屏选错文件可以更换，两端同时新增内容不会被恢复覆盖', async ({
  page,
  context,
  host,
  peer,
}) => {
  await page.setViewportSize({ width: 320, height: 645 })
  await visitWorkspace(page, host.url)
  await project(page, '读书会')
  const file = await save(page)
  await visitWorkspace(page, peer.url)
  await open(page, { ...file, name: '备份.pabackup', buffer: Buffer.from('wrong content') })
  await inspect(page)
  await expect(dialog(page)).toContainText('无法识别')
  const pick = page.waitForEvent('filechooser')
  await button(page, '换一个文件').click()
  await (
    await pick
  ).setFiles({ ...file, name: '给手机导入的很长很长的文件名字'.repeat(4) + '.pabackup' })
  await inspect(page)
  await expect(dialog(page)).toContainText('核对备份内容')
  await noClipping(page)
  const other = await context.newPage()
  await visitWorkspace(other, peer.url)
  await project(other, '另一窗口刚建的项目')
  await button(page, '恢复到本机').click()
  await expect(dialog(page)).toContainText('本机已有项目')
  await button(page, '关闭').click()
  await nav(page)
  await expect(button(page, '另一窗口刚建的项目')).toBeVisible()
  await expect(button(page, '读书会')).toHaveCount(0)
})

test('在桌面恢复后回到原侧栏，空项目也能接着添加资料', async ({ page, host, peer }) => {
  await page.setViewportSize({ width: 1200, height: 824 })
  await visitWorkspace(page, host.url)
  await project(page, '下一次出行')
  const file = await save(page)
  await visitWorkspace(page, peer.url)
  await open(page, file)
  await inspect(page)
  await expect(dialog(page)).toContainText('项目')
  await button(page, '恢复到本机').click()
  await button(page, '查看项目和对话').click()
  await expect(dialog(page)).toHaveCount(0)
  await expect(button(page, '下一次出行')).toHaveCount(1)
  await button(page, '下一次出行').click()
  await button(page, '项目资料').click()
  await expect(button(page, '上传资料')).toBeEnabled()
})
