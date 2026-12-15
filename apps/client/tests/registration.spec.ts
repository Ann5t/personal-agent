import { project, visitWorkspace } from './support'
import { test, expect, nav, button, field, setup, dialog, noClipping, snap } from './support'
import { openInvite } from './pairing'
import type { Page, APIRequestContext } from '@playwright/test'

async function local(request: APIRequestContext, url: string, data: Record<string, unknown>) {
  const [base, token] = url.split('#')
  const answer = await request.post(base + 'api/devices', {
    data,
    headers: { Authorization: 'Bearer ' + token },
  })
  expect(answer.ok()).toBeTruthy()
  return answer.json()
}
async function paste(page: Page, code: string, name: string) {
  await button(page, '连接电脑或服务器').click()
  await page.getByLabel('本机名称').fill(name)
  await page.getByLabel('连接码', { exact: true }).fill(code)
  await expect(dialog(page)).toContainText(code.split('|')[1])
  await button(page, '连接').click()
  await expect(dialog(page)).toHaveCount(0, { timeout: 10_000 })
  await expect(field(page)).toBeEditable()
}
test('无桌面主设备给首台手机发码。手机配置服务后给另一台电脑发码并单独移除它', async ({
  page,
  host,
  peer,
  additional,
  request,
  provider,
  browser,
}) => {
  test.setTimeout(60000)
  await local(request, host.url, { op: 'host', name: '我的服务器', ip: '127.0.0.1' })
  const { code } = await local(request, host.url, { op: 'issue_code' })
  await page.setViewportSize({ width: 390, height: 810 })
  await page.goto(peer.url)
  await paste(page, code, '随身手机')
  await expect(page.getByText(/可以为它接入模型/)).toBeVisible()
  await expect(button(page, '连接电脑或服务器')).toHaveCount(0)
  await noClipping(page)
  await setup(page, provider.url)
  await nav(page)
  await button(page, '设置').click()
  await dialog(page).getByRole('button', { name: '搜索', exact: true }).click()
  await button(page, '接入搜索来源').click()
  await expect(dialog(page)).toContainText('我的服务器')
  await page.getByRole('combobox', { name: '搜索服务' }).selectOption('searxng')
  await page.getByLabel('显示名称').fill('资料检索')
  await page.getByLabel('服务地址').fill(provider.url + '/engineA')
  await button(page, '保存').click()
  await expect(dialog(page)).toContainText('资料检索')
  await button(page, '我的设备').click()
  await expect(dialog(page).locator('.device-item').filter({ hasText: '随身手机' })).toContainText(
    '本机',
  )
  await expect(
    dialog(page).locator('.device-item').filter({ hasText: '我的服务器' }),
  ).toContainText('主设备')
  // Device management is closed by default; the host owner explicitly permits the paired phone first.
  await local(request, host.url, {
    op: 'set_client_access',
    permission: 'devices',
    enabled: true,
  })
  await button(page, '添加设备').click()
  const created = page.waitForResponse(
    (r) => r.url().endsWith('/api') && r.request().postDataJSON()?.action === 'issue',
  )
  await button(page, '生成连接码').click()
  const another = (await (await created).json()).code
  await expect(button(page, '复制连接码')).toBeVisible()
  await noClipping(page)
  const desktop = await browser.newPage()
  try {
    await desktop.goto(additional.url)
    await paste(desktop, another, '家里的电脑')
    await button(desktop, '选择本条消息的模型和联网').click()
    await button(desktop, '多源搜索').click()
    await expect(desktop.getByRole('checkbox', { name: '资料检索' })).toBeChecked()
    await button(desktop, '关闭选择').click()
    await button(desktop, '设置').click()
    await expect(button(desktop, '接入模型')).toBeVisible()
    await dialog(desktop).getByRole('button', { name: '搜索', exact: true }).click()
    await button(desktop, '接入搜索来源').click()
    await desktop.getByRole('combobox', { name: '搜索服务' }).selectOption('searxng')
    await desktop.getByLabel('显示名称').fill('电脑添加的来源')
    await desktop.getByLabel('服务地址').fill(provider.url + '/engineB')
    await button(desktop, '保存').click()
    await expect(dialog(desktop)).toContainText('电脑添加的来源')
    await button(desktop, '关闭').click()
    await field(desktop).fill('请核对开放时间')
    await button(desktop, '发送').click()
    await expect(dialog(desktop)).toHaveCount(0)
    await expect(desktop.locator('main .assistant .markup')).toContainText('七点')
    await expect(button(page, '返回')).toBeVisible({ timeout: 6000 })
    await button(page, '返回').click()
    await expect(dialog(page)).toContainText('家里的电脑')
    await expect(
      dialog(page).locator('.device-item').filter({ hasText: '家里的电脑' }),
    ).toContainText(/客户端.*在线/)
    await snap(page, 'devices-mobile')
    await local(request, host.url, {
      op: 'set_client_access',
      permission: 'devices',
      enabled: false,
    })
    await expect(dialog(page)).toContainText('在主设备上开启“管理设备”')
    await expect(dialog(page)).toContainText('家里的电脑')
    await expect(button(page, '添加设备')).toHaveCount(0)
    await page.locator('.device-item').filter({ hasText: '家里的电脑' }).click()
    await expect(button(page, '移除设备')).toHaveCount(0)
    await button(page, '返回').click()
    await local(request, host.url, {
      op: 'set_client_access',
      permission: 'devices',
      enabled: true,
    })
    await noClipping(page)
    await expect(button(page, '添加设备')).toBeVisible()
    await page.locator('.device-item').filter({ hasText: '家里的电脑' }).click()
    await button(page, '移除设备').click()
    await button(page, '确认移除').click()
    await expect(page.locator('.device-item').filter({ hasText: '家里的电脑' })).toHaveCount(0)
    await expect(desktop.getByText(/已被移除/)).toBeVisible({ timeout: 15000 })
  } finally {
    await desktop.close()
  }
})

test('三台设备同名也能分清，改名和移除只影响选中的设备', async ({
  page,
  host,
  peer,
  additional,
  request,
  browser,
}) => {
  test.setTimeout(45_000)
  const name = '我的设备'
  await local(request, host.url, { op: 'host', name, ip: '127.0.0.1' })
  // This test covers peer management after the host explicitly grants it.
  await local(request, host.url, { op: 'set_client_access', permission: 'devices', enabled: true })
  const issue = async () => (await local(request, host.url, { op: 'issue_code' })).code
  const other = await browser.newPage({ viewport: { width: 1180, height: 820 } })
  try {
    await page.setViewportSize({ width: 320, height: 696 })
    for (const [client, device] of [
      [page, peer],
      [other, additional],
    ] as const) {
      await client.goto(device.url)
      await paste(client, await issue(), name)
      await nav(client)
      await button(client, '设置').click()
      await button(client, '我的设备').click()
    }
    const rows = page.locator('.device-item')
    await expect(rows).toHaveCount(3, { timeout: 9000 })
    const titles = await rows.locator('bdi').allTextContents()
    expect(new Set(titles).size).toBe(3)
    expect(titles.every((t) => t.startsWith(name))).toBeTruthy()
    const own = rows.filter({ hasText: '本机' })
    const target = other.locator('.device-item').filter({ hasText: '本机' })
    const alias = await target.locator('bdi').innerText()
    await expect(own).not.toContainText(alias)
    await expect(own).toContainText(/(Windows|Linux).*客户端.*在线/)
    await expect(rows.first()).toContainText('主设备')
    await expect(dialog(page)).not.toContainText(/可执行的电脑|暂时断开/)
    await noClipping(page)
    await snap(page, 'devices-same-name')
    await rows.filter({ hasText: alias }).click()
    await button(page, '修改名称').click()
    await page.getByLabel('设备名称').fill('临时输入')
    await button(page, '返回').click()
    await expect(button(page, '修改名称')).toBeVisible()
    await button(page, '修改名称').click()
    const title = '实验台旁的设备' + 'Z'.repeat(32)
    await page.getByLabel('设备名称').fill(title)
    await button(page, '保存').click()
    await expect(rows.filter({ hasText: title })).toHaveCount(1)
    await expect(target).toContainText(title, { timeout: 9000 })
    await noClipping(page)
    await rows.first().click()
    await expect(button(page, '移除设备')).toHaveCount(0)
    await button(page, '修改名称').click()
    await page.getByLabel('设备名称').fill('资料室')
    await button(page, '保存').click()
    await expect(rows.first()).toContainText('资料室')
    await expect(own.locator('bdi')).toHaveText(name)
    await own.click()
    await expect(page.getByLabel('作为执行端')).not.toBeChecked()
    await expect(button(page, '移除本机')).toBeVisible()
    await button(page, '返回').click()
    await rows.filter({ hasText: title }).click()
    await noClipping(page)
    await button(page, '移除设备').click()
    await button(page, '确认移除').click()
    await expect(rows).toHaveCount(2)
    await expect(own).toContainText(name)
    await expect(other.getByText(/已被移除/)).toBeVisible({ timeout: 15000 })
    const state = await local(request, host.url, { op: 'status' })
    expect(state.host.peers.map((p: { device: { name: string } }) => p.device.name)).toEqual([name])
    expect(state.host.device.name).toBe('资料室')
  } finally {
    await other.close()
  }
})

test('三种宽度可查看和取消服务器地址设置，普通连接不要求填写端口', async ({ page, host }) => {
  for (const width of [320, 390, 1220]) {
    await page.setViewportSize({ width, height: 740 })
    await visitWorkspace(page, host.url)
    await nav(page)
    await button(page, '设置').click()
    await button(page, '我的设备').click()
    await button(page, '添加设备').click()
    await expect(page.getByLabel('设备端口')).toHaveCount(0)
    await page.getByLabel('使用公网 IP 或固定端口').check()
    await expect(page.getByLabel('设备端口')).toHaveValue('18443')
    await page.getByLabel('使用的网络').selectOption('127.0.0.1')
    await page.getByLabel('其他设备连接的 IP').fill('127.0.0.1')
    await page.getByLabel('设备端口').fill('22')
    await button(page, '开启连接并生成邀请').click()
    await expect(page.getByRole('alert')).toContainText('1024')
    await noClipping(page)
    await button(page, '取消').click()
    await expect(button(page, '关闭设备连接')).toHaveCount(0)
    await button(page, '关闭').click()
    await page.goto('about:blank')
  }
})

test('主设备单独开启导出后，已绑定手机能保存加密备份，不能远程恢复', async ({
  page,
  host,
  peer,
  browser,
}) => {
  test.setTimeout(45000)
  await visitWorkspace(page, host.url)
  await openInvite(page)
  await button(page, '改用直接加入的连接码').click()
  await expect(dialog(page).getByRole('checkbox')).toHaveCount(0)
  await expect(dialog(page)).toContainText('导出加密备份')
  const created = page.waitForResponse(
    (r) => r.url().endsWith('/api/devices') && r.request().postDataJSON()?.op === 'issue_code',
  )
  await button(page, '生成连接码').click()
  const { code } = await (await created).json()
  const phone = await browser.newPage({ viewport: { width: 340, height: 690 } })
  try {
    await phone.goto(peer.url)
    await paste(phone, code, '备份手机')
    await project(phone, '读书会')
    await nav(phone)
    await button(phone, '设置').click()
    await button(phone, '本机与版本').click()
    await expect(button(phone, '导出备份')).toBeDisabled()
    await expect(dialog(phone)).toContainText('允许已连接设备导出加密备份')
    await button(page, '查看已连接设备').click()
    await page.getByText('已连接设备的权限', { exact: true }).click()
    await expect(page.getByLabel('管理设备（添加和移除）')).not.toBeChecked()
    await expect(page.getByLabel('导出加密备份')).not.toBeChecked()
    await page.getByLabel('导出加密备份').click()
    await expect(page.getByLabel('导出加密备份')).toBeChecked()
    await expect(page.getByLabel('管理设备（添加和移除）')).not.toBeChecked()
    await button(phone, '导出备份').click()
    await expect(dialog(phone)).toContainText('家里的电脑')
    await noClipping(phone)
    for (const name of ['备份密码', '再次输入密码'])
      await phone.getByLabel(name, { exact: true }).fill('test backup 1527')
    const waiting = phone.waitForEvent('download', { timeout: 12000 })
    await button(phone, '保存加密备份').click()
    const got = await waiting
    expect(got.suggestedFilename()).toMatch(/\.pabackup$/)
    expect(await got.failure()).toBeNull()
    await page.getByLabel('导出加密备份').click()
    await expect(button(phone, '导出备份')).toBeDisabled()
    await button(phone, '从备份恢复').click()
    await expect(dialog(phone)).toContainText('不会写入主设备')
  } finally {
    await phone.close()
  }
})

test('连接码可取消、重发。粘贴不完整或已经作废的码不会加入', async ({
  page,
  host,
  peer,
  browser,
}) => {
  const mobile = await browser.newPage({ viewport: { width: 320, height: 680 } })
  try {
    await visitWorkspace(page, host.url)
    await openInvite(page)
    await button(page, '改用直接加入的连接码').click()
    const created = page.waitForResponse(
      (r) => r.url().endsWith('/api/devices') && r.request().postDataJSON()?.op === 'issue_code',
    )
    await button(page, '生成连接码').click()
    const code = (await (await created).json()).code
    await button(page, '作废连接码').click()
    await mobile.goto(peer.url)
    await button(mobile, '连接电脑或服务器').click()
    await noClipping(mobile)
    await snap(mobile, 'join-empty')
    const input = mobile.getByLabel('连接码', { exact: true })
    await input.fill('PA1|')
    await expect(button(mobile, '连接')).toBeDisabled()
    await input.fill(code)
    await button(mobile, '连接').click()
    await expect(mobile.getByRole('alert')).toContainText(/已使用|已过期/)
    await input.fill('')
    await expect(mobile.getByRole('alert')).toHaveCount(0)
    await expect(dialog(mobile)).toBeVisible()
  } finally {
    await mobile.close()
  }
})
