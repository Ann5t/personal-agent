import { test, expect, nav, button, dialog, visitWorkspace, noClipping, snap } from './support'
import type { Page } from '@playwright/test'
async function start(page: Page) {
  await button(page, '接入模型').click()
  await button(page, 'ChatGPT').click()
  const link = dialog(page).getByRole('link', { name: /使用 ChatGPT 继续/ })
  await expect(link).toBeInViewport()
  await expect(dialog(page).getByLabel('API 密钥')).toHaveCount(0)
  await expect(dialog(page).getByRole('button', { name: 'OpenAI' })).toHaveCount(0)
  const url = new URL((await link.getAttribute('href'))!)
  expect(url.origin).toBe('https://auth.openai.com')
  expect(url.pathname).toBe('/api/accounts/authorize')
  expect(url.searchParams.get('scope')).toContain('chatgpt.tokens.use.direct')
  expect(url.searchParams.get('client_id')).toBe('dynamic_agent_client')
  expect(url.searchParams.has('originator')).toBe(false)
  expect(url.searchParams.getAll('state')).toHaveLength(1)
  expect(url.searchParams.get('state')).toMatch(/^[A-Za-z0-9_-]{43}$/)
  expect(url.searchParams.get('agent_name_hint')).toBe('Personal Agent')
  expect(url.searchParams.has('prompt')).toBe(false)
  expect(url.searchParams.get('code_challenge_method')).toBe('S256')
  expect(url.searchParams.has('code_verifier')).toBe(false)
  expect(url.searchParams.has('client_secret')).toBe(false)
  expect(url.searchParams.get('redirect_uri')).toBe(new URL('/auth/callback', page.url()).href)
  return url.searchParams
}

test('OpenAI 只有订阅登录。取消不变更账号，返回、切换和错误回调不泄漏任何凭据', async ({
  page,
  host,
  request,
}) => {
  await page.setViewportSize({ width: 320, height: 650 })
  await visitWorkspace(page, host.url)
  const first = await start(page)
  await noClipping(page)
  await snap(page, 'chatgpt-login')
  const callback = (q: URLSearchParams, state = q.get('state')!) =>
    request.get(q.get('redirect_uri')!, { params: { state, error: 'access_denied' } })
  const unknown = await callback(first, 'invalid')
  expect(await unknown.text()).toContain('没有完成')
  // A missing/duplicate state or a browser prefetch must not consume the
  // actual pending login, even if a code was attached to the URL.
  const endpoint = first.get('redirect_uri')!
  for (const suffix of [
    '',
    '?code=sample-only',
    '?state=&code=sample-only',
    '?state=' + first.get('state'),
    '?state=' + first.get('state') + '&code=',
    '?state=' + first.get('state') + '&error=access_denied&code=sample-only',
    '?state=' + first.get('state') + '&state=duplicate&code=sample-only',
  ]) {
    const invalid = await request.get(endpoint + suffix)
    expect(invalid.ok()).toBeTruthy()
    expect(invalid.url()).toBe(new URL('/auth/incomplete', endpoint).href)
    const body = await invalid.text()
    expect(body).toContain('重新生成登录链接')
    expect(body).not.toMatch(/sample-only|deserialize|missing field/)
    expect(body).not.toContain(first.get('state')!)
  }
  await request.head(endpoint, { params: { state: first.get('state')!, code: 'sample-only' } })
  await expect(dialog(page).getByRole('link')).toHaveCount(1)
  const decline = await callback(first)
  expect(decline.url()).toBe(new URL('/auth/declined', endpoint).href)
  expect(await (await request.get(decline.url())).text()).toContain('没有完成')
  expect(await decline.text()).toContain('没有完成')
  await expect(dialog(page)).toContainText('未授予 ChatGPT 权限')
  await button(page, '生成新登录链接').click()
  const renewed = new URL(
    (await dialog(page)
      .getByRole('link', { name: /使用 ChatGPT 继续/ })
      .getAttribute('href'))!,
  )
  expect(renewed.searchParams.get('state')).not.toBe(first.get('state'))
  expect(renewed.searchParams.get('code_challenge')).not.toBe(first.get('code_challenge'))
  await button(page, '关闭').click()
  const second = await start(page)
  expect(second.get('state')).not.toBe(first.get('state'))
  expect(second.get('ext_agent_host_id')).toBe(first.get('ext_agent_host_id'))
  await button(page, '其他服务').click()
  await page.getByLabel('服务地址').fill('https://api.openai.com/v1')
  await expect(dialog(page).getByRole('alert')).toContainText('选择 ChatGPT 登录')
  await expect(dialog(page).getByLabel('API 密钥')).toHaveCount(0)
  await page.getByLabel('服务地址').fill('https://other.invalid/v1')
  await expect(dialog(page).getByLabel('API 密钥')).toBeVisible()
  await button(page, '关闭').click()
  const cancelled = await callback(second)
  expect(await cancelled.text()).toContain('没有完成')
  await nav(page)
  await button(page, '设置').click()
  await expect(dialog(page)).not.toContainText('已登录')
  const [base, key] = host.url.split('#')
  for (const api of ['chatgpt', 'responses', 'chat']) {
    const blocked = await request.post(base + 'api', {
      headers: { Authorization: 'Bearer ' + key },
      data: {
        op: 'configure',
        input: {
          service: {
            name: 'blocked',
            api,
            endpoint: 'https://api.openai.com/v1',
            models: [{ id: 'wrong' }],
          },
          key: 'example',
        },
      },
    })
    expect(blocked.status()).toBe(422)
  }
  const data = await (
    await request.post(base + 'api', {
      headers: { Authorization: 'Bearer ' + key },
      data: { op: 'overview' },
    })
  ).json()
  expect(data.services).toEqual([])
})

test('从浏览器回到手机时保留主服务的原始拒绝原因，不重复领取结果', async ({ page, host }) => {
  await page.setViewportSize({ width: 360, height: 740 })
  const message = '授权请求被拒绝（HTTP 403）。OpenAI 不支持主服务所在的访问地区。'
  let polls = 0
  await page.route('**/api', async (route) => {
    const body = route.request().postDataJSON()
    if (body.op === 'overview') {
      const response = await route.fetch()
      const data = await response.json()
      const linked = {
        id: 'host',
        name: '家里',
        platform: 'linux',
        architecture: 'x64',
        version: '0.15.2',
      }
      return route.fulfill({ response, json: { ...data, linked } })
    }
    if (body.op === 'chatgpt_status') {
      polls++
      return route.fulfill({
        json: {
          status: 'error',
          message: polls === 1 ? message : '这次 ChatGPT 登录已过期或取消，请重新登录。',
        },
      })
    }
    if (body.op === 'chatgpt' && body.input.action === 'check')
      return route.fulfill({ json: { auth: '已读取签名公钥', models: '访问被拒绝（HTTP 403）' } })
    return route.continue()
  })
  await visitWorkspace(page, host.url)
  await start(page)
  await expect(button(page, '检测主服务网络')).toBeVisible()
  expect(polls).toBe(0)
  await expect(dialog(page)).toContainText(message)
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')))
  await button(page, '检测主服务网络').click()
  await expect(dialog(page)).toContainText('已读取签名公钥')
  expect(polls).toBe(1)
  await expect(dialog(page)).toContainText(message)
  await expect(dialog(page)).not.toContainText('请更新并重启')
  await noClipping(page)
})

test('已授权但模型列表被拒绝时，只重试读取。连接诊断不使用账号凭据', async ({ page, host }) => {
  await page.setViewportSize({ width: 340, height: 720 })
  await visitWorkspace(page, host.url)
  let begins = 0
  let reads = 0
  let checks = 0
  await page.route('**/api', async (route) => {
    const body = route.request().postDataJSON()
    if (body.op === 'chatgpt_login') begins++
    if (body.op === 'chatgpt_status')
      return route.fulfill({
        json: { status: 'needs_models', id: 'review', message: '读取模型被拒绝（HTTP 403）。' },
      })
    if (body.op === 'chatgpt' && body.input.action === 'check') {
      checks++
      expect(body.input).toEqual({ action: 'check' })
      return route.fulfill({ json: { auth: '已读取签名公钥', models: '接口可达' } })
    }
    if (body.op === 'chatgpt' && body.input.action === 'models') {
      reads++
      expect(body.input.id).toBe('review')
      return route.fulfill({ json: true })
    }
    return route.continue()
  })
  await start(page)
  await expect(dialog(page)).toContainText('授权已保存')
  await expect(dialog(page)).toContainText('读取模型被拒绝（HTTP 403）')
  expect(checks).toBe(0)
  await button(page, '检测本机网络').click()
  await expect(dialog(page)).toContainText('接口可达')
  expect(checks).toBe(1)
  await noClipping(page)
  await button(page, '重新读取模型').click()
  await expect(page.getByText('已更新 ChatGPT 模型')).toBeVisible()
  expect([begins, reads]).toEqual([1, 1])
})

test('只验证了身份时沿用已核验的注册，主动授权前不读取模型', async ({ page, host }) => {
  await page.setViewportSize({ width: 360, height: 720 })
  await visitWorkspace(page, host.url)
  let issued = false
  let reads = 0
  await page.route('**/api', async (route) => {
    const body = route.request().postDataJSON()
    if (body.op === 'chatgpt_status')
      return route.fulfill({
        json: issued
          ? { status: 'waiting' }
          : { status: 'needs_consent', id: 'verified', message: '身份已验证' },
      })
    if (body.op === 'chatgpt_login' && body.id === 'verified') {
      issued = true
      return route.fulfill({
        json: {
          url: 'https://auth.openai.com/api/accounts/authorize?prompt=consent',
          attempt: 'next',
          needs_consent: true,
        },
      })
    }
    if (body.op === 'chatgpt' && body.input.action === 'models') reads++
    return route.continue()
  })
  await start(page)
  const authorize = dialog(page).getByRole('link', { name: '授权使用 ChatGPT 套餐' })
  await expect(authorize).toBeVisible()
  await expect(authorize).toHaveAttribute('href', /prompt=consent/)
  await expect(dialog(page)).toContainText('身份已验证')
  await expect(button(page, '刷新模型列表')).toHaveCount(0)
  expect(reads).toBe(0)
  await noClipping(page)
})
