import {
  test,
  expect,
  button,
  dialog,
  field,
  noClipping,
  setup,
  snap,
  visitWorkspace,
} from './support'
import { openInvite } from './pairing'
import type { Page } from '@playwright/test'

test.use({ viewport: { width: 360, height: 740 }, hasTouch: true, isMobile: true })
const back = async (page: Page) => {
  expect(await page.evaluate(() => window.agentBack?.())).toBe(true)
  await page.waitForFunction(
    () =>
      !document
        .getAnimations()
        .some((a) => a.playState === 'running' && (a.effect?.getTiming().iterations || 0) === 1),
  )
}
const android = async (page: Page) =>
  page.route('**/api', async (r) => {
    if (r.request().postDataJSON().op !== 'overview') return r.continue()
    const response = await r.fetch()
    await r.fulfill({ response, json: { ...(await response.json()), platform: 'android' } })
  })
async function slide(page: Page, x: number, y: number, dx: number, dy: number) {
  const client = await page.context().newCDPSession(page)
  const contact = (i: number) => [{ x: x + (dx * i) / 7, y: y + (dy * i) / 7, id: 0 }]
  try {
    await client.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: contact(0) })
    for (let i = 1; i <= 7; i++)
      await client.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: contact(i) })
    await client.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] })
  } finally {
    await client.detach()
  }
}

test('未连接的安卓只显示接入与设置，拒绝相机权限仍可粘贴，逐层返回', async ({ page, host }) => {
  await android(page)
  await page.addInitScript(() =>
    Object.defineProperty(navigator.mediaDevices, 'getUserMedia', {
      value: () => Promise.reject(new Error('denied')),
    }),
  )
  await page.goto(host.url)
  await expect(button(page, '连接电脑或服务器')).toBeVisible()
  await expect(field(page)).toHaveCount(0)
  await expect(button(page, '将本机设为主设备')).toHaveCount(0)
  await page.keyboard.press('Control+k')
  await expect(dialog(page)).toHaveCount(0)
  await snap(page, 'android-start')
  await button(page, '本机与版本').click()
  await expect(button(page, '导出备份')).toBeDisabled()
  await expect(button(page, '从备份恢复')).toBeEnabled()
  await noClipping(page)
  await back(page)
  await button(page, '模型').click()
  await button(page, '接入模型').click()
  await back(page)
  await expect(button(page, '接入模型')).toBeVisible()
  await back(page)
  await button(page, '连接电脑或服务器').click()
  await page.getByLabel('本机名称').fill('外出的手机')
  await button(page, '扫描二维码').click()
  await expect(dialog(page)).toContainText('无法使用相机')
  await back(page)
  await expect(page.getByLabel('本机名称')).toHaveValue('外出的手机')
  await expect(page.getByLabel('连接码', { exact: true })).toBeEditable()
  await back(page)
  await expect(page.locator('.start-box')).toBeVisible()
  await expect(dialog(page)).toHaveCount(0)
})

test('升级留下的本机项目和模型不代表手机已加入，接入前侧滑、通知、分享都不能打开工作区', async ({
  page,
  host,
  request,
  provider,
}) => {
  const [origin, token] = host.url.split('#')
  const created = await request.post(origin + 'api', {
    headers: { Authorization: 'Bearer ' + token },
    data: { op: 'create', kind: 'project', title: '原来手机上的资料' },
  })
  expect(created.ok()).toBeTruthy()
  await android(page)
  await page.goto(host.url)
  await expect(button(page, '连接电脑或服务器')).toBeVisible()
  await expect(field(page)).toHaveCount(0)
  await expect(button(page, '打开导航')).toHaveCount(0)
  await button(page, '模型').click()
  await setup(page, provider.url)
  await expect(dialog(page)).toContainText('本机阅读')
  await back(page)
  await page.reload()
  await expect(page.locator('.start-box')).toBeVisible()
  await slide(page, 62, 410, 183, 5)
  await expect(page.locator('.start-box')).toBeVisible()
  await page.keyboard.press('Control+k')
  await expect(page.locator('.start-box')).toBeVisible()
  await page.evaluate(() => {
    window.receiveInbox?.('local')
    window.receiveShare?.({ id: 'test', count: 0, text: '稍后再处理' })
  })
  await expect(page.getByRole('status')).toContainText('请先连接主设备')
  await expect(dialog(page)).toHaveCount(0)
  await expect(page.locator('.drawer, .rail')).toHaveCount(0)
  await button(page, '本机与版本').click()
  await expect(button(page, '导出备份')).toBeEnabled()
  await expect(button(page, '检查更新')).toBeVisible()
  await back(page)
  await button(page, '搜索来源').click()
  await expect(button(page, '接入搜索来源')).toBeVisible()
  await back(page)
  await expect(page.locator('.start-box')).toBeVisible()
  await expect(page.getByText('原来手机上的资料')).toHaveCount(0)
})

test('有过本地工作区的手机也必须先接入。可改名，移除本机后返回接入', async ({
  page,
  host,
  peer,
  request,
}) => {
  await visitWorkspace(page, peer.url)
  const [origin, token] = host.url.split('#')
  const local = async (data: Record<string, unknown>) => {
    const answer = await request.post(origin + 'api/devices', {
      data,
      headers: { Authorization: 'Bearer ' + token },
    })
    expect(answer.ok()).toBeTruthy()
    return answer.json()
  }
  await local({ op: 'host', name: '家里的主设备', ip: '127.0.0.1' })
  const { code } = await local({ op: 'issue_code' })
  await android(page)
  await page.reload()
  await expect(field(page)).toHaveCount(0)
  await button(page, '连接电脑或服务器').click()
  await page.getByLabel('本机名称').fill('出门的手机')
  await page.getByLabel('连接码', { exact: true }).fill(code)
  await button(page, '连接').click()
  await expect(field(page)).toBeEditable()
  await field(page).fill('只留在这次连接的草稿')
  await button(page, '打开导航').click()
  await button(page, '设置').click()
  await button(page, '我的设备').click()
  await expect(button(page, '暂时断开')).toHaveCount(0)
  await expect(button(page, '可执行的电脑')).toHaveCount(0)
  const mine = page.locator('.device-item').filter({ hasText: '本机' })
  await expect(mine).toContainText('出门的手机')
  await mine.click()
  await expect(page.getByLabel('作为执行端')).not.toBeChecked()
  await button(page, '修改名称').click()
  await page.getByLabel('设备名称').fill('随身的 Mate 10')
  await button(page, '保存').click()
  await expect(mine).toContainText('随身的 Mate 10')
  await mine.click()
  await button(page, '移除本机').click()
  await back(page)
  await expect(button(page, '移除本机')).toBeVisible()
  await button(page, '移除本机').click()
  await button(page, '确认移除').click()
  await expect(page.getByRole('heading', { name: '连接你的设备' })).toBeVisible()
  await expect(field(page)).toHaveCount(0)
})

test('真实触摸事件区分上下滚动和侧滑，设置、设备、连接、设备和侧栏按顺序返回', async ({
  page,
  host,
}) => {
  await visitWorkspace(page, host.url)
  await field(page).fill('留在当前消息')
  await slide(page, 78, 412, 25, -135)
  await expect(dialog(page)).toHaveCount(0)
  await slide(page, 80, 410, 176, -10)
  await expect(button(page, '设置')).toBeInViewport()
  await slide(page, 260, 410, -166, 13)
  await expect(dialog(page)).toHaveCount(0)
  await slide(page, 61, 399, 211, 5)
  await button(page, '设置').click()
  await button(page, '我的设备').click()
  await dialog(page).getByRole('button', { name: '连接电脑或服务器', exact: true }).click()
  await expect(page.getByLabel('本机名称')).toBeVisible()
  await back(page)
  await expect(button(page, '添加设备')).toBeVisible()
  await back(page)
  await expect(button(page, '模型')).toHaveAttribute('aria-pressed', 'true')
  await slide(page, 68, 265, 167, 8)
  await expect(page.locator('.drawer:visible')).toHaveCount(1)
  await back(page)
  await expect(field(page)).toHaveValue('留在当前消息')
})

test('小屏展开模型列表仍可切换搜索，独立来源随本条消息保留，返回不会跳过选择器', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 320, height: 640 })
  await visitWorkspace(page, host.url)
  const picker = button(page, '选择本条消息的模型和联网')
  await picker.click()
  await expect(button(page, '多源搜索')).toBeInViewport()
  await expect(button(page, '模型联网')).toBeDisabled()
  await back(page)
  await setup(page, provider.url)
  await picker.click()
  await expect(button(page, '不联网')).toBeInViewport()
  await page.locator('.model-name').click()
  await expect(button(page, '多源搜索')).toBeInViewport()
  await button(page, '多源搜索').click()
  await page.getByRole('combobox', { name: '搜索服务' }).selectOption('searxng')
  await page.getByLabel('服务地址').fill(provider.url + '/engineA')
  await page.getByLabel('显示名称').fill('书目搜索')
  await button(page, '保存').click()
  await expect(button(page, '多源搜索')).toHaveAttribute('aria-pressed', 'true')
  await dialog(page)
    .getByRole('button', { name: /长名称用于/ })
    .click()
  await expect(page.getByRole('checkbox', { name: '书目搜索' })).toBeChecked()
  await noClipping(page)
  await snap(page, 'phone-model-search')
  await page.locator('.model-name').click()
  await back(page)
  await expect(page.locator('.model-name')).toBeVisible()
  await back(page)
  await expect(picker).toContainText('多源搜索')
  await expect(picker.locator('.net-label')).toBeInViewport()
  await noClipping(page)
})

test('扫码读取连续视频中的真实配对图，关闭摄像头并等待核对，不自动连接', async ({
  page,
  host,
  peer,
  browser,
}) => {
  const desktop = await browser.newPage({ viewport: { width: 1280, height: 850 } })
  try {
    await visitWorkspace(desktop, host.url)
    await openInvite(desktop)
    const image = (await desktop.locator('.qr').screenshot()).toString('base64')
    await android(page)
    await page.addInitScript((img) => {
      Object.defineProperty(navigator.mediaDevices, 'getUserMedia', {
        value: async (c: MediaStreamConstraints) => {
          if (c.audio !== false) throw Error('microphone')
          const canvas = document.createElement('canvas')
          canvas.width = 640
          canvas.height = 640
          const ctx = canvas.getContext('2d')!
          const photo = new Image()
          photo.src = 'data:image/png;base64,' + img
          await photo.decode()
          const stream = canvas.captureStream(12)
          const tick = window.setInterval(() => {
            ctx.fillStyle = 'white'
            ctx.fillRect(0, 0, 640, 640)
            // The desktop panel includes margins. A camera preserves its aspect ratio.
            const scale = 512 / Math.max(photo.width, photo.height)
            const w = photo.width * scale
            const h = photo.height * scale
            ctx.drawImage(photo, (640 - w) / 2, (640 - h) / 2, w, h)
            if (!stream.active) {
              document.body.dataset.camera = 'stopped'
              clearInterval(tick)
            }
          }, 90)
          return stream
        },
      })
    }, image)
    await page.goto(peer.url)
    await button(page, '连接电脑或服务器').click()
    await button(page, '扫描二维码').click()
    await expect(page.getByLabel('连接码', { exact: true })).toHaveValue(/127\.0\.0\.1:/, {
      timeout: 7500,
    })
    await expect(page.locator('body')).toHaveAttribute('data-camera', 'stopped')
    await expect(button(page, '连接')).toBeEnabled()
    await expect(desktop.getByLabel('核对数字')).toHaveCount(0)
    await button(page, '连接').click()
    await expect(page.getByLabel('核对数字')).toBeVisible()
    await back(page)
    await expect(button(page, '扫描二维码')).toBeVisible()
  } finally {
    await desktop.close()
  }
})
