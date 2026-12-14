import { test, expect, button, field, dialog, setup, visitWorkspace, noClipping } from './support'

test('手机重开先能提问，延后读取设置、工具、阅读器与排版程序', async ({ page, host, provider }) => {
  await page.setViewportSize({ width: 360, height: 680 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  const fetched: string[] = []
  page.on('request', (r) => {
    if (r.resourceType() === 'script') fetched.push(new URL(r.url()).pathname)
  })
  await page.reload()
  await expect(field(page)).toBeEditable()
  await field(page).fill('保留输入')
  expect(fetched.some((s) => /\/(rich-answer|devices|models|panel-view|pdf|katex)-/.test(s))).toBe(
    false,
  )
  await button(page, '选择本条消息的模型和联网').click()
  await expect(dialog(page)).toBeVisible()
  expect(fetched.some((s) => s.includes('/models-'))).toBe(true)
  await page.keyboard.press('Escape')
  await expect(field(page)).toHaveValue('保留输入')
})

test('可选模块加载中断后能退回原处，输入和收到的文字仍可用', async ({ page, host, provider }) => {
  await page.setViewportSize({ width: 360, height: 680 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  for (const part of ['panel-view', 'models', 'rich-answer'])
    await page.route('**/assets/' + part + '-*.js', (route) => route.abort())
  const errors: string[] = []
  page.on('pageerror', (e) => errors.push(e.message))
  await page.reload()
  await field(page).fill('七点的事还记得吗')
  await button(page, '全部资料').click()
  await expect(dialog(page)).toContainText('未能打开')
  await button(page, '关闭').click()
  await button(page, '选择本条消息的模型和联网').click()
  await expect(dialog(page)).toContainText('已保留原选择')
  await button(page, '关闭').click()
  await expect(field(page)).toHaveValue('七点的事还记得吗')
  await button(page, '发送').click()
  await expect(page.locator('main .assistant .literal')).toContainText('七点')
  await expect(field(page)).toBeEditable()
  await noClipping(page)
  expect(errors).toEqual([])
})
