import { test, expect, field, button, dialog, visitWorkspace, snap, noClipping } from './support'
import { touch, swipe } from './touch'
import type { Page } from '@playwright/test'
import type { Space } from '../src/schema'

test.use({ viewport: { width: 360, height: 790 }, hasTouch: true, isMobile: true })

async function fixture(page: Page, url: string, extra = 0) {
  const [origin, token] = url.split('#')
  const api = async (data: object) => {
    const response = await page.request.post(origin + 'api', {
      headers: { Authorization: 'Bearer ' + token },
      data,
    })
    expect(response.ok()).toBeTruthy()
    return response.json()
  }
  const create = (kind: string, title: string): Promise<Space> => api({ op: 'create', kind, title })
  const a = await create('project', '甲项目')
  const b = await create('project', '乙项目')
  const notes: Space[] = []
  for (let i = 0; i < extra; i++) notes.push(await create('chat', '读书记录 ' + i))
  const chat = await create('chat', '待整理的笔记')
  const other = await create('chat', '不改动这条')
  const read = async (item = chat): Promise<Space> =>
    (await api({ op: 'overview' })).spaces.find((s: Space) => s.id === item.id)
  await visitWorkspace(page, url)
  await field(page).fill('未发出的想法')
  await button(page, '打开导航').tap()
  await expect(button(page, chat.title)).toBeInViewport()
  return { a, b, chat, other, read, notes }
}

test('长按拖至项目，在侧栏展开再换项目、移回独立对话', async ({ page, host }) => {
  const { a, b, chat, other, read } = await fixture(page, host.url)
  const row = button(page, chat.title)
  await touch(page, row, button(page, a.title), true, false, async () => {
    expect((await read()).parent).toBeNull()
    await expect(page.locator('.drop-target')).toContainText(a.title)
    await snap(page, 'drag-to-project')
  })
  await expect.poll(async () => (await read()).parent).toBe(a.id)
  await expect(button(page, '收起甲项目的对话')).toBeVisible()
  await button(page, '收起甲项目的对话').tap()
  await expect(row).toHaveCount(0)
  await button(page, '展开甲项目的对话').tap()
  await touch(page, row, button(page, b.title), true)
  await expect.poll(async () => (await read()).parent).toBe(b.id)
  await expect(button(page, '收起乙项目的对话')).toBeVisible()
  await touch(page, row, dialog(page).getByText('独立对话', { exact: true }), true)
  await expect.poll(async () => (await read()).parent).toBeNull()
  await expect(button(page, '收起乙项目的对话')).toHaveCount(0)
  expect((await read(other)).revision).toBe(other.revision)
  await noClipping(page)
  await button(page, '关闭导航').tap()
  await expect(field(page)).toHaveValue('未发出的想法')
})

test('右滑只露出归档，回退先收起，点归档才执行，可恢复', async ({ page, host }) => {
  await page.setViewportSize({ width: 320, height: 720 })
  const { chat, other, read } = await fixture(page, host.url)
  const row = button(page, chat.title)
  await swipe(page, row, 100)
  await expect(button(page, '归档')).toBeInViewport()
  await noClipping(page)
  await snap(page, 'swipe-archive')
  expect((await read()).archived).toBe(false)
  expect(await page.evaluate(() => window.agentBack?.())).toBe(true)
  await expect(button(page, '归档')).toHaveCount(0)
  await expect(row).toBeVisible()
  await swipe(page, row, 95)
  await expect(button(page, '归档')).toBeVisible()
  await swipe(page, row, -80)
  await expect(button(page, '归档')).toHaveCount(0)
  await expect(row).toBeVisible()
  await swipe(page, row, 90)
  await button(page, '归档').tap()
  await expect(row).toHaveCount(0)
  expect((await read()).archived).toBe(true)
  expect((await read(other)).archived).toBe(false)
  await button(page, '已归档').tap()
  await expect(dialog(page)).toContainText(chat.title)
  await dialog(page).getByRole('button', { name: /恢复/ }).tap()
  await expect.poll(async () => (await read()).archived).toBe(false)
})

test('从长列表底部拖到上缘自动滚动，能放到原来不在屏幕上的项目', async ({ page, host }) => {
  await page.setViewportSize({ width: 320, height: 610 })
  const { read, a, notes } = await fixture(page, host.url, 23)
  const row = button(page, notes[0].title)
  const list = dialog(page).locator('.nav-list')
  await row.scrollIntoViewIfNeeded()
  await expect(row).toBeInViewport()
  const project = button(page, a.title)
  await expect(project).not.toBeInViewport()
  const bounds = await list.boundingBox()
  await touch(
    page,
    row,
    { x: 130, y: bounds!.y + 3 },
    true,
    false,
    async () => {
      await expect.poll(() => list.evaluate((e) => e.scrollTop)).toBe(0)
      await expect(project).toBeInViewport()
    },
    project,
  )
  await expect.poll(async () => (await read(notes[0])).parent).toBe(a.id)
  expect((await read()).parent).toBeNull()
  await expect(page.locator('.chat-drag-preview')).toHaveCount(0)
})

test('纵向滚动、取消拖动和松手在空白处都不改归属', async ({ page, host }) => {
  const { chat, read, a } = await fixture(page, host.url, 18)
  const row = button(page, chat.title)
  await touch(page, row, button(page, a.title), true, true)
  await expect(page.locator('.chat-drag-preview')).toHaveCount(0)
  await touch(page, row, { x: 345, y: 90 }, true)
  await expect(row).toBeVisible()
  await swipe(page, row, 6, -145)
  await expect
    .poll(() =>
      dialog(page)
        .locator('.nav-list')
        .evaluate((n) => n.scrollTop),
    )
    .toBeGreaterThan(30)
  await expect(button(page, '归档')).toHaveCount(0)
  expect((await read()).revision).toBe(chat.revision)
})

test('左滑可以选移动，长按原地松开显示操作，点操作前不改已有内容', async ({ page, host }) => {
  const { read, a, chat } = await fixture(page, host.url)
  const row = button(page, chat.title)
  await swipe(page, row, -110, 0)
  await expect(button(page, '移动')).toBeVisible()
  await expect(button(page, '归档')).toBeVisible()
  await snap(page, 'left-menu')
  await button(page, '移动').tap()
  await dialog(page).last().getByRole('button', { name: a.title, exact: true }).tap()
  expect((await read()).parent).toBe(a.id)
  await button(page, '打开导航').tap()
  await button(page, '展开甲项目的对话').tap()
  await touch(page, row, row, true)
  await expect(button(page, '置顶')).toBeVisible()
  expect((await read()).archived).toBe(false)
  await button(page, '置顶').tap()
  expect((await read()).pinned).toBe(true)
})
