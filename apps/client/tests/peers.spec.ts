import { visitWorkspace } from './support'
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
import { openInvite, scan } from './pairing'

test('窄屏和缩放图片都能读取同一邀请，错误图片不会发起连接', async ({
  page,
  host,
  peer,
  browser,
}) => {
  test.setTimeout(44000)
  const mobile = await browser.newPage({ viewport: { width: 343, height: 674 } })
  try {
    await visitWorkspace(page, host.url)
    await mobile.goto(peer.url)
    const response = page.waitForResponse(
      (res) => res.url().endsWith('/api/devices') && res.request().postDataJSON()?.op === 'invite',
    )
    await openInvite(page)
    const expected = (await (await response).json()).code
    const qr = page.locator('.qr svg')
    const aligned = await qr.evaluate((el) => (el as SVGSVGElement).viewBox.baseVal.width * 3)
    expect((await qr.boundingBox())!.width).toBe(aligned)
    let submitted = 0
    let match = true
    await mobile.route('**/api/devices', async (route) => {
      const body = route.request().postDataJSON()
      if (body.op !== 'join') return route.continue()
      submitted++
      match = match && body.code === expected
      // Intercept before TLS to reuse this same image for the entire size matrix.
      await route.fulfill({ status: 422, json: { error: '停止在核对前 ' + submitted } })
    })
    await button(mobile, '连接电脑或服务器').click()
    await mobile.getByLabel('本机名称').fill('外出手机')
    const choose = async (buffer: Buffer) => {
      const waiting = mobile.waitForEvent('filechooser')
      await button(mobile, '从图片识别').click()
      await (await waiting).setFiles({ name: '邀请.png', mimeType: 'image/png', buffer })
    }
    await choose(await page.locator('.panel-head').last().screenshot())
    await expect(mobile.getByRole('alert')).toContainText('未识别到邀请')
    expect(submitted).toBe(0)
    await mobile.evaluate(() => {
      const decode = window.createImageBitmap.bind(window)
      window.createImageBitmap = ((image: ImageBitmapSource) => {
        window.createImageBitmap = decode
        if (image instanceof File) return Promise.reject(new DOMException('NotReadableError'))
        return decode(image)
      }) as typeof window.createImageBitmap
    })
    let count = 0
    for (const width of [315, 220, 262, 280, 298, 320, 362]) {
      await qr.evaluate((el, width) => {
        // A device-status update resets the SVG's inline width. Keep the
        // measured bounds fixed until Playwright finishes taking the screenshot.
        const { style } = el as SVGSVGElement
        style.minWidth = style.maxWidth = width + 'px'
      }, width)
      const image = await qr.screenshot()
      // PNG width and height may include one edge pixel at a fractional origin.
      for (const offset of [16, 20]) {
        expect([width, width + 1]).toContain(image.readUInt32BE(offset))
      }
      await choose(image)
      await expect(mobile.getByRole('alert')).toContainText('停止在核对前 ' + ++count)
      expect(match).toBe(true)
    }
  } finally {
    await mobile.close()
  }
})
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
    await visitWorkspace(owner, host.url)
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
    await visitWorkspace(owner, host.url)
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
    await expect(button(phone, '重新连接')).toHaveCount(0)
    await button(phone, '忘记失效连接').click()
    await expect(field(phone)).toHaveCount(0)
    await expect(phone.getByText('共同学习')).toHaveCount(0)
    await expect(button(phone, '连接电脑或服务器')).toBeVisible()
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
    await visitWorkspace(page, host.url)
    await project(page, '仅在书房')
    await visitWorkspace(phone, peer.url)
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

test('用手机离线停回答，重连展示回执且不动输入内容', async ({
  page,
  host,
  peer,
  browser,
  provider,
}) => {
  test.setTimeout(56000)
  const phone = await browser.newPage({ viewport: { width: 360, height: 710 } })
  try {
    await visitWorkspace(page, host.url)
    await phone.goto(peer.url)
    await setup(page, provider.url)
    await project(page, '断网时的进度')
    await openInvite(page)
    await scan(page, phone)
    await button(page, '数字一致，允许').click()
    await expect(dialog(phone)).toHaveCount(0, { timeout: 9000 })
    await nav(phone)
    await phone.getByRole('button', { name: '断网时的进度' }).click()
    await field(phone).fill('暂缓答复，等我确认')
    await button(phone, '发送').click()
    await expect(button(phone, '停止')).toBeVisible()
    await expect.poll(() => provider.calls.length).toBe(1)
    await field(phone).fill('不应补发的草稿')
    await host.stop()
    await expect(phone.locator('.offline')).toBeVisible({ timeout: 14000 })
    await button(phone, '停止').click()
    await expect(phone.locator('.interrupt-notice')).toContainText('停止尚未确认')
    await expect(button(phone, '停止待确认')).toBeDisabled()
    await noClipping(phone)
    await snap(phone, 'offline-request')
    await host.start()
    await expect(phone.locator('.offline')).toHaveCount(0, { timeout: 15000 })
    await expect(phone.locator('.interrupt-notice')).toContainText('已经结束', { timeout: 11000 })
    await button(phone, '已读回执').click()
    await expect(phone.locator('.interrupt-notice')).toHaveCount(0)
    await expect(field(phone)).toHaveValue('不应补发的草稿')
    expect(provider.calls).toHaveLength(1)
  } finally {
    await phone.close()
  }
})
