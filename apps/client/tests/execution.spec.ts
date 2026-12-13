import { visitWorkspace } from './support'
import { test, expect, button, field, dialog, setup, nav, snap, noClipping } from './support'
import type { Page } from '@playwright/test'

async function executor(page: Page) {
  await nav(page)
  await button(page, '设置').click()
  await button(page, '我的设备').click()
  await page.getByRole('button', { name: /在本机运行 Python/ }).click()
  await expect(dialog(page)).toContainText('每次都要')
  await button(page, '检查并开启').click()
  await expect(button(page, '关闭本机执行')).toBeVisible({ timeout: 12000 })
  await button(page, '关闭').click()
}

test('没有开放设备时，代码块仍可阅读，能找到应该从哪里设置', async ({ page, host, provider }) => {
  await page.setViewportSize({ width: 360, height: 720 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await field(page).fill('只要代码')
  await button(page, '发送').click()
  await button(page, '在设备上运行').click()
  await expect(dialog(page)).toContainText('没有可用的电脑')
  await expect(button(page, '仅允许这次')).toHaveCount(0)
  await page.keyboard.press('Escape')
  await expect(page.locator('article pre')).toContainText('print(6 * 7)')
  expect(provider.calls[0].tools).toBeUndefined()
  await noClipping(page)
})

test.describe('@executor 已通过隔离检查的桌面安装', () => {
  test.skip(!process.env.PA_TEST_SANDBOX, '需要支持隔离运行的完整版')
  test('手机退出授权界面保留草稿。拒绝后可以发起新请求并看到真实输出', async ({
    page,
    host,
    provider,
  }) => {
    test.setTimeout(55000)
    await visitWorkspace(page, host.url)
    await setup(page, provider.url)
    await executor(page)
    await page.setViewportSize({ width: 390, height: 800 })
    await field(page).fill('请算平均流量')
    await button(page, '发送').click()
    const open = page.getByRole('button', { name: /等你确认/ })
    await expect(open).toBeVisible()
    await field(page).fill('下一件事')
    await open.click()
    await expect(dialog(page)).toContainText('print(mean(')
    await snap(page, 'phone-once')
    await noClipping(page)
    await page.keyboard.press('Escape')
    await expect(open).toBeVisible()
    await expect(field(page)).toHaveValue('下一件事')
    await button(page, '设备进度').click()
    await button(page, '跳过').click()
    await expect(page.locator('main .result-entry')).toContainText('已跳过')
    await field(page).fill('再算平均流量')
    await button(page, '发送').click()
    await open.click()
    await page.setViewportSize({ width: 320, height: 635 })
    await noClipping(page)
    await button(page, '仅允许这次').click()
    await expect(page.locator('.result-entry').last()).toContainText('已读取 4 天', {
      timeout: 12000,
    })
    await expect(page.locator('.result-entry').last()).toContainText('已完成', { timeout: 12000 })
    await expect(page.locator('.result-entry').last()).toContainText('77')
    await snap(page, 'narrow-run')
    await noClipping(page)
    await button(page, '设备进度').click()
    await expect(dialog(page).locator('.result-entry')).toHaveCount(2)
    expect(provider.calls).toHaveLength(2)
  })
  test('电脑从普通的 Python 代码块发起一次计算，返回原回答，重开后仍有结果', async ({
    page,
    host,
    provider,
  }) => {
    test.setTimeout(42000)
    await visitWorkspace(page, host.url)
    await setup(page, provider.url)
    await executor(page)
    await field(page).fill('只要代码')
    await button(page, '发送').click()
    await button(page, '在设备上运行').click()
    await dialog(page)
      .getByRole('button', { name: /Python 3/ })
      .click()
    await expect(dialog(page)).toContainText('隔离环境')
    await snap(page, 'manual-run')
    await button(page, '仅允许这次').click()
    await expect(page.locator('main .result-entry')).toContainText('42', { timeout: 12000 })
    await page.reload()
    await nav(page)
    await page
      .getByRole('button', { name: /只要代码/ })
      .first()
      .click()
    await expect(page.locator('main .result-entry')).toContainText('42')
    await button(page, '设备进度').click()
    await expect(dialog(page)).toContainText('已完成')
    await dialog(page).getByText('查看代码和时间').click()
    await expect(dialog(page)).toContainText('print(6 * 7)')
    await noClipping(page)
  })
})
