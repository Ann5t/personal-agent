import { visitWorkspace } from './support'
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
  nav,
} from './support'

test('只想检查版本的人能在设置找到本机的升级办法，不会自动联网', async ({ page, host }) => {
  const external: string[] = []
  page.on('request', (r) => {
    if (r.url().startsWith('https://')) external.push(r.url())
  })
  await page.setViewportSize({ width: 360, height: 740 })
  await visitWorkspace(page, host.url)
  await nav(page)
  await button(page, '设置').click()
  await button(page, '本机与版本').click()
  await expect(page.getByRole('link', { name: '查看新版和安装包' })).toHaveAttribute(
    'href',
    'https://github.com/Ann5t/personal-agent/releases',
  )
  await expect(button(page, '检查更新')).toBeVisible()
  await expect(page.getByText(/运行 .*安装包即可升级|选 4 更新/)).toBeVisible()
  expect(external).toEqual([])
  await noClipping(page)
  await snap(page, 'update-help')
})

test('没有模型账号的人先放资料，读正文，再从本机拿回原件', async ({ page, host }) => {
  await page.setViewportSize({ width: 390, height: 810 })
  await visitWorkspace(page, host.url)
  await expect(field(page)).toBeEditable()
  await snap(page, 'phone-blank')
  await button(page, '先创建项目').click()
  await page.getByLabel('项目名称').fill('读书会')
  await button(page, '创建项目').click()
  await button(page, '项目资料').click()
  const picker = page.waitForEvent('filechooser')
  await button(page, '上传资料').click()
  await (
    await picker
  ).setFiles({
    name: '活动安排.md',
    mimeType: 'text/markdown',
    buffer: Buffer.from('### 本周三\n\n晚上七点开始，请自带一本书。'),
  })
  await expect(dialog(page)).toContainText('晚上七点')
  await snap(page, 'phone-files')
  await dialog(page).getByText('活动安排.md', { exact: true }).click()
  await expect(dialog(page).getByRole('heading', { name: '本周三' })).toBeVisible()
  const downloaded = page.waitForEvent('download')
  await button(page, '下载原件').click()
  expect((await downloaded).suggestedFilename()).toBe('活动安排.md')
  await button(page, '返回').click()
  await button(page, '关闭').click()
  await expect(page.getByRole('article')).toHaveCount(0)
  await field(page).fill('什么时间到？')
  await expect(field(page)).toHaveValue('什么时间到？')
  await page.waitForTimeout(360)
  await host.stop()
  await host.start()
  await visitWorkspace(page, host.url)
  await nav(page)
  await button(page, '读书会').click()
  await expect(field(page)).toHaveValue('什么时间到？')
  await button(page, '项目资料').click()
  await expect(dialog(page)).toContainText('晚上七点')
})

test('接入自建模型，临时改强度，查出处并引用，不需要了解项目路径', async ({
  page,
  host,
  provider,
}) => {
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '周三活动')
  await button(page, '项目资料').click()
  const picker = page.waitForEvent('filechooser')
  await button(page, '上传资料').click()
  await (
    await picker
  ).setFiles({
    name: '读书会.md',
    mimeType: 'text/plain',
    buffer: Buffer.from('读书会晚上七点开始。'),
  })
  await expect(dialog(page)).toContainText('读书会晚上')
  await field(page).fill('读书会几点开始？')
  await button(page, '选择本条消息的模型和联网').click()
  const effort = page.getByRole('slider', { name: '思考强度' })
  await expect(effort).toHaveValue('0')
  await expect(button(page, '默认')).toHaveAttribute('aria-pressed', 'true')
  await effort.press('ArrowRight')
  await expect(effort).toHaveAttribute('aria-valuetext', '低')
  await button(page, '默认').click()
  await expect(effort).toHaveAttribute('aria-valuetext', '模型默认')
  await button(page, '高').click()
  await expect(effort).toHaveValue('3')
  await snap(page, 'desktop-pick')
  await button(page, '关闭选择').click()
  await button(page, '发送').click()
  await expect(page.locator('main .assistant .markup')).toContainText('七点')
  expect(provider.calls[0].reasoning_effort).toBe('high')
  await expect(button(page, '选择本条消息的模型和联网')).not.toContainText('高')
  await button(page, '查看依据').click()
  await dialog(page).getByText('读书会.md').click()
  await button(page, '引用到消息').click()
  await field(page).fill('再说一遍')
  await field(page).press('Enter')
  await expect(page.locator('main .assistant .markup')).toHaveCount(2)
  expect(provider.calls[1].reasoning_effort).toBeUndefined()
  await snap(page, 'desktop-chat')
  await page.setViewportSize({ width: 360, height: 715 })
  await snap(page, 'narrow-chat')
  await noClipping(page)
})
