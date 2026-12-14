import {
  button,
  dialog,
  expect,
  field,
  noClipping,
  project,
  setup,
  snap,
  test,
  visitWorkspace,
} from './support'

test('手机核对修改、保留副本、确认生成新版本，直接在回答中打开交付文件', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 362, height: 760 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '样品')
  const choose = page.waitForEvent('filechooser')
  await button(page, '添加附件').click()
  await (
    await choose
  ).setFiles({
    name: '说明.txt',
    buffer: Buffer.from('色卡\n红色\n深灰色'),
    mimeType: 'text/plain',
  })
  await field(page).fill('把记录中的红改成蓝')
  await button(page, '发送').click()
  await button(page, '核对修改').click({ timeout: 10000 })
  await expect(dialog(page).locator('.revision-diff .old')).toContainText('红色')
  await expect(dialog(page).locator('.revision-diff .new')).toContainText('蓝色')
  await noClipping(page)
  await snap(page, 'changes')
  await button(page, '保留副本').click()
  await button(page, '核对修改').click()
  await button(page, '采用修改').click()
  await expect(button(page, '已采用 · 第 2 版')).toBeVisible()
  await field(page).fill('制作测点说明文件')
  await button(page, '发送').click()
  await button(page, '测点.md').click({ timeout: 9500 })
  await expect(dialog(page)).toContainText('真实结果 415')
  await button(page, '关闭').click()
  expect(provider.calls.length).toBe(4)
})

test('另一台设备修改了原件，手机可重新查看真实变化再选择整份副本', async ({
  page,
  host,
  provider,
  request,
}) => {
  await page.setViewportSize({ width: 320, height: 640 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '颜色')
  const choose = page.waitForEvent('filechooser')
  await button(page, '添加附件').click()
  await (
    await choose
  ).setFiles({ name: '说明.txt', buffer: Buffer.from('红色'), mimeType: 'text/plain' })
  await field(page).fill('把记录中的红改成蓝')
  await button(page, '发送').click()
  await button(page, '核对修改').click({ timeout: 11000 })
  const [origin, token] = host.url.split('#')
  const api = async (data: object) => {
    const res = await request.post(origin + 'api', {
      headers: { Authorization: 'Bearer ' + token },
      data,
    })
    if (!res.ok()) throw Error(await res.text())
    return res.json()
  }
  const doc = (await api({ op: 'files' })).find((f: { name: string }) => f.name === '说明.txt')
  await api({
    op: 'revise',
    id: doc.id,
    base: 1,
    file: {
      name: doc.name,
      mime: doc.mime,
      shared: false,
      data: Buffer.from('青色').toString('base64'),
    },
  })
  await button(page, '与第 2 版比较').click({ timeout: 11000 })
  await expect(dialog(page).locator('.revision-diff .old')).toContainText('青色')
  await expect(dialog(page).locator('.revision-diff .new')).toContainText('蓝色')
  await noClipping(page)
  await snap(page, 'review-second')
  await button(page, '采用整份副本').click()
  await expect(dialog(page)).toContainText('已采用为第 3 版')
  expect((await api({ op: 'content', id: doc.id })).text).toBe('蓝色')
  expect((await api({ op: 'content', id: doc.id, version: 2 })).text).toBe('青色')
})
