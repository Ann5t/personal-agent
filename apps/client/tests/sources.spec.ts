import { createServer } from 'node:http'
import { once } from 'node:events'
import {
  test,
  expect,
  visitWorkspace,
  setup,
  dialog,
  field,
  nav,
  button,
  snap,
  noClipping,
} from './support'
import type { Page } from '@playwright/test'

async function sources(page: Page) {
  await nav(page)
  await button(page, '设置').click()
  await dialog(page).getByRole('button', { name: '搜索', exact: true }).click()
}

test('手机可单选 DuckDuckGo，复用 SearXNG 地址但不带走密钥或混入其他引擎', async ({
  page,
  host,
  provider,
}) => {
  const calls: { path: string; form: Record<string, string>; key: boolean }[] = []
  const mock = createServer(async (req, res) => {
    let body = ''
    for await (const chunk of req) body += chunk
    calls.push({
      path: req.url || '',
      form: Object.fromEntries(new URLSearchParams(body)),
      key: !!req.headers.authorization,
    })
    res.writeHead(200, { 'Content-Type': 'application/json' }).end(
      JSON.stringify({
        results: [
          { engine: 'other', title: '不属于此来源', url: 'https://other.example/' },
          {
            engine: 'duckduckgo',
            title: '图书馆公告',
            url: 'https://library.example/',
            content: '开馆',
          },
        ],
      }),
    )
  })
  mock.listen(0, '127.0.0.1')
  await once(mock, 'listening')
  try {
    const addr = mock.address()
    if (!addr || typeof addr === 'string') throw Error('port')
    const url = 'http://127.0.0.1:' + addr.port + '/instance'
    await page.setViewportSize({ width: 360, height: 720 })
    await visitWorkspace(page, host.url)
    await setup(page, provider.url)
    await sources(page)
    await button(page, '接入搜索来源').click()
    await page.getByRole('combobox', { name: '搜索服务' }).selectOption('searxng')
    await page.getByLabel('服务地址').fill(url + '/search')
    await page.getByLabel('搜索 API 密钥').fill('mock-only')
    await page.getByLabel('显示名称').fill('全实例')
    await button(page, '保存').click()
    await button(page, '接入搜索来源').click()
    await page.getByRole('combobox', { name: '搜索服务' }).selectOption('duckduckgo')
    await expect(page.getByLabel('SearXNG 实例地址')).toHaveValue(url)
    await expect(page.getByLabel('搜索 API 密钥')).toHaveValue('')
    await noClipping(page)
    await snap(page, 'duckduckgo')
    await button(page, '保存').click()
    await expect(dialog(page)).toContainText('DuckDuckGo')
    await button(page, '关闭').click()
    await field(page).fill('我的私人日程，请帮忙查下开馆时间')
    await button(page, '选择本条消息的模型和联网').click()
    await button(page, '多源搜索').click()
    await page.getByRole('checkbox', { name: '全实例' }).uncheck()
    await expect(page.getByRole('checkbox', { name: 'DuckDuckGo' })).toBeChecked()
    await button(page, '关闭选择').click()
    await button(page, '发送').click()
    await page.getByLabel('公开检索词').fill('开馆公告')
    await button(page, '搜索并发送').click()
    await button(page, '查看依据').click()
    await expect(dialog(page)).toContainText('图书馆公告')
    await expect(dialog(page)).not.toContainText('不属于此来源')
    expect(calls).toEqual([
      {
        path: '/instance/search',
        key: false,
        form: { q: '开馆公告', format: 'json', engines: 'duckduckgo' },
      },
    ])
  } finally {
    mock.closeAllConnections()
    mock.close()
  }
})

test('六个自定义搜索接口使用各自的协议，只收到确认的检索词', async ({ page, host, provider }) => {
  test.setTimeout(65000)
  const calls: { path: string; query: Record<string, unknown>; auth: string; method: string }[] = []
  const mock = createServer(async (req, res) => {
    let body = ''
    for await (const chunk of req) body += chunk
    const path = req.url || ''
    const source = path.split('/')[1]
    const query = JSON.parse(body)
    calls.push({
      path,
      query,
      auth: String(req.headers.authorization || req.headers['x-api-key']),
      method: req.method || '',
    })
    const row = {
      url: 'https://library.example.org/' + source,
      title: source + ' 通知',
      snippet: '开馆',
    }
    const out =
      source === 'firecrawl'
        ? { success: true, data: { web: [{ ...row, description: '开馆' }] } }
        : source === 'you_com'
          ? { results: { web: [{ ...row, snippets: ['开馆'] }] } }
          : source === 'exa'
            ? { results: [{ ...row, highlights: ['开馆'] }] }
            : source === 'bocha'
              ? {
                  code: 200,
                  data: {
                    webPages: { value: [{ url: row.url, name: row.title, summary: '开馆' }] },
                  },
                }
              : { results: [row] }
    res.writeHead(200, { 'Content-Type': 'application/json' }).end(JSON.stringify(out))
  })
  mock.listen(0, '127.0.0.1')
  await once(mock, 'listening')
  try {
    const addr = mock.address()
    if (!addr || typeof addr === 'string') throw Error('port')
    const url = 'http://127.0.0.1:' + addr.port
    await page.setViewportSize({ width: 360, height: 720 })
    await visitWorkspace(page, host.url)
    await setup(page, provider.url)
    await sources(page)
    for (const api of ['perplexity', 'exa', 'bocha', 'firecrawl', 'you_com', 'custom_search']) {
      await button(page, '接入搜索来源').click()
      const select = page.getByRole('combobox', { name: '搜索服务' })
      for (const s of [
        'Perplexity',
        'Exa',
        '博查',
        'You.com',
        'Firecrawl',
        'Tavily',
        'SearXNG',
        '自定义接入',
      ])
        await expect(select).toContainText(s)
      await select.selectOption('custom_search')
      await page.getByRole('combobox', { name: '兼容格式' }).selectOption(api)
      await page.getByLabel('显示名称').fill(api + ' 来源')
      await page.getByLabel('服务地址').fill(url + '/' + api)
      await page.getByLabel('搜索 API 密钥').fill('test-only-' + api)
      if (api === 'custom_search') await snap(page, 'search-json')
      await button(page, '保存').click()
      await expect(dialog(page)).toContainText(api + ' 来源')
    }
    await button(page, '关闭').click()
    await field(page).fill('仅我知道的内容。查图书馆时间')
    await button(page, '选择本条消息的模型和联网').click()
    await button(page, '多源搜索').click()
    await expect(dialog(page).locator('input[type=checkbox]:checked')).toHaveCount(6)
    await noClipping(page)
    await button(page, '关闭选择').click()
    await button(page, '发送').click()
    await page.getByLabel('公开检索词').fill('开馆公告')
    expect(calls).toHaveLength(0)
    await button(page, '搜索并发送').click()
    await button(page, '查看依据').click()
    await expect(dialog(page)).toContainText('已查 6 家 · 6 篇原文')
    expect(calls).toHaveLength(6)
    for (const call of calls) {
      const api = call.path.split('/')[1]
      expect(call.method).toBe('POST')
      expect(call.query.query).toBe('开馆公告')
      expect(JSON.stringify(call.query)).not.toContain('仅我知道')
      expect(call.path).toBe(
        '/' + api + (api === 'custom_search' ? '' : api === 'bocha' ? '/web-search' : '/search'),
      )
      expect(call.auth).toBe(
        (['exa', 'you_com'].includes(api) ? '' : 'Bearer ') + 'test-only-' + api,
      )
    }
  } finally {
    mock.closeAllConnections()
    mock.close()
  }
})

test('先接入 DeepSeek 搜索再选模型，共用服务而不把已保存的密钥发回客户端', async ({
  page,
  host,
  request,
}) => {
  await page.setViewportSize({ width: 360, height: 740 })
  await visitWorkspace(page, host.url)
  await sources(page)
  await button(page, '接入搜索来源').click()
  const fake = 'testing-placeholder-not-a-key'
  await page.getByLabel('搜索 API 密钥').fill(fake)
  await button(page, '保存').click()
  await expect(dialog(page)).toContainText('已可用于接入模型')
  await button(page, '模型').click()
  await dialog(page)
    .getByRole('button', { name: /已沿用搜索密钥/ })
    .click()
  await expect(page.getByPlaceholder('已沿用搜索密钥')).toHaveValue('')
  await button(page, '添加模型 ID').click()
  await page.getByPlaceholder('服务商提供的完整标识').fill('demo-test')
  await button(page, '保存').click()
  await expect(dialog(page)).toContainText('demo-test')
  const [base, token] = host.url.split('#')
  const response = await request.post(base + 'api', {
    headers: { Authorization: 'Bearer ' + token },
    data: { op: 'overview' },
  })
  const data = await response.json()
  expect(data.services).toHaveLength(1)
  expect(data.services[0]).toMatchObject({
    api: 'deepseek',
    has_key: true,
    models: [{ id: 'demo-test' }],
  })
  expect(JSON.stringify(data)).not.toContain(fake)
  await dialog(page).getByRole('button', { name: '搜索', exact: true }).click()
  await expect(dialog(page)).toContainText('与模型共用密钥')
})
