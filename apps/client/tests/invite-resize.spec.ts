import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { QRCodeSVG } from 'qrcode.react'
import { test, expect, button } from './support'

// No real enrollment. Fixed text exercises different module layouts, and
// the request is intercepted before the desktop app sees any input.
function fixture(seed: number) {
  let x = seed + 4321
  const payload = Array.from({ length: 392 + 4 * (seed % 35) }, () => {
    x = (Math.imul(1664525, x) + 1013904223) >>> 0
    return 'abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_'[x >>> 26]
  }).join('')
  return 'PA1|127.0.0.1:12345|' + payload + 'image|' + 'test'.repeat(10) + 'img'
}

test('从缩小到非整数像素的截图中读出完整的邀请', async ({ page, peer }) => {
  await page.goto(peer.url)
  const submitted: string[] = []
  await page.route('**/api/devices', async (route) => {
    const body = route.request().postDataJSON()
    if (body.op !== 'join') return route.continue()
    submitted.push(body.code)
    await route.fulfill({ status: 422, json: { error: '拦截测试 ' + submitted.length } })
  })
  await button(page, '连接电脑或服务器').click()
  await page.getByLabel('本机名称').fill('测试手机')
  for (const [seed, size] of [
    [31, 220],
    [61, 262],
    [97, 220],
  ]) {
    const value = fixture(seed)
    const svg = renderToStaticMarkup(
      createElement(QRCodeSVG, {
        value,
        size,
        level: 'M',
        marginSize: 4,
        bgColor: '#ffffff',
        fgColor: '#102120',
        xmlns: 'http://www.w3.org/2000/svg',
      }),
    )
    const png = await page.evaluate(
      async ({ svg, seed, size }) => {
        const image = new Image()
        image.src = 'data:image/svg+xml;charset=utf8,' + encodeURIComponent(svg)
        await image.decode()
        const canvas = () => {
          const c = document.createElement('canvas')
          c.width = c.height = size
          return c.getContext('2d')!
        }
        const original = canvas(),
          scaled = canvas()
        original.drawImage(image, 0, 0)
        scaled.fillStyle = 'white'
        scaled.fillRect(0, 0, size, size)
        scaled.drawImage(original.canvas, (seed % 3) * 0.4, (seed % 5) * 0.19, size - 1, size - 1)
        return scaled.canvas.toDataURL().split(',')[1]
      },
      { svg, seed, size },
    )
    const before = submitted.length
    const waiting = page.waitForEvent('filechooser')
    await button(page, '从图片识别').click()
    await (
      await waiting
    ).setFiles({ name: '测试.png', mimeType: 'image/png', buffer: Buffer.from(png, 'base64') })
    await expect(page.getByRole('alert')).toContainText('拦截测试 ' + (before + 1))
    expect(submitted[before]).toBe(value)
  }
})
