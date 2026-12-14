import {
  test,
  expect,
  button,
  dialog,
  field,
  setup,
  project,
  visitWorkspace,
  noClipping,
  snap,
} from './support'

test('手机从原问题修改、暂停和忘记记忆，真实请求不复用被覆盖的要求', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 360, height: 740 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '本周试验')
  const ask = async (text: string) => {
    const index = provider.calls.length
    await field(page).fill(text)
    await button(page, '发送').click()
    await expect(page.locator('main .assistant .markup')).toHaveCount(index + 1)
    return JSON.stringify(provider.calls[index])
  }
  const list = async () => {
    await page.locator('main .title').click()
    await button(page, '项目设置').click()
    await button(page, '项目记忆').click()
  }
  await ask('请记住：测量仪编号 M517')
  await button(page, '问题选项').first().click()
  await button(page, '记住或修改').click()
  await expect(dialog(page).locator('textarea')).toHaveValue('测量仪编号 M517')
  await dialog(page).locator('textarea').fill('测量仪编号 AX925')
  await noClipping(page)
  await snap(page, 'memory-edit')
  await button(page, '保存记忆').click()
  await button(page, '关闭').click()
  const newer = await ask('选哪台测量仪？')
  expect(newer).toContain('AX925')
  expect(newer).not.toContain('M517')
  await list()
  const note = page.getByRole('button', { name: /测量仪编号 AX925/ })
  await expect(note).toBeVisible()
  await snap(page, 'memory-list')
  await noClipping(page)
  const active = page.getByRole('checkbox', { name: '在此处自动记住和使用' })
  await active.click()
  await expect(active).not.toBeChecked()
  await button(page, '关闭').click()
  expect(await ask('标定要求')).not.toContain('AX925')
  await list()
  await active.click()
  await expect(active).toBeChecked()
  await note.click()
  await button(page, '忘记这条内容').click()
  await button(page, '确认忘记').click()
  await expect(dialog(page)).toContainText('还没有保存记忆')
  await button(page, '关闭').click()
  const cleared = await ask('现在重新检查一下')
  expect(cleared).not.toContain('AX925')
  expect(cleared).not.toContain('M517')
  await expect(page.locator('main')).toContainText('测量仪编号 M517')
})
