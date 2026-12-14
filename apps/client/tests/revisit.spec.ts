import {
  test,
  expect,
  button,
  field,
  dialog,
  setup,
  project,
  snap,
  noClipping,
  visitWorkspace,
} from './support'

test('保留草稿重答原问题，修改时能选择全部原附件，不带后来一轮的问题', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 360, height: 760 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '复查记录')
  const chooser = page.waitForEvent('filechooser')
  await button(page, '添加附件').click()
  await (
    await chooser
  ).setFiles([
    { name: '对照组.txt', mimeType: 'text/plain', buffer: Buffer.from('第一批 aa2781') },
    { name: '实验组.txt', mimeType: 'text/plain', buffer: Buffer.from('第二批 bb9820') },
  ])
  await field(page).fill('核对两个读数')
  await button(page, '发送').click()
  const answers = page.locator('main .assistant .markup')
  await expect(answers).toHaveCount(1)
  await field(page).fill('新话题 干扰标记AF795')
  await button(page, '发送').click()
  await expect(answers).toHaveCount(2)
  await field(page).fill('草稿中稍后再发的D191')
  await button(page, '回答选项').first().click()
  await button(page, '重新回答').click()
  await expect(answers).toHaveCount(3)
  await expect(field(page)).toHaveValue('草稿中稍后再发的D191')
  const got = JSON.stringify(provider.calls[2])
  expect(got).toContain('aa2781')
  expect(got).toContain('bb9820')
  expect(got).not.toContain('AF795')
  expect(got).not.toContain('D191')
  await button(page, '问题选项').first().click()
  await button(page, '编辑问题').click()
  await page.getByLabel('问题内容').fill('只根据所选内容比较')
  await dialog(page)
    .getByRole('button', { name: /对照组.txt/ })
    .click()
  await expect(dialog(page).getByRole('button', { name: /对照组.txt/ })).toHaveAttribute(
    'aria-pressed',
    'false',
  )
  await noClipping(page)
  await snap(page, 'revise-phone')
  await button(page, '重新发送').click()
  await expect(answers).toHaveCount(4)
  const changed = JSON.stringify(provider.calls[3])
  expect(changed).toContain('bb9820')
  expect(changed).toContain('只根据所选内容比较')
  expect(changed).not.toContain('aa2781')
  expect(changed).not.toContain('AF795')
  await expect(field(page)).toHaveValue('草稿中稍后再发的D191')
  await expect(page.locator('main .user').first()).toContainText('核对两个读数')
  await page.setViewportSize({ width: 1280, height: 780 })
  await page
    .locator('main .user .message-contents')
    .first()
    .click({ button: 'right', position: { x: 9, y: 9 } })
  await expect(button(page, '复制问题')).toBeVisible()
  await button(page, '编辑问题').click()
  await button(page, '取消').click()
  await expect(button(page, '复制问题')).toBeVisible()
  await button(page, '关闭').click()
  await expect(field(page)).toHaveValue('草稿中稍后再发的D191')
})

test('发送失败重开后能重发所有附件，避免重复上传', async ({ page, host, provider }) => {
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  const choose = page.waitForEvent('filechooser')
  await button(page, '添加附件').click()
  await (
    await choose
  ).setFiles(
    ['alpha', 'beta', 'gamma'].map((n) => ({
      name: n + '.txt',
      mimeType: 'text/plain',
      buffer: Buffer.from('marker-' + n),
    })),
  )
  await field(page).fill('拒绝访问')
  await button(page, '发送').click()
  await button(page, '重新编辑').click()
  await expect(page.locator('.composer .check-file')).toHaveCount(3)
  await field(page).fill('换一种方式核对')
  await button(page, '发送').click()
  await expect(page.locator('main .assistant .markup')).toHaveCount(1)
  const req = JSON.stringify(provider.calls.at(-1))
  for (const n of ['alpha', 'beta', 'gamma']) expect(req).toContain('marker-' + n)
  await expect(page.locator('main .user').last().locator('.file-link')).toHaveCount(3)
})
