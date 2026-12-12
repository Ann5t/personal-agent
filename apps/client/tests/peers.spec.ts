import {
  test,
  expect,
  button,
  field,
  dialog,
  project,
  nav,
  noClipping,
  setup,
  snap,
} from './support'
import type { Page } from '@playwright/test'

async function openInvite(owner: Page) {
  await button(owner, '设置').click()
  await button(owner, '我的设备').click()
  await button(owner, '添加设备').click()
  await owner.getByLabel('这台电脑的名称').fill('家里的电脑')
  await owner.getByLabel('使用的网络').selectOption('127.0.0.1')
  await button(owner, '开启连接并生成邀请').click()
  await expect(owner.locator('.qr svg')).toBeVisible()
}
async function scan(owner: Page, mobile: Page) {
  await button(mobile, '连接我的电脑').click()
  await mobile.getByLabel('本机名称').fill('路上的手机')
  const buffer = await owner.locator('.qr').screenshot()
  const chooser = mobile.waitForEvent('filechooser')
  await button(mobile, '从图片识别').click()
  await (await chooser).setFiles({ name: '配对码.png', mimeType: 'image/png', buffer })
  await expect(mobile.getByLabel('核对数字')).toBeVisible()
  await expect(owner.getByLabel('核对数字')).toHaveText(
    (await mobile.getByLabel('核对数字').textContent())!,
  )
}
test('外出后用手机继续电脑上的项目，自动同步对话，保留各自的草稿，电脑可以移除手机', async ({
  page,
  host,
  peer,
  provider,
  browser,
}) => {
  test.setTimeout(48_000)
  const owner = page
  const phone = await browser.newPage({ viewport: { width: 360, height: 760 }, locale: 'zh-CN' })
  try {
    await owner.goto(host.url)
    await phone.goto(peer.url)
    await setup(owner, provider.url)
    await project(owner, '共同学习')
    await field(owner).fill('电脑上保留的推导')
    await openInvite(owner)
    await scan(owner, phone)
    await snap(owner, 'confirm-device')
    await snap(phone, 'waiting-device')
    await noClipping(phone)
    await button(owner, '数字一致，允许').click()
    await expect(dialog(phone)).toHaveCount(0, { timeout: 9000 })
    await nav(phone)
    await phone.getByRole('button', { name: '共同学习' }).click()
    await expect(field(phone)).toHaveValue('')
    await button(owner, '关闭').click()
    await field(phone).fill('晚上七点有活动吗')
    await button(phone, '发送').click()
    await expect(owner.locator('main .assistant .markup')).toContainText('七点')
    await expect(phone.locator('main .assistant .markup')).toContainText('七点')
    expect(provider.calls).toHaveLength(1)
    await expect(field(owner)).toHaveValue('电脑上保留的推导')
    await field(phone).fill('手头的资料还没发')
    await phone.waitForTimeout(400)
    await peer.stop()
    await peer.start()
    await phone.goto(peer.url)
    await nav(phone)
    await phone.getByRole('button', { name: '共同学习' }).click()
    await expect(field(phone)).toHaveValue('手头的资料还没发')
    await host.stop()
    await expect(phone.getByRole('status').filter({ hasText: /连不上/ })).toBeVisible({
      timeout: 14000,
    })
    await host.start()
    await owner.goto(host.url)
    await expect(phone.locator('.offline')).toHaveCount(0, { timeout: 10500 })
    await expect(field(phone)).toHaveValue('手头的资料还没发')
    await button(owner, '设置').click()
    await button(owner, '我的设备').click()
    await dialog(owner)
      .getByRole('button', { name: /路上的手机/ })
      .click()
    await button(owner, '移除设备').click()
    await button(owner, '确认移除').click()
    await expect(phone.getByText(/已被移除/)).toBeVisible({ timeout: 14000 })
    await button(phone, '返回本机').click()
    await expect(button(phone, '连接我的电脑')).toBeVisible()
    await nav(phone)
    await expect(phone.getByText('共同学习')).toHaveCount(0)
  } finally {
    await phone.close()
  }
})

test('电脑拒绝申请，320 像素手机可退出，未发送的数据不会跟过去', async ({
  page,
  host,
  peer,
  browser,
}) => {
  test.setTimeout(32000)
  const phone = await browser.newPage({ viewport: { width: 320, height: 645 }, locale: 'zh-CN' })
  try {
    await page.goto(host.url)
    await project(page, '仅在书房')
    await phone.goto(peer.url)
    await field(phone).fill('请保留在本机')
    await openInvite(page)
    await scan(page, phone)
    await noClipping(phone)
    await button(page, '拒绝').click()
    await expect(dialog(phone)).toContainText('未允许', { timeout: 8500 })
    await button(phone, '关闭').click()
    await expect(field(phone)).toHaveValue('请保留在本机')
    await nav(phone)
    await expect(phone.getByText('仅在书房')).toHaveCount(0)
    await expect(dialog(page)).not.toContainText('路上的手机')
  } finally {
    await phone.close()
  }
})
