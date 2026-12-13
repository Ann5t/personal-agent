import { visitWorkspace } from './support'
import { type Page } from '@playwright/test'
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

// Simulate only the OS-to-WebView handoff. Real drafts go through the packaged local service.
async function receive(page: Page, text: string, count = 0) {
  await page.evaluate(
    ({ text, count }) => window.receiveShare?.({ id: crypto.randomUUID(), text, count }),
    { text, count },
  )
  await expect(page.getByRole('heading', { name: '收到分享' })).toBeVisible()
}
const place = (page: Page) => button(page, '放入草稿').click()
const destination = (page: Page) => page.getByRole('combobox', { name: '放到哪里' })

test('安卓分享链接，先返回，改选项目后保留两处草稿，链接未被访问或发送', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 320, height: 604 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '春季摄影')
  await field(page).fill('先挑黄昏的照片')
  await project(page, '路线')
  await field(page).fill('周末出发')
  let accessed = 0
  await page.route('https://example.org/**', async (route) => {
    accessed++
    await route.abort()
  })
  const value = 'https://example.org/film/' + 'A'.repeat(211)
  await receive(page, value)
  await expect(destination(page).locator('option:checked')).toHaveText('路线')
  await noClipping(page)
  await page.keyboard.press('Escape')
  await expect(dialog(page)).toHaveCount(0)
  await expect(field(page)).toHaveValue('周末出发')
  await receive(page, value)
  await destination(page).selectOption({ label: '春季摄影' })
  await place(page)
  await expect(field(page)).toHaveValue('先挑黄昏的照片\n' + value)
  await expect(page.locator('main .title')).toHaveText('春季摄影')
  await nav(page)
  await button(page, '路线').click()
  await expect(field(page)).toHaveValue('周末出发')
  expect(provider.calls).toHaveLength(0)
  expect(accessed).toBe(0)
})

test('安卓分享多文件到未打开项目，重启后仍能添加说明和逐份移除', async ({ page, host }) => {
  await page.setViewportSize({ width: 390, height: 790 })
  await visitWorkspace(page, host.url)
  await project(page, '图书交换')
  await field(page).fill('周五下午')
  await expect
    .poll(async () =>
      page.evaluate(async () => {
        const token = sessionStorage.getItem('local-session')
        const cmd = async (body: unknown) =>
          await (
            await fetch('/api', {
              method: 'POST',
              headers: { authorization: 'Bearer ' + token, 'Content-Type': 'application/json' },
              body: JSON.stringify(body),
            })
          ).json()
        return (await cmd({ op: 'draft', space: (await cmd({ op: 'overview' })).spaces[0].id }))
          .text
      }),
    )
    .toBe('周五下午')
  await page.reload()
  await expect(field(page)).toBeEditable()
  await receive(page, '先看看有没有重复的资料。', 2)
  await destination(page).selectOption({ label: '图书交换' })
  await snap(page, 'share-into-project')
  const files = page.waitForEvent('filechooser')
  await place(page)
  const picker = await files
  expect(picker.isMultiple()).toBe(true)
  await picker.setFiles([
    { name: '书单.txt', mimeType: 'text/plain', buffer: Buffer.from('阅读清单') },
    { name: '到场次序.csv', mimeType: 'text/csv', buffer: Buffer.from('序号,人数\n1,6\n2,2\n') },
  ])
  await expect(field(page)).toHaveValue('周五下午\n先看看有没有重复的资料。')
  await expect(button(page, '移除 到场次序.csv')).toBeInViewport({ ratio: 0.95 })
  await expect(button(page, '同时存入项目资料 书单.txt')).toHaveAttribute('aria-pressed', 'false')
  await page.goto('about:blank')
  await host.stop()
  await host.start()
  await visitWorkspace(page, host.url)
  await nav(page)
  await button(page, '图书交换').click()
  await expect(field(page)).toHaveValue('周五下午\n先看看有没有重复的资料。')
  await button(page, '移除 书单.txt').click()
  await expect(button(page, '移除 到场次序.csv')).toBeVisible()
  await expect(page.locator('article')).toHaveCount(0)
})

test('安卓分享不完整、超限或保存失败时留下原稿，再试只追加一次', async ({ page, host }) => {
  await visitWorkspace(page, host.url)
  await expect(field(page)).toBeEditable()
  await field(page).fill('开头')
  await receive(page, '要保留', 2)
  const files = page.waitForEvent('filechooser')
  await place(page)
  await (
    await files
  ).setFiles([{ name: '只收到一份.txt', mimeType: 'text/plain', buffer: Buffer.from('A') }])
  await expect(page.getByRole('alert')).toContainText('没有读到')
  await button(page, '取消').click()
  await expect(field(page)).toHaveValue('开头')
  await receive(page, '啊'.repeat(20000))
  await place(page)
  await expect(page.getByRole('alert')).toContainText('两万字')
  await button(page, '取消').click()
  await expect(field(page)).toHaveValue('开头')
  await receive(page, '结尾')
  let denied = false
  await page.route('**/api', async (route) => {
    const req = route.request().postDataJSON()
    if (!denied && req.op === 'save_draft' && req.draft.text.includes('结尾')) {
      denied = true
      await route.fulfill({ status: 400, json: { error: '空间不足' } })
    } else await route.continue()
  })
  await place(page)
  await expect(page.getByRole('alert')).toHaveText('空间不足')
  await expect(page.locator('textarea')).toHaveValue('开头')
  await place(page)
  await expect(field(page)).toHaveValue('开头\n结尾')
  await expect(page.locator('.attachment')).toHaveCount(0)
})

test('同名项目只在需要时显示更新时间，归档对话不能作为分享目标', async ({ page, host }) => {
  await page.route('**/api', async (route) => {
    if (route.request().postDataJSON().op !== 'overview') return route.continue()
    const response = await route.fetch()
    const body = await response.json()
    body.spaces = [
      { title: '书单', kind: 'project', updated: 1733583000000, id: 'a' },
      { title: '书单', kind: 'project', updated: 1733554450000, id: 'b' },
      { title: '演出', kind: 'project', updated: 1733554450000, id: 'c' },
      { title: '结束', kind: 'chat', archived: true, id: 'd' },
      { title: '已移入', kind: 'chat', parent: 'a', id: 'e' },
    ]
    await route.fulfill({ response, json: body })
  })
  await visitWorkspace(page, host.url)
  await expect(field(page)).toBeEditable()
  await receive(page, '明天开始')
  const options = await destination(page).locator('option').allTextContents()
  expect(options).toHaveLength(4)
  expect(options[1]).toMatch(/^书单 · /)
  expect(options[2]).not.toEqual(options[1])
  expect(options[3]).toBe('演出')
  await button(page, '取消').click()
  await expect(field(page)).toHaveValue('')
})
