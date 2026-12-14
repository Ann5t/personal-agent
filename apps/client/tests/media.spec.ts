import { readFile } from 'node:fs/promises'
import { field } from './support'
import { crc32 } from 'node:zlib'
import {
  test,
  expect,
  visitWorkspace,
  setup,
  project,
  button,
  dialog,
  noClipping,
  snap,
} from './support'
import type { Page } from '@playwright/test'
function wave() {
  const samples = 96000 * 9
  const body = Buffer.alloc(44 + 2 * samples)
  body.write('RIFF')
  body.writeUInt32LE(body.length - 8, 4)
  body.write('WAVEfmt ', 8)
  body.writeUInt32LE(16, 16)
  body.writeUInt16LE(1, 20)
  body.writeUInt16LE(1, 22)
  body.writeUInt32LE(96000, 24)
  body.writeUInt32LE(192000, 28)
  body.writeUInt16LE(2, 32)
  body.writeUInt16LE(16, 34)
  body.write('data', 36)
  body.writeUInt32LE(body.length - 44, 40)
  return body
}

async function add(page: Page, name: string, buffer: Buffer) {
  await button(page, '项目资料').click()
  const chooser = page.waitForEvent('filechooser')
  await button(page, '上传资料').click()
  await (await chooser).setFiles({ name, buffer, mimeType: 'application/octet-stream' })
  await dialog(page).getByText(name, { exact: true }).click()
}
test('长录音可拖动，访问只限打开的那一份，不把应用凭据放到播放器链接', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 360, height: 760 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '录音样本')
  const ranges: number[] = []
  page.on('response', (r) => {
    if (r.url().includes('/play/') && !r.url().includes('/api/')) ranges.push(r.status())
  })
  const raw = wave()
  await add(page, '片段.wav', raw)
  const media = dialog(page).locator('audio')
  await expect(media).toBeVisible()
  await expect.poll(() => media.evaluate((n: HTMLAudioElement) => n.duration)).toBe(9)
  const url = await media.evaluate((n: HTMLAudioElement) => n.src)
  expect(url).not.toContain(host.url.split('#')[1])
  await media.evaluate((n: HTMLAudioElement) => {
    n.muted = true
    n.currentTime = 7
  })
  await expect.poll(() => media.evaluate((n: HTMLAudioElement) => n.currentTime)).toBeCloseTo(7, 1)
  expect(ranges).toContain(206)
  const r = await page.request.get(url, { headers: { Range: 'bytes=8-11' } })
  expect(r.status()).toBe(206)
  expect((await r.body()).toString()).toBe('WAVE')
  expect(
    (await page.request.get(url, { headers: { Origin: 'https://untrusted.example' } })).status(),
  ).toBe(403)
  await noClipping(page)
  await snap(page, 'wave')
  await button(page, '返回').click()
  await expect.poll(async () => (await page.request.get(url)).status()).toBe(404)
})

test('实测 WebM 媒体可播放，能取到正确画面尺寸', async ({ page, host, provider }) => {
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '录像样本')
  const raw = await page.evaluate(async () => {
    const canvas = document.createElement('canvas')
    canvas.width = 192
    canvas.height = 120
    const track = canvas.captureStream(12)
    const chunks: Blob[] = []
    const rec = new MediaRecorder(track, { mimeType: 'video/webm;codecs=vp8' })
    const end = new Promise<void>((resolve) => (rec.onstop = () => resolve()))
    rec.ondataavailable = (e) => chunks.push(e.data)
    rec.start()
    const ctx = canvas.getContext('2d')!
    for (let i = 0; i < 8; i++) {
      ctx.fillStyle = 'rgb(' + i * 30 + ', 90, 20)'
      ctx.fillRect(0, 0, 192, 120)
      await new Promise((resolve) => setTimeout(resolve, 90))
    }
    rec.stop()
    await end
    track.getTracks().forEach((t) => t.stop())
    return Array.from(new Uint8Array(await new Blob(chunks).arrayBuffer()))
  })
  await add(page, '录制.webm', Buffer.from(raw))
  const media = dialog(page).locator('video')
  await expect(media).toBeVisible()
  await expect
    .poll(() => media.evaluate((v: HTMLVideoElement) => [v.videoWidth, v.videoHeight]))
    .toEqual([192, 120])
  await media.evaluate(async (v: HTMLVideoElement) => {
    v.muted = true
    await v.play()
  })
  await expect.poll(() => media.evaluate((v: HTMLVideoElement) => v.currentTime)).toBeGreaterThan(0)
  await button(page, '引用当前画面').click()
  await expect(page.getByRole('button', { name: /预览 录制.webm-.*秒.jpg/ })).toBeVisible()
  expect(provider.calls).toHaveLength(0)
})
test('未知二进制格式不假设是纯文本，可按指定偏移查看文件末尾', async ({ page, host, provider }) => {
  await page.setViewportSize({ width: 320, height: 620 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '采集卡')
  await add(page, '采集结果.usrbin', Buffer.concat([Buffer.alloc(1050000), Buffer.from('PMX9')]))
  await dialog(page).getByText('查看原始字节', { exact: true }).click()
  await page.getByLabel('起始字节').fill('1050000')
  await button(page, '跳转').click()
  await expect(dialog(page).locator('.hex-raw')).toContainText('50 4d 58 39')
  await expect(button(page, '下一段')).toBeDisabled()
  await noClipping(page)
})

function zip(entries: [string, Buffer][]) {
  const body: Buffer[] = [],
    cd: Buffer[] = []
  let cursor = 0
  for (const [name, data] of entries) {
    const file = Buffer.from(name)
    const entry = Buffer.alloc(30)
    entry.writeUInt32LE(0x04034b50, 0)
    entry.writeUInt16LE(20, 4)
    entry.writeUInt16LE(0x800, 6)
    entry.writeUInt32LE(crc32(data), 14)
    entry.writeUInt32LE(data.length, 18)
    entry.writeUInt32LE(data.length, 22)
    entry.writeUInt16LE(file.length, 26)
    body.push(entry, file, data)
    const item = Buffer.alloc(46)
    item.writeUInt32LE(0x02014b50, 0)
    item.writeUInt16LE(20, 4)
    entry.copy(item, 6, 4)
    item.writeUInt32LE(cursor, 42)
    cd.push(item, file)
    cursor += entry.length + file.length + data.length
  }
  const directory = Buffer.concat(cd)
  const end = Buffer.alloc(22)
  end.writeUInt32LE(0x06054b50, 0)
  end.writeUInt16LE(entries.length, 8)
  end.writeUInt16LE(entries.length, 10)
  end.writeUInt32LE(directory.length, 12)
  end.writeUInt32LE(cursor, 16)
  return Buffer.concat([...body, directory, end])
}
test('手机查看压缩包中的源程序和插图，逐层返回，不能访问包外路径', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 345, height: 723 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '解压预览')
  const photo = await page.evaluate(() => {
    const canvas = document.createElement('canvas')
    canvas.getContext('2d')!.fillRect(1, 1, 6, 7)
    return canvas.toDataURL().split(',')[1]
  })
  await add(
    page,
    '实验.zip',
    zip([
      ['../不可见.txt', Buffer.from('ng')],
      ['演示/src/lib.rs', Buffer.from('fn main(){ let count=29_i32; }')],
      ['演示/assets/曲线.png', Buffer.from(photo, 'base64')],
    ]),
  )
  const popup = dialog(page)
  await expect(popup).not.toContainText('不可见')
  await popup.getByText('演示/src/lib.rs').click()
  await expect(popup).toContainText('29_i32')
  await page.keyboard.press('Escape')
  await popup.getByText('演示/assets/曲线.png').click()
  const decoded = popup.getByRole('img', { name: '演示/assets/曲线.png' })
  await expect
    .poll(() => decoded.evaluate((el: HTMLImageElement) => [el.naturalWidth, el.naturalHeight]))
    .toEqual([300, 150])
  await button(page, '返回目录').click()
  await expect(popup.getByText('演示/src/lib.rs')).toBeVisible()
  await noClipping(page)
  await snap(page, 'archive-files')
  await button(page, '返回').click()
  await expect(popup).toContainText('项目资料')
})
test('压缩包只记得内容也能找，从跨段匹配跳到原始文件并返回', async ({ host, provider, page }) => {
  await page.setViewportSize({ width: 320, height: 640 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '定位一条数据')
  await add(
    page,
    '测量记录.zip',
    zip([
      [
        '2026/表格/原始记录.tsv',
        Buffer.from('x'.repeat(1024 * 1024 - 4) + '分辨率735nm\n下行数据1201\n'),
      ],
      ['../不应被读取.txt', Buffer.from('分辨率735nm')],
      ['补充.txt', Buffer.from('备注')],
    ]),
  )
  const popup = dialog(page)
  await popup.getByLabel('搜索目录内的文件').fill('分辨率735')
  await button(page, '正文').click()
  await expect(popup.locator('.entry-sample')).toHaveCount(1)
  await expect(popup.locator('.entry-sample')).toContainText('分辨率735nm')
  await noClipping(page)
  await snap(page, 'folder-contents')
  await popup.getByText('2026/表格/原始记录.tsv').click()
  await expect(popup.locator('mark')).toHaveText('分辨率735')
  await expect(popup.locator('.preview-text')).toContainText('下行数据1201')
  await expect(popup.locator('mark')).toBeInViewport()
  await page.keyboard.press('Escape')
  await expect(popup.locator('.entry-sample')).toHaveCount(1)
  await expect(popup.getByLabel('搜索目录内的文件')).toHaveValue('分辨率735')
  await expect(button(page, '正文')).toHaveAttribute('aria-pressed', 'true')
  await button(page, '文件名').click()
  await popup.getByLabel('搜索目录内的文件').fill('补充')
  await expect(popup.getByText('补充.txt')).toBeVisible()
  await noClipping(page)
  expect(provider.calls).toHaveLength(0)
})

test('不认识的后缀仍能阅读五十万字以后的中文，向前返回', async ({ page, host, provider }) => {
  await page.setViewportSize({ width: 360, height: 680 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '原始输出')
  const beginning = '原始数值\n' + '中文记录\n'.repeat(110000)
  await add(page, '原始数据.measure-stash', Buffer.from(beginning + '全部结论 UY153'))
  const popup = dialog(page)
  await expect(popup.locator('.preview-text')).toContainText('原始数值')
  await popup.getByText('按字节定位').click()
  await popup.getByLabel('正文位置').fill(String(Buffer.byteLength(beginning)))
  await button(page, '跳转').click()
  await expect(popup).toContainText('全部结论 UY153')
  await noClipping(page)
  await button(page, '上一段').first().click()
  await expect(popup.locator('.preview-text')).toContainText('原始数值')
})

test('本机转写结果可引用，在发送前留在草稿中', async ({ host, provider, page }) => {
  test.skip(!process.env.PA_AUDIO_TEST, '需要本机转写测试组件')
  await page.setViewportSize({ width: 360, height: 700 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '会议录音')
  await field(page).fill('留在本地')
  await add(page, '课堂示例.wav', await readFile(process.env.PA_AUDIO_TEST!))
  await button(page, '转写接下来 30 秒').click()
  await expect(dialog(page)).toContainText('735', { timeout: 30000 })
  await noClipping(page)
  await snap(page, 'speech')
  await button(page, '引用转写').click()
  await expect(field(page)).toHaveValue(/留在本地[\s\S]+735/)
  expect(provider.calls).toHaveLength(0)
})
