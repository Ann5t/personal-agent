import { test, button, expect, nav, noClipping, snap, field } from './support'
import { newer, androidInstaller } from '../src/installer'

const owner = {
  id: '515fb81b-bcc3-46af-a021-a954f12e81fc',
  platform: 'linux',
  architecture: 'aarch64',
  name: '家里的电脑',
  version: '0.12.0',
}
const offer = { digest: '3b'.repeat(32), size: 12582912, version: owner.version }
const client = { platform: 'android', version: '0.11.0', linked: owner, android_update: offer }

test('只接收当前主服务明确提供的较新安卓包，按数值比较版本', () => {
  for (const v of [
    '0.9.0',
    '0.11.0',
    '0.10.20',
    '0.12.0-beta',
    'v0.12.0',
    '12.1',
    '0.13.0/xxx',
    '00.12.3',
    '1.0.-2',
  ])
    expect(newer(client.version, v)).toBe(false)
  for (const v of ['0.11.1', '0.12.0', '1.0.0', '0.100.1'])
    expect(newer(client.version, v)).toBe(true)
  expect(androidInstaller(client)).toEqual({ ...offer, owner: owner.id })
  for (const other of [
    { platform: 'linux' },
    { linked: undefined },
    { android_update: undefined },
    { version: owner.version },
    { linked: { ...owner, version: '0.13.0' } },
  ])
    expect(androidInstaller({ ...client, ...other })).toBeNull()
  for (const data of [
    { size: 0 },
    { size: 1.2 },
    { size: 33 * 1024 * 1024 },
    { digest: 'e'.repeat(63) },
    { digest: 'g'.repeat(64) },
  ])
    expect(androidInstaller({ ...client, android_update: { ...offer, ...data } })).toBeNull()
})

test('未配对的安卓按需从公开发布页检查更新，点击安装才取包', async ({ page, host }) => {
  let checks = 0
  const release = { version: offer.version, android: offer }
  expect(androidInstaller(client, release)?.owner).toBe(owner.id)
  expect(
    androidInstaller({ ...client, linked: undefined }, { ...release, version: '0.12.1' }),
  ).toBeNull()
  await page.setViewportSize({ width: 320, height: 636 })
  await page.addInitScript(() => {
    const w = window as unknown as { PersonalAgent: Record<string, unknown>; calls: unknown[][] }
    w.calls = []
    w.PersonalAgent = {
      ready: () => {},
      watching: () => false,
      androidUpdate: (...args: unknown[]) => w.calls.push(args),
    }
  })
  await page.route('**/api', async (r) => {
    const op = r.request().postDataJSON().op
    if (op === 'check_update') {
      checks++
      return r.fulfill({ json: release })
    }
    if (op !== 'overview') return r.continue()
    const res = await r.fetch()
    return r.fulfill({
      response: res,
      json: { ...(await res.json()), platform: 'android', version: client.version },
    })
  })
  const calls = () => page.evaluate(() => (window as unknown as { calls: unknown[][] }).calls)
  await page.goto(host.url)
  await button(page, '本机与版本').click()
  await expect(button(page, '检查更新')).toBeInViewport()
  expect(checks).toBe(0)
  await button(page, '检查更新').click()
  await expect(button(page, '下载并安装')).toBeInViewport()
  await expect(page.getByText('发现新版 0.12.0')).toBeVisible()
  expect(checks).toBe(1)
  expect(await calls()).toEqual([])
  await noClipping(page)
  await button(page, '下载并安装').click()
  expect(await calls()).toEqual([['github', offer.version, offer.digest, offer.size]])
})

test('手机在设置按需取包，退出、失败和保存都保留聊天草稿', async ({ page, host }) => {
  // The shell callbacks here are a test double. Package and signature checks
  // are exercised separately with an installed APK.
  const external: string[] = []
  await page.setViewportSize({ width: 320, height: 655 })
  await page.addInitScript(() => {
    const scope = window as unknown as {
      PersonalAgent: Record<string, unknown>
      captures: unknown[][]
    }
    scope.captures = []
    scope.PersonalAgent = {
      androidUpdate: (...parts: unknown[]) => scope.captures.push(parts),
      ready: () => {},
      watching: () => false,
    }
  })
  await page.route('**/api', async (r) => {
    if (r.request().postDataJSON()?.op !== 'overview') return r.continue()
    const res = await r.fetch()
    return r.fulfill({ response: res, json: { ...(await res.json()), ...client } })
  })
  await page.route('**/api/devices', async (r) => {
    if (r.request().postDataJSON()?.op !== 'status') return r.continue()
    const res = await r.fetch()
    return r.fulfill({
      response: res,
      json: { ...(await res.json()), active: owner, remote: owner },
    })
  })
  page.on('request', (r) => {
    if (r.url().startsWith('https://')) external.push(r.url())
  })
  await page.goto(host.url)
  await expect(field(page)).toBeEditable()
  await field(page).fill('我还有个问题')
  await nav(page)
  await button(page, '设置').click()
  await button(page, '我的设备').click()
  await button(page, '更新本机').click()
  const download = button(page, '下载并安装')
  const capture = () =>
    page.evaluate(() => (window as unknown as { captures: unknown[][] }).captures)
  await expect(download).toBeInViewport()
  await expect(page.getByText('家里的电脑已更新到 0.12.0')).toBeVisible()
  await noClipping(page)
  await snap(page, 'installer')
  expect(await capture()).toHaveLength(0)
  for (const [code, phrase] of [
    ['cancelled', '已取消'],
    ['failed', '获取失败'],
    ['invalid', '未保存'],
    ['saved', '已保存'],
  ]) {
    await download.click()
    await expect(download).toBeDisabled()
    expect((await capture()).at(-1)).toEqual([owner.id, owner.version, offer.digest, offer.size])
    await page.evaluate(
      (c) =>
        (window as unknown as { installationStatus: (s: string) => void }).installationStatus(c),
      code,
    )
    await expect(page.getByRole('status').filter({ hasText: phrase })).toBeVisible()
    await expect(download).toBeEnabled()
  }
  await button(page, '关闭').click()
  await expect(field(page)).toHaveValue('我还有个问题')
  expect(external).toEqual([])
})
