import {
  test,
  expect,
  button,
  dialog,
  field,
  project,
  nav,
  noClipping,
  snap,
  visitWorkspace,
} from './support'
import type { Page } from '@playwright/test'

const name = '预约清单.txt'
async function upload(page: Page) {
  const picker = page.waitForEvent('filechooser')
  await button(page, '上传资料').click()
  await (
    await picker
  ).setFiles({ name, mimeType: 'text/plain', buffer: Buffer.from('次日上午预约三人') })
  await expect(dialog(page)).toContainText('预约三人')
}
const file = (page: Page) => dialog(page).getByText(name, { exact: true }).first()
const removed = (page: Page) => dialog(page).getByRole('button', { name: /最近删除/ })

test('手机选择资料，先取消再删除，重开后可找回，单独确认才能永久删除', async ({ page, host }) => {
  await page.setViewportSize({ width: 320, height: 640 })
  await visitWorkspace(page, host.url)
  await project(page, '出行')
  await field(page).fill('这段草稿要保留')
  await button(page, '项目资料').click()
  await upload(page)
  await file(page).click()
  await button(page, '删除资料').click()
  await expect(button(page, '确认删除')).toBeInViewport()
  await page.keyboard.press('Escape')
  await expect(button(page, '下载原件')).toBeVisible()
  await button(page, '删除资料').click()
  await button(page, '确认删除').click()
  await expect(removed(page)).toBeVisible()
  await expect(dialog(page)).not.toContainText(name)
  await host.stop()
  await host.start()
  await visitWorkspace(page, host.url)
  await nav(page)
  await button(page, '出行').click()
  await expect(field(page)).toHaveValue('这段草稿要保留')
  await button(page, '项目资料').click()
  await removed(page).click()
  await noClipping(page)
  await snap(page, 'phone-recycle')
  await button(page, '恢复').click()
  await expect(dialog(page)).toContainText('最近删除为空')
  await button(page, '返回').click()
  await file(page).click()
  await expect(dialog(page)).toContainText('预约三人')
  await button(page, '删除资料').click()
  await button(page, '确认删除').click()
  await removed(page).click()
  await button(page, '彻底删除 ' + name).click()
  await button(page, '取消').click()
  await button(page, '彻底删除 ' + name).click()
  await button(page, '永久删除').click()
  await expect(dialog(page)).toContainText('最近删除为空')
  await page.keyboard.press('Escape')
  await expect(removed(page)).toHaveCount(0)
  await expect(button(page, '上传资料')).toBeVisible()
})
