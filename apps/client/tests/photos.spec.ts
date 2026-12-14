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
  await expect(page.locator('main .assistant .markup')).toBeVisible()
  await field(page).fill('右侧那是什么颜色？')
  await expect(page.getByText('当前模型看不到之前的图片')).toBeVisible()
  await field(page).fill('换个话题，请帮我改一句话')
  await expect(page.getByText('当前模型看不到之前的图片')).toHaveCount(0)
  await field(page).fill('刚才那张照片右侧是什么颜色？')
  await button(page, '换模型').click()
  await dialog(page)
    .getByRole('button', { name: /长名称用于/ })
    .click()
  await expect(page.getByText('当前模型看不到之前的图片')).toHaveCount(0)
  expect(provider.calls).toHaveLength(1)
  await button(page, '发送').click()
  await expect.poll(() => provider.calls.length).toBe(2)
  expect(JSON.stringify(provider.calls[1])).toContain(
    'data:image/png;base64,' + pictures[0].buffer.toString('base64'),
  )
})

test('两个相机存下同名同大小同时间的文件，不能漏掉第二个', async ({ page, host, provider }) => {
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  const chooser = page.waitForEvent('filechooser')
  await button(page, '添加附件').click()
  const input = (await chooser).element()
  await input.evaluate((el) => {
    const list = new DataTransfer()
    for (const code of ['TEXT-7423', 'TEXT-1580'])
      list.items.add(
        new File([code], 'output.txt', { type: 'text/plain', lastModified: 1714000000000 }),
      )
    ;(el as HTMLInputElement).files = list.files
    el.dispatchEvent(new Event('change', { bubbles: true }))
  })
  await expect(page.locator('.attachment')).toHaveCount(2)
  await expect(button(page, '移除 2 · output.txt')).toBeVisible()
  await field(page).fill('比较两个文件')
  await button(page, '发送').click()
  await expect(page.locator('main .assistant .markup')).toBeVisible()
  await expect(button(page, '1 · output.txt')).toBeVisible()
  await expect(button(page, '2 · output.txt')).toBeVisible()
  expect(JSON.stringify(provider.calls[0])).toContain('TEXT-7423')
  expect(JSON.stringify(provider.calls[0])).toContain('TEXT-1580')
  await field(page).fill('第二个附件是什么内容')
  await button(page, '发送').click()
  await expect.poll(() => provider.calls.length).toBe(2)
  expect(JSON.stringify(provider.calls[1])).toContain('TEXT-1580')
  expect(JSON.stringify(provider.calls[1])).not.toContain('TEXT-7423')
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
test('小图取不到时仍能点文件名打开原图', async ({ page, host, provider }) => {
  await page.route('**/api', async (route) => {
    const req = route.request().postDataJSON()
    if (req.op === 'thumbnail') {
      return route.fulfill({ status: 200, json: null })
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

for (const protocol of ['chat', 'responses']) {
  test(
    protocol + ' · 同一项目有教材和两张照片，重开后追问不串文件，切到表格后能单独追问原图',
    async ({ page, host, provider }) => {
      test.setTimeout(80_000)
      await page.setViewportSize({ width: 390, height: 810 })
      await visitWorkspace(page, host.url)
      await setup(page, provider.url, '本机阅读', protocol)
      await project(page, '实地记录')
      const doc = await page.context().newPage()
      await doc.setContent('<h1>屋顶照片需要裁剪吗</h1><p>教材专属内容 U46X791</p>')
      const bytes = await doc.pdf({ format: 'A5' })
      await doc.close()
      await button(page, '项目资料').click()
      const pick = page.waitForEvent('filechooser')
      await button(page, '上传资料').click()
      await (
        await pick
      ).setFiles({ name: '街景讲义.pdf', mimeType: 'application/pdf', buffer: bytes })
      await expect(dialog(page).getByText('街景讲义.pdf', { exact: true })).toBeVisible()
      await button(page, '关闭').click()
      async function vision() {
        await button(page, '选择本条消息的模型和联网').click()
        await page.locator('.model-name').click()
        await dialog(page)
          .getByRole('button', { name: /长名称用于/ })
          .click()
        await page.keyboard.press('Escape')
      }
      await vision()
      const photos = await sendPhotos(page)
      const expectPhotos = (i: number, ids: number[]) => {
        const call = provider.calls[i]!
        const raw = JSON.stringify(call.input || call.messages)
        expect(raw).not.toContain('U46X791')
        expect(raw).not.toContain('街景讲义.pdf')
        expect(raw).not.toContain('"url":""')
        for (const [j, file] of photos.entries()) {
          expect(raw.includes('data:image/png;base64,' + file.buffer.toString('base64'))).toBe(
            ids.includes(j),
          )
        }
      }
      expectPhotos(0, [0, 1])
      await page.reload()
      await nav(page)
      await button(page, '实地记录').click()
      await expect(page.locator('main .photo img')).toHaveCount(2)
      async function ask(text: string, i: number) {
        await vision()
        await field(page).fill(text)
        await button(page, '发送').click()
        await expect(page.locator('main .assistant .markup')).toHaveCount(i + 1)
      }
      await ask('这个角度还需要裁剪吗？', 1)
      expectPhotos(1, [0, 1])
      await ask('只看第二张，屋顶的颜色？', 2)
      expectPhotos(2, [1])
      const chooser = page.waitForEvent('filechooser')
      await button(page, '添加附件').click()
      await (
        await chooser
      ).setFiles({
        name: '采集.csv',
        mimeType: 'text/csv',
        buffer: Buffer.from('测点,亮度\\nAC385,98'),
      })
      await ask('分组计算测点的亮度', 3)
      expectPhotos(3, [])
      await ask('最亮的数值是多少？', 4)
      expectPhotos(4, [])
      expect(JSON.stringify(provider.calls[4])).toContain('AC385')
      await ask('之前发给你的两张照片呢？', 5)
      expectPhotos(5, [0, 1])
      expect(JSON.stringify(provider.calls[5])).not.toContain('AC385')
      await ask('只看街景-1.png 的树', 6)
      expectPhotos(6, [0])
      await ask('那图二呢，屋顶是什么颜色？', 7)
      expectPhotos(7, [1])
      await ask('再看图一，别看图二', 8)
      expectPhotos(8, [0])
      await ask('compare the first photo and the second photo', 9)
      expectPhotos(9, [0, 1])
      // Explicitly cite the first question after the discussion has moved on.
      // Check actual bytes and selected files, not the mock model's answer.
      await field(page).fill('只看这一张，树在左边吗？')
      await page.getByRole('button', { name: '问题选项', exact: true }).first().click()
      await button(page, '引用问题和附件').click()
      await expect(field(page)).toHaveValue('只看这一张，树在左边吗？')
      await expect(page.locator('.attachments .photo img')).toHaveCount(2)
      await expect(page.locator('.reference')).toContainText('哪个角度看得清屋顶？')
      await page.getByRole('button', { name: '取消引用资料', exact: true }).first().click()
      await expect(button(page, '核对引用 街景-2.png')).toBeVisible()
      await expect(button(page, '核对引用 街景-1.png')).toHaveCount(0)
      await noClipping(page)
      await snap(page, 'photo-reference')
      await ask('只看这一张，树在左边吗？', 10)
      expectPhotos(10, [1])
      expect(JSON.stringify(provider.calls[10])).not.toContain('AC385')
    },
  )
}

test('手机重开后能预览和发送已保存的大照片，文本不必再输', async ({ page, host, provider }) => {
  await page.setViewportSize({ width: 360, height: 720 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url, '看图', 'responses')
  const base = (await samples(page))[0]
  const large = { ...base, buffer: Buffer.concat([base.buffer, Buffer.alloc(2 * 1024 * 1024)]) }
  const choose = page.waitForEvent('filechooser')
  await button(page, '添加附件').click()
  await (await choose).setFiles([large])
  await button(page, '换模型').click()
  await dialog(page)
    .getByRole('button', { name: /长名称用于/ })
    .click()
  await expect(page.getByText('当前模型看不到图片')).toHaveCount(0)
  const saved = page.waitForResponse((r) => {
    if (!r.url().endsWith('/api') || !r.ok()) return false
    const req = r.request().postDataJSON()
    return req.op === 'save_draft' && req.draft.text === '能看到这张图吗'
  })
  await field(page).fill('能看到这张图吗')
  await saved
  await page.reload()
  await expect(field(page)).toHaveValue('能看到这张图吗')
  const preview = button(page, '预览 街景-1.png')
  await expect
    .poll(async () => preview.locator('img').evaluate((img: HTMLImageElement) => img.naturalWidth))
    .toBe(720)
  await button(page, '发送').click()
  await expect(page.locator('main .assistant .markup')).toBeVisible()
  expect(JSON.stringify(provider.calls[0])).toContain(
    'data:image/png;base64,' + large.buffer.subarray(0, 48).toString('base64'),
  )
})
