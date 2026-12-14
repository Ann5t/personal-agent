import { join } from 'node:path'
import { once } from 'node:events'
import { createServer } from 'node:http'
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
  visitWorkspace,
} from './support'

test('昨天聊到求职，今天只提醒有效原文，点通知不建对话，回复后能移入项目并找回', async ({
  page,
  host,
  provider,
  request,
}) => {
  test.setTimeout(52000)
  page.setDefaultTimeout(8500)
  const origin = 'https://careers.example.org/internships'
  const title = '青鸟科技暑期实习招聘'
  const details = '光学设计岗位已开放，工作内容包括成像质量分析。'
  const queries: string[] = []
  const server = createServer(async (req, res) => {
    const body = []
    for await (const part of req) body.push(part)
    const query = new URLSearchParams(Buffer.concat(body).toString())
    queries.push(query.get('q') || '')
    if (req.method !== 'POST' || req.url !== '/search' || query.get('format') !== 'json') {
      res.writeHead(400).end()
      return
    }
    // A repost comes first. The source, a stale notice and a different company all match some terms.
    res.writeHead(200, { 'content-type': 'application/json' }).end(
      JSON.stringify({
        results: [
          {
            title: '【转载】' + title + ' - 招聘网',
            url: 'https://reprint.example.org/news',
            content: details,
          },
          { title: '青鸟科技实习招聘已截止', url: origin + '/old', content: '过期公告' },
          {
            title: '其他科技暑期招聘',
            url: 'https://unrelated.example.org/jobs',
            content: '青鸟科技实习体验活动',
          },
          { title, url: origin, content: details },
          { title, url: origin + '?utm_source=copy', content: details },
        ],
      }),
    )
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  const command = async (op: string) => {
    const r = await request.post(host.base + 'api', {
      data: { op },
      headers: { Authorization: 'Bearer ' + host.url.split('#')[1] },
    })
    expect(r.ok()).toBeTruthy()
    return r.json()
  }
  try {
    const address = server.address()
    if (!address || typeof address === 'string') throw Error('search fixture')
    await page.setViewportSize({ width: 360, height: 720 })
    await visitWorkspace(page, host.url)
    await setup(page, provider.url)
    await project(page, '求职计划')
    await field(page).fill('想去青鸟科技找暑期实习。我也在考虑其他方向，先梳理一下。')
    await button(page, '发送').click()
    await expect(button(page, '回答选项')).toBeVisible()
    await nav(page)
    await button(page, '助手').click()
    await button(page, '助手设置').click()
    await button(page, '接入搜索来源').click()
    await page.getByRole('combobox', { name: '搜索服务' }).selectOption('searxng')
    await page.getByLabel('显示名称').fill('公开职位检索')
    await page.getByLabel('服务地址').fill('http://127.0.0.1:' + address.port)
    await button(page, '保存').click()
    await page.getByRole('checkbox', { name: '留意聊天里提过的事' }).check()
    await page.getByRole('checkbox', { name: /过去 180 天/ }).check()
    await page.getByText('免打扰时间').click()
    for (const name of ['开始', '结束'])
      await page.getByRole('combobox', { name }).selectOption('0')
    await button(page, '保存').click()
    await expect(button(page, '助手设置')).toBeVisible()
    expect(queries).toEqual([])
    await page.goto('about:blank')
    await host.stop()
    // Only change the clock of the fixture conversation. Discovery itself runs on startup.
    const { DatabaseSync } = await import('node:sqlite')
    const db = new DatabaseSync(join(host.data, 'assistant.sqlite3'))
    try {
      db.exec('UPDATE messages SET created=created-86400000')
    } finally {
      db.close()
    }
    await host.start()
    await expect
      .poll(async () => (await command('inbox_signal')).latest, { timeout: 14000 })
      .toBeTruthy()
    await visitWorkspace(page, host.url)
    const signal = await command('inbox_signal')
    const inbox = await command('inbox')
    expect(inbox.notices).toHaveLength(1)
    expect(inbox.notices[0].url).toBe(origin)
    expect(inbox.notices[0].id).toBe(signal.latest)
    expect(queries).toEqual(['青鸟科技 实习 招聘'])
    await page.evaluate((id) => window.receiveInbox!(id), signal.latest)
    await expect(dialog(page)).toContainText(title)
    await expect(dialog(page)).toContainText('求职计划')
    await expect(dialog(page)).toContainText('光学设计')
    await expect(dialog(page).getByRole('link')).toHaveAttribute('href', origin)
    await snap(page, 'job-notice')
    await noClipping(page)
    await page.context().route(origin, (r) =>
      r.fulfill({
        contentType: 'text/html; charset=utf-8',
        body: '<h1>' + title + '</h1><p>' + details + '</p>',
      }),
    )
    const open = page.waitForEvent('popup')
    await dialog(page).getByRole('link').click()
    const external = await open
    await expect(external.getByRole('heading')).toHaveText(title)
    await external.close()
    await button(page, '关闭').click()
    expect((await command('overview')).spaces).toHaveLength(1)
    expect(provider.calls).toHaveLength(1)
    await nav(page)
    await button(page, '助手').click()
    await button(page, '回复').click()
    await page.getByLabel('回复内容').fill('这个岗位适合什么专业')
    await dialog(page).getByRole('button', { name: '发送', exact: true }).click()
    await expect(page.locator('main .title')).toContainText(title)
    await expect.poll(() => provider.calls.length).toBe(2)
    expect(JSON.stringify(provider.calls[1])).toContain(origin)
    expect(JSON.stringify(provider.calls[1])).not.toContain('我也在考虑其他方向')
    await page.locator('main .title').click()
    await button(page, '移入项目').click()
    await dialog(page).getByRole('button', { name: '求职计划' }).click()
    await nav(page)
    await dialog(page).getByRole('button', { name: '搜索', exact: true }).click()
    await page.getByRole('textbox', { name: '搜索对话、项目和资料' }).fill('青鸟科技')
    const recommendations = dialog(page)
      .locator('section')
      .filter({ has: page.getByRole('heading', { name: '助手', exact: true }) })
    await recommendations.getByRole('button', { name: new RegExp(title) }).click()
    await expect(dialog(page).getByRole('link')).toHaveAttribute('href', origin)
    await button(page, '打开回复对话').click()
    await expect(page.locator('main')).toContainText('这个岗位适合什么专业')
    expect(queries).toHaveLength(1)
    expect(provider.calls).toHaveLength(2)
  } finally {
    server.closeAllConnections()
    server.close()
  }
})
