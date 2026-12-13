import {
  test,
  expect,
  button,
  field,
  setup,
  visitWorkspace,
  nav,
  dialog,
  noClipping,
} from './support'

test('缺少较新的标准库时仍能启动、发消息、显示 Markdown 和返回设置', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 360, height: 700 })
  await page.addInitScript(() => {
    Reflect.deleteProperty(Array.prototype, 'at')
    Reflect.deleteProperty(Object, 'hasOwn')
  })
  await visitWorkspace(page, host.url)
  await expect(page.locator('#root')).toHaveAttribute('data-started', 'true')
  await setup(page, provider.url)
  await field(page).fill('请帮我整理今天的记录。')
  await button(page, '发送').click()
  await expect(page.locator('main article.assistant .markup')).toBeVisible()
  await nav(page)
  await button(page, '设置').click()
  await expect(dialog(page).locator('.settings-body')).toBeVisible()
  await noClipping(page)
  await button(page, '接入模型').click()
  await dialog(page).getByRole('button', { name: '返回', exact: true }).click()
  await expect(dialog(page).locator('.settings-body')).toBeVisible()
})
