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
  await expect(dialog(page).getByRole('link')).toHaveCount(1)
  const decline = await callback(first)
  expect(await decline.text()).toContain('没有完成')
  await expect(dialog(page)).toContainText('未授予 ChatGPT 权限')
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
