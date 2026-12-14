import { nonWorkspaceTools } from './support'
import { visitWorkspace } from './support'
import {
  test,
  expect,
  nav,
  field,
  button,
  setup,
  dialog,
  noClipping,
  snap,
  project,
} from './support'
import type { Page } from '@playwright/test'
import { searchTerms } from '../src/search-terms'

test.beforeEach(async ({ page }) => {
  page.setDefaultTimeout(5000)
})
const picker = '选择本条消息的模型和联网'
const terms = '图书馆暑期几点开门'
test('自动选取公开检索词，不把私人前言、附件说明、账号或排版要求当成检索词', () => {
  expect(searchTerms('今天的 AI 资讯，按时间排序，附上链接')).toBe('今天的 AI 资讯')
  expect(searchTerms('查原文，' + terms)).toBe(terms)
  expect(searchTerms('搜狗输入法')).toBe('搜狗输入法')
  expect(searchTerms('查理和巧克力工厂')).toBe('查理和巧克力工厂')
  expect(searchTerms('我的姓名是小明。请帮我搜索一下：开放时间？')).toBe('开放时间')
  for (const text of [
    '请搜索',
    '查原文，附上链接',
    '看附件，回答我的问题',
    '搜索，账号 21883',
    '请查 abc@example.org',
    '密码：不能外发',
    '请搜索 C:\\private\\data.csv',
    '搜 ' + 'a'.repeat(500),
  ]) {
    expect(searchTerms(text)).toBe('')
  }
})
async function add(page: Page, url: string, code: string, title: string) {
  await button(page, '接入搜索来源').click()
  await page.getByRole('combobox', { name: '搜索服务' }).selectOption('searxng', { timeout: 3400 })
  await page.getByLabel('显示名称').fill(title)
  await page.getByLabel('服务地址').fill(url + '/engine' + code)
  await button(page, '保存').click()
  await expect(dialog(page)).toContainText(title)
}
async function full(page: Page, url: string) {
  await nav(page)
  await button(page, '设置').click()
  await dialog(page).getByRole('button', { name: '搜索', exact: true }).click()
  await noClipping(page)
  await add(page, url, 'A', '校内公开网')
  await add(page, url, 'B', '地区文献')
  await add(page, url, 'C', '书目索引')
  await button(page, '关闭').click()
}
test('公开网页只在手动选择并保存后使用指定的域名解析服务', async ({ page, host, provider }) => {
  await page.setViewportSize({ width: 360, height: 780 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  const open = async () => {
    await nav(page)
    await button(page, '设置').click()
    await dialog(page).getByRole('button', { name: '搜索', exact: true }).click()
    await page.getByText('公开网页与附件', { exact: true }).click()
  }
  const select = page.getByLabel('域名解析方式')
  await open()
  await expect(select).toHaveValue('system')
  await select.selectOption('cloudflare')
  await expect(dialog(page)).toContainText('不发送问题')
  await noClipping(page)
  await button(page, '关闭').click()
  await open()
  await expect(select).toHaveValue('system')
  await select.selectOption('google')
  await button(page, '保存解析设置').click()
  await expect(button(page, '保存解析设置')).toHaveCount(0)
  await button(page, '关闭').click()
  await open()
  await expect(select).toHaveValue('google')
})
test('直接说多查几家，只发公开问题，下一轮恢复原来的模式', async ({ page, host, provider }) => {
  await page.setViewportSize({ width: 360, height: 800 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await full(page, provider.url)
  await expect(button(page, picker)).toContainText('不联网')
  await field(page).fill('我的学号是 207744001。请多查几家，搜索' + terms)
  await button(page, '发送').click()
  await expect(page.locator('main article.assistant .markup')).toBeVisible()
  expect(provider.lookups).toHaveLength(3)
  expect(provider.lookups.every((x) => x.q === terms)).toBeTruthy()
  expect(JSON.stringify(provider.calls[0].tools)).toContain('open_page')
  await expect(button(page, picker)).toContainText('不联网')
  await field(page).fill('不用多查几家，就看上一条')
  await button(page, '发送').click()
  await expect(page.locator('main article.assistant .markup')).toHaveCount(2)
  expect(provider.lookups).toHaveLength(3)
  expect(JSON.stringify(provider.calls[1].tools)).not.toContain('open_page')
})
test('已开启多源搜索时禁止把签名网址或内部链接提交给搜索服务', async ({ page, host, provider }) => {
  await page.setViewportSize({ width: 380, height: 770 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await full(page, provider.url)
  await button(page, picker).click()
  await button(page, '多源搜索').click()
  await button(page, '关闭选择').click()
  for (const url of ['https://127.0.0.1/home', 'https://file.example.org/path?token=not-public']) {
    await field(page).fill('请打开这个链接 ' + url)
    await button(page, '发送').click()
    await expect(page.getByRole('alert')).toContainText('公开 HTTPS 原文')
    await expect(field(page)).toHaveValue('请打开这个链接 ' + url)
  }
  expect(provider.lookups.length + provider.calls.length).toBe(0)
})
test('手机多源搜索只点一次发送，直接进入对话', async ({ page, host, provider }) => {
  await page.setViewportSize({ width: 380, height: 840 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await full(page, provider.url)
  await field(page).fill('搜索今日ai咨询')
  await button(page, picker).click()
  await button(page, '多源搜索').click()
  await button(page, '关闭选择').click()
  expect(provider.lookups).toHaveLength(0)
  await button(page, '发送').click()
  await expect(dialog(page)).toHaveCount(0)
  await expect(page.locator('article.user')).toHaveText('搜索今日ai咨询')
  await expect(page.locator('main article.assistant .markup')).toBeVisible()
  expect(provider.lookups).toHaveLength(3)
  expect(provider.lookups.every((lookup) => lookup.q === '今日ai咨询')).toBeTruthy()
  expect(provider.calls).toHaveLength(1)
  expect(JSON.stringify(provider.calls[0])).toContain('搜索今日ai咨询')
  await noClipping(page)
  await snap(page, 'one-tap-search')
})
test('提取当前问题的公开部分，超时后只补查失败的一家', async ({ page, host, provider }) => {
  test.setTimeout(45000)
  await page.setViewportSize({ width: 320, height: 675 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await full(page, provider.url)
  const privateText = '我的学号是 203942001，请查图书馆暑期几点开门。'
  await field(page).fill(privateText)
  await button(page, picker).click()
  await expect(button(page, '模型联网')).toBeDisabled()
  await button(page, '多源搜索').click()
  await expect(page.getByRole('checkbox', { name: '书目索引' })).toBeChecked()
  await noClipping(page)
  await snap(page, 'narrow-web-choice')
  await page.keyboard.press('Escape')
  const secret = '我的学号是 203942001'
  await field(page).fill(secret)
  await button(page, '发送').click()
  await expect(dialog(page)).toHaveCount(0)
  await expect(page.getByRole('alert')).toContainText('没有提取到可公开的检索词')
  await expect(field(page)).toHaveValue(secret)
  expect(provider.calls.length + provider.lookups.length).toEqual(0)
  await field(page).fill(privateText)
  await button(page, '发送').click()
  await expect(dialog(page)).toHaveCount(0)
  await noClipping(page)
  await expect(page.locator('main article.assistant')).toContainText('七点')
  expect(JSON.stringify(provider.calls[0])).toContain(privateText)
  await page.getByRole('button', { name: /查看依据/ }).click()
  await expect(dialog(page)).toContainText('已查 2 家 · 3 篇原文')
  await expect(dialog(page)).not.toContainText('private-server-error')
  expect(provider.lookups).toHaveLength(3)
  expect(JSON.stringify(provider.calls)).toContain('七点到九点开放')
  expect(nonWorkspaceTools(provider.calls[0])).toEqual([])
  await button(page, '补查 地区文献').click()
  await expect(dialog(page)).toContainText('已查 3 家 · 3 篇原文')
  await expect(dialog(page)).toContainText('校内公开网 · 地区文献')
  await expect(dialog(page).getByRole('link')).toHaveCount(3)
  await noClipping(page)
  await snap(page, 'web-merged')
  await page.keyboard.press('Escape')
  await page.getByText('补查结果 · 2 篇', { exact: true }).click()
  await expect(page.locator('article.assistant .supplement a')).toHaveCount(2)
  await noClipping(page)
  await field(page).fill('多查几家')
  await button(page, '发送').click()
  await expect(page.locator('article.assistant')).toHaveCount(2)
  await expect.poll(() => provider.calls.length).toBe(2)
  expect(provider.lookups.every((hit) => hit.q === terms)).toBeTruthy()
  expect(provider.lookups.map((x) => x.source).sort()).toEqual([
    'engineA',
    'engineB',
    'engineB',
    'engineC',
  ])
  expect(nonWorkspaceTools(provider.calls[1])).toEqual([])
  expect(JSON.stringify(provider.calls[1])).toContain('补查的外部资料')
})
test('原文引用紧跟正文，模型联网和独立搜索共用一次发送', async ({ page, host, provider }) => {
  await page.setViewportSize({ width: 1210, height: 825 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url, '我的阅读服务', 'responses')
  await nav(page)
  await button(page, '设置').click()
  await dialog(page).getByRole('button', { name: '搜索', exact: true }).click()
  await add(page, provider.url, 'A', '公开索引')
  await button(page, '关闭').click()
  await button(page, picker).click()
  await button(page, '多源搜索').click()
  await expect(dialog(page)).toContainText('模型联网和以下来源')
  await page.keyboard.press('Escape')
  await field(page).fill('查原文，图书馆暑期几点开门')
  await field(page).press('Enter')
  await expect(dialog(page)).toHaveCount(0)
  await expect(page.getByRole('link', { name: '原文 开放公告' })).toHaveAttribute(
    'href',
    /library\.example\.org\/a/,
  )
  await button(page, '查看依据').click()
  await expect(dialog(page)).toContainText('已查 2 家 · 2 篇原文')
  await expect(dialog(page).getByRole('link')).toHaveCount(2)
  await noClipping(page)
  await snap(page, 'desktop-inline-source')
  expect(provider.lookups).toHaveLength(1)
  expect(provider.lookups[0].q).toBe(terms)
  expect(provider.calls).toHaveLength(1)
  expect(nonWorkspaceTools(provider.calls[0])).toEqual([{ type: 'web_search' }])
})
test('从消息旁首次接入独立搜索，键盘弹出时直接发送', async ({ page, host, provider }) => {
  await page.setViewportSize({ width: 390, height: 803 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await field(page).fill('查一下开放时间')
  await button(page, picker).click()
  await button(page, '多源搜索').click()
  await expect(dialog(page)).toContainText('接入搜索来源')
  await page.keyboard.press('Escape')
  await expect(button(page, '不联网')).toHaveAttribute('aria-pressed', 'true')
  await button(page, '多源搜索').click()
  await page.getByRole('combobox', { name: '搜索服务' }).selectOption('searxng')
  await page.getByLabel('显示名称').fill('书目搜索')
  await page.getByLabel('服务地址').fill(provider.url + '/engineA')
  await button(page, '保存').click()
  await expect(page.getByRole('checkbox', { name: '书目搜索' })).toBeChecked()
  await page.keyboard.press('Escape')
  await page.setViewportSize({ width: 390, height: 365 })
  await expect(button(page, '发送')).toBeInViewport()
  await button(page, '发送').click()
  await expect(dialog(page)).toHaveCount(0)
  await page.setViewportSize({ width: 390, height: 803 })
  await expect(button(page, '查看依据')).toBeVisible()
  expect(provider.lookups).toEqual([{ source: 'engineA', q: '开放时间' }])
  await button(page, picker).click()
  await expect(button(page, '不联网')).toHaveAttribute('aria-pressed', 'true')
})

test('多源搜索中也可只发附件，追问不对外搜索，明确查询后恢复原选择', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 360, height: 760 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await full(page, provider.url)
  await project(page, '核对资料')
  await page.locator('main .title').click()
  await button(page, '项目默认模型与联网').click()
  await button(page, '多源搜索').click()
  await button(page, '保存').click()
  if (await dialog(page).isVisible()) await button(page, '关闭').last().click()
  await expect(button(page, picker)).toContainText('多源搜索')
  const pick = page.waitForEvent('filechooser')
  await button(page, '添加附件').click()
  await (
    await pick
  ).setFiles({
    name: '实习报告.xyz',
    buffer: Buffer.from('课堂编号 c435611'),
    mimeType: 'text/plain',
  })
  await button(page, '发送').click()
  const answers = page.locator('main .assistant .markup')
  await expect(answers).toHaveCount(1)
  expect(JSON.stringify(provider.calls[0])).toContain('c435611')
  await field(page).fill('继续看我前面发的这份文件')
  await button(page, '发送').click()
  await expect(answers).toHaveCount(2)
  expect(JSON.stringify(provider.calls[1])).toContain('c435611')
  expect(provider.lookups.length).toEqual(0)
  for (const [idx, question] of ['那要几点到？请简短回答。', '前边传过的文件还在吗？'].entries()) {
    await field(page).fill(question)
    await button(page, '发送').click()
    await expect(answers).toHaveCount(3 + idx)
    expect(JSON.stringify(provider.calls[2 + idx])).toContain('c435611')
    expect(provider.lookups).toHaveLength(0)
  }
  await field(page).fill('请搜索图书馆暑期几点开门')
  await button(page, '发送').click()
  await expect(answers).toHaveCount(5)
  expect(provider.lookups.length).toEqual(3)
  expect(provider.lookups.every((r) => r.q === terms)).toBe(true)
})

test('反复切换联网不扩大接收范围。重新打开时可直接调思考强度', async ({ page, host, provider }) => {
  await page.setViewportSize({ width: 320, height: 640 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await full(page, provider.url)
  await field(page).fill('查图书馆开放时间')
  await button(page, picker).click()
  await button(page, '多源搜索').click()
  await page.getByRole('checkbox', { name: '地区文献' }).uncheck()
  await button(page, '不联网').click()
  await expect(dialog(page).getByRole('checkbox', { name: '校内公开网' })).toHaveCount(0)
  await button(page, '多源搜索').click()
  await expect(page.getByRole('checkbox', { name: '地区文献' })).not.toBeChecked()
  await button(page, '关闭选择').click()
  await button(page, picker).click()
  const picked = dialog(page).getByRole('button', { name: /搜索来源.+2 家/ })
  await expect(picked).toBeInViewport()
  await expect(picked).toHaveAttribute('aria-expanded', 'false')
  await expect(dialog(page).getByRole('slider', { name: '思考强度' })).toBeInViewport({ ratio: 1 })
  await expect(button(page, '多源搜索')).toBeInViewport()
  await noClipping(page)
  await snap(page, 'search-picked')
  await picked.click()
  await expect(page.getByRole('checkbox', { name: '书目索引' })).toBeChecked()
  await expect(page.getByRole('checkbox', { name: '地区文献' })).not.toBeChecked()
  await button(page, '关闭选择').click()
  expect(provider.lookups).toHaveLength(0)
  await button(page, '发送').click()
  await expect(page.locator('article.assistant .markup')).toBeVisible()
  expect(provider.lookups.map((l) => l.source).sort()).toEqual(['engineA', 'engineC'])
})

test('手动点不联网，即使和默认一致也不让消息扩大本条权限', async ({ page, host, provider }) => {
  await page.setViewportSize({ width: 320, height: 640 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await full(page, provider.url)
  await field(page).fill('多查几家，图书馆几点开门')
  await button(page, picker).click()
  await expect(button(page, '不联网')).toHaveAttribute('aria-pressed', 'true')
  await button(page, '不联网').click()
  await expect(button(page, '恢复默认选择')).toBeVisible()
  await button(page, '关闭选择').click()
  await button(page, '发送').click()
  await expect(page.locator('article.assistant .markup')).toBeVisible()
  expect(provider.lookups).toEqual([])
  await field(page).fill('多查几家，图书馆几点开门')
  await button(page, '发送').click()
  await expect(page.locator('article.assistant .markup')).toHaveCount(2)
  expect(provider.lookups.map((l) => l.source).sort()).toEqual(['engineA', 'engineB', 'engineC'])
})
