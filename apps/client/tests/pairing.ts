import { expect, button } from './support'
import type { Page } from '@playwright/test'
export async function openInvite(owner: Page) {
  await button(owner, '设置').click()
  await button(owner, '我的设备').click()
  await button(owner, '添加设备').click()
  await owner.getByLabel('这台电脑的名称').fill('家里的电脑')
  await owner.getByLabel('使用的网络').selectOption('127.0.0.1')
  await button(owner, '开启连接并生成邀请').click()
  await expect(owner.locator('.qr svg')).toBeVisible()
}
export async function scan(owner: Page, mobile: Page) {
  await button(mobile, '连接电脑或服务器').click()
  await mobile.getByLabel('本机名称').fill('路上的手机')
  const buffer = await owner.locator('.qr').screenshot()
  const chooser = mobile.waitForEvent('filechooser')
  await button(mobile, '从图片识别').click()
  await (await chooser).setFiles({ name: '配对码.png', mimeType: 'image/png', buffer })
  await expect(mobile.getByLabel('核对数字')).toBeVisible()
  await expect(mobile.getByLabel('核对数字')).toHaveAttribute('aria-label', /^核对数字( [0-9]){6}$/)
  await expect(owner.getByLabel('核对数字')).toHaveAttribute(
    'aria-label',
    (await mobile.getByLabel('核对数字').getAttribute('aria-label')) as string,
  )
  await expect(owner.getByLabel('核对数字')).toHaveText(
    (await mobile.getByLabel('核对数字').textContent())!,
  )
}
