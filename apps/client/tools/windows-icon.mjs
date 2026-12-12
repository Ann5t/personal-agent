// Render the shared vector mark into an ICO with 32-bit DIB frames for NSIS and Windows.
import { chromium } from '@playwright/test'
import { readFile, writeFile } from 'node:fs/promises'
const svg = await readFile(new URL('../public/mark.svg', import.meta.url))
const sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
const browser = await chromium.launch({ channel: 'msedge' })
const frames = []
try {
  const page = await browser.newPage()
  for (const size of sizes) {
    const pixels = await page.evaluate(
      async ([source, n]) => {
        const im = new Image()
        im.src = source
        await im.decode()
        const canvas = document.createElement('canvas')
        canvas.width = canvas.height = n
        const ctx = canvas.getContext('2d')
        ctx.drawImage(im, 0, 0, n, n)
        return Array.from(ctx.getImageData(0, 0, n, n).data)
      },
      ['data:image/svg+xml;base64,' + svg.toString('base64'), size],
    )
    const maskStride = Math.ceil(size / 32) * 4
    const frame = Buffer.alloc(40 + pixels.length + maskStride * size)
    frame.writeUInt32LE(40, 0)
    frame.writeUInt32LE(size, 4)
    frame.writeUInt32LE(size * 2, 8)
    frame.writeUInt16LE(1, 12)
    frame.writeUInt16LE(32, 14)
    frame.writeUInt32LE(pixels.length, 20)
    for (let y = 0; y < size; y++)
      for (let x = 0; x < size; x++) {
        const p = ((size - y - 1) * size + x) * 4
        const q = 40 + (y * size + x) * 4
        frame[q] = pixels[p + 2]
        frame[q + 1] = pixels[p + 1]
        frame[q + 2] = pixels[p]
        frame[q + 3] = pixels[p + 3]
        if (!pixels[p + 3]) frame[40 + pixels.length + maskStride * y + (x >> 3)] |= 128 >> (x % 8)
      }
    frames.push(frame)
  }
} finally {
  await browser.close()
}
const index = Buffer.alloc(6 + 16 * frames.length)
index.writeUInt16LE(1, 2)
index.writeUInt16LE(frames.length, 4)
let offset = index.length
for (const [i, frame] of frames.entries()) {
  const base = 6 + 16 * i
  index[base] = index[base + 1] = sizes[i] % 256
  index.writeUInt16LE(1, base + 4)
  index.writeUInt16LE(32, base + 6)
  index.writeUInt32LE(frame.length, base + 8)
  index.writeUInt32LE(offset, base + 12)
  offset += frame.length
}
await writeFile(new URL('../../hub/mark.ico', import.meta.url), Buffer.concat([index, ...frames]))
