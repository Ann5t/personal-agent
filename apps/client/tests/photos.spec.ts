import { visitWorkspace } from './support'
import { type Page } from '@playwright/test'
import { openInvite, scan } from './pairing'
import {
  button,
  dialog,
  expect,
  field,
  nav,
  noClipping,
  project,
  setup,
  snap,
  test,
} from './support'

async function samples(page: Page) {
  const encoded = await page.evaluate(() => {
    const picture = document.createElement('canvas')
    picture.width = 720
    picture.height = 460
    const c = picture.getContext('2d')!
    return [0, 1].map((i) => {
      c.fillStyle = '#c7dfef'
      c.fillRect(0, 0, 720, 460)
      c.fillStyle = '#ece4cc'
      c.fillRect(0, 300, 720, 160)
      c.fillStyle = '#f8faf0'
      c.fillRect(195, 140, 380, 201)
      c.fillStyle = '#ae4c3c'
      c.fillRect(170, 128, 430, 49)
      c.fillStyle = '#507b8d'
      c.fillRect(255, 219, 84, 89)
      c.fillRect(400, 219, 84, 89)
      c.fillStyle = '#6b5940'
      c.fillRect(i ? 82 : 222, 100, 30, 260)
      c.fillStyle = '#589471'
      c.beginPath()
      c.arc(i ? 95 : 230, 70, 133, 0, Math.PI * 2)
      c.fill()
      return picture.toDataURL('image/png').split(',')[1]
    })
  })
  return encoded.map((x, i) => ({
    name: '街景-' + (i + 1) + '.png',
    mimeType: 'image/png',
    buffer: Buffer.from(x, 'base64'),
  }))
}
async function sendPhotos(page: Page) {
  const files = await samples(page)
  const choose = page.waitForEvent('filechooser')
  await button(page, '添加附件').click()
  await (await choose).setFiles(files)
  await expect(button(page, '预览 街景-2.png').locator('img')).toBeVisible()
  await expect(button(page, '移除 街景-2.png')).toBeInViewport({ ratio: 0.95 })
  await field(page).fill('哪个角度看得清屋顶？')
  await button(page, '发送').click()
  await expect(page.locator('main .assistant .markup')).toBeVisible()
  return files
}
test('发送前发现模型看不到图片，可换成本次读图，只有明确发送后才交出图片', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 320, height: 664 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  const pictures = await samples(page)
  const choose = page.waitForEvent('filechooser')
  await button(page, '添加附件').click()
  await (await choose).setFiles(pictures[0])
  await expect(page.getByText('当前模型看不到图片')).toBeVisible()
  await noClipping(page)
  await button(page, '换模型').click()
  await expect(dialog(page)).toContainText('能看图的模型')
  await expect(dialog(page).getByText('阅读模型', { exact: true })).toHaveCount(0)
  await button(page, '关闭选择').click()
  await button(page, '换模型').click()
  await dialog(page)
    .getByRole('button', { name: /长名称用于/ })
    .click()
  await expect(page.getByText('当前模型看不到图片')).toHaveCount(0)
  expect(provider.calls).toHaveLength(0)
  await field(page).fill('照片里的屋顶在哪里？')
  await button(page, '发送').click()
  await expect.poll(() => provider.calls.length).toBe(1)
  expect(JSON.stringify(provider.calls[0])).toContain(
    'data:image/png;base64,' + pictures[0].buffer.toString('base64'),
  )
  await expect(button(page, '选择本条消息的模型和联网')).toContainText('阅读模型')
})

test('电脑发照片，手机只加载小图，选第二张才取原版，回来还能接着打字', async ({
  page,
  host,
  peer,
  provider,
  browser,
}) => {
  const phone = await browser.newPage({ viewport: { width: 360, height: 740 }, locale: 'zh-CN' })
  try {
    await visitWorkspace(page, host.url)
    await phone.goto(peer.url)
    await setup(page, provider.url)
    await project(page, '街角的颜色')
    await openInvite(page)
    await scan(page, phone)
    await button(page, '数字一致，允许').click()
    await expect(dialog(phone)).toHaveCount(0, { timeout: 8500 })
    await button(page, '关闭').click()
    const files = await sendPhotos(page)
    const ops: string[] = []
    phone.on('request', (req) => {
      if (req.url().endsWith('/api')) ops.push(req.postDataJSON().op)
    })
    await nav(phone)
    await button(phone, '街角的颜色').click()
    await expect(phone.locator('main .photo img')).toHaveCount(2)
    await expect
      .poll(() =>
        phone
          .locator('main .photo img')
          .evaluateAll((imgs) => imgs.map((i) => (i as HTMLImageElement).naturalWidth)),
      )
      .toEqual([288, 288])
    expect(ops.filter((n) => n === 'thumbnail')).toHaveLength(2)
    expect(ops).not.toContain('content')
    await field(phone).fill('这个角度还需要裁剪吗？')
    await noClipping(phone)
    await snap(phone, 'photos-chat')
    await button(phone, '街景-2.png').click()
    const preview = dialog(phone).getByRole('img', { name: '街景-2.png' })
    await expect(preview).toHaveAttribute(
      'src',
      'data:image/png;base64,' + files[1].buffer.toString('base64'),
    )
    await button(phone, '存入项目资料').click()
    await button(phone, '关闭').click()
    await expect(field(phone)).toHaveValue('这个角度还需要裁剪吗？')
    await button(phone, '项目资料').click()
    await expect(dialog(phone).locator('.photo img')).toHaveCount(1)
    expect(ops.filter((n) => n === 'content')).toHaveLength(1)
    expect(provider.calls).toHaveLength(1)
    expect(JSON.stringify(provider.calls)).not.toContain('data:image/jpeg')
  } finally {
    await phone.close()
  }
})
test('小图取不到时仍能点文件名打开原图，旧主服务不发起缩略图请求', async ({
  page,
  host,
  provider,
}) => {
  let support = true,
    thumbs = 0
  await page.route('**/api', async (route) => {
    const req = route.request().postDataJSON()
    if (req.op === 'thumbnail') {
      thumbs++
      return route.fulfill({ status: 200, json: null })
    }
    if (req.op === 'overview' && !support) {
      const response = await route.fetch()
      const data = await response.json()
      delete data.thumbnails
      return route.fulfill({ response, json: data })
    }
    return route.continue()
  })
  await page.setViewportSize({ width: 320, height: 610 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '拍照')
  await sendPhotos(page)
  await expect(page.locator('.photo').getByText('街景-2.png')).toBeVisible()
  await button(page, '街景-2.png').click()
  await expect(dialog(page).getByRole('img', { name: '街景-2.png' })).toBeVisible()
  support = false
  const n = thumbs
  await page.reload()
  await nav(page)
  await button(page, '拍照').click()
  await expect(page.locator('.file-link')).toHaveCount(2)
  expect(thumbs).toBe(n)
})

test('主模型能读图，但分工模型不能时提醒改选，禁止发送并保留照片和文字', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 360, height: 680 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  const pictures = await samples(page)
  const choose = page.waitForEvent('filechooser')
  await button(page, '添加附件').click()
  await (await choose).setFiles(pictures[0])
  await button(page, '换模型').click()
  await dialog(page)
    .getByRole('button', { name: /长名称用于/ })
    .click()
  await field(page).fill('如何描述图片里的颜色？')
  await button(page, '选择本条消息的模型和联网').click()
  await page.getByRole('checkbox', { name: '持续推进' }).check()
  await page.getByLabel('分工时用').selectOption('reader')
  await button(page, '关闭选择').click()
  await button(page, '发送').click()
  await expect(page.getByText('请为分工选择能看图的模型。')).toBeVisible()
  await expect(page.getByLabel('分工时用')).toHaveValue('reader')
  await page.getByLabel('分工时用').selectOption('')
  await button(page, '关闭选择').click()
  await expect(field(page)).toHaveValue('如何描述图片里的颜色？')
  await expect(button(page, '预览 街景-1.png')).toBeVisible()
  expect(provider.calls).toHaveLength(0)
})
