import { expect, type Page, type Locator } from '@playwright/test'

async function center(item: Locator) {
  const box = await item.boundingBox()
  if (!box) throw Error('missing touch target')
  return { x: box.x + box.width / 2, y: box.y + box.height / 2 }
}

type Point = { x: number; y: number }
export async function touch(
  page: Page,
  from: Locator,
  end: Point | Locator,
  hold = false,
  cancel = false,
  beforeRelease?: () => Promise<void>,
  finish?: Locator,
) {
  const client = await page.context().newCDPSession(page)
  const start = await center(from)
  const to = 'x' in end ? end : await center(end)
  try {
    await client.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [start] })
    if (hold) await expect(page.locator('.chat-drag-preview')).toBeVisible()
    for (let i = 1; i <= 8; i++) {
      await client.send('Input.dispatchTouchEvent', {
        type: 'touchMove',
        touchPoints: [
          {
            x: start.x + ((to.x - start.x) * i) / 8,
            y: start.y + ((to.y - start.y) * i) / 8,
          },
        ],
      })
    }
    if (beforeRelease) await beforeRelease()
    if (finish)
      await client.send('Input.dispatchTouchEvent', {
        type: 'touchMove',
        touchPoints: [await center(finish)],
      })
    await client.send('Input.dispatchTouchEvent', {
      type: cancel ? 'touchCancel' : 'touchEnd',
      touchPoints: [],
    })
  } finally {
    await client.detach()
  }
}
export async function swipe(page: Page, item: Locator, dx: number, dy = 2) {
  const { x, y } = await center(item)
  await touch(page, item, { x: x + dx, y: y + dy })
}
