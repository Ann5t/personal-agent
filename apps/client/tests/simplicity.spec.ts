import {
  test,
  expect,
  button,
  field,
  dialog,
  setup,
  project,
  visitWorkspace,
  snap,
  noClipping,
} from './support'
import type { Page, Locator } from '@playwright/test'

async function back(page: Page) {
  expect(await page.evaluate(() => window.agentBack?.())).toBe(true)
}
async function touchSize(root: Locator) {
  const small = await root.locator('button:visible,summary:visible').evaluateAll((nodes) =>
    nodes.flatMap((el) => {
      const { width, height } = el.getBoundingClientRect()
      if (width >= 47.9 && height >= 47.9) return []
      return [
        [el.getAttribute('aria-label') || el.textContent, Math.round(width), Math.round(height)],
      ]
    }),
  )
  expect.soft(small).toEqual([])
}

test.use({ hasTouch: true })
test('普通提问只见回答。需要核对才找来源，需要处理才找操作，横竖屏和返回都不丢稿', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 320, height: 640 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '周三看书')
  await button(page, '项目资料').tap()
  const selected = page.waitForEvent('filechooser')
  await button(page, '上传资料').click()
  await (
    await selected
  ).setFiles({
    name: '活动须知.txt',
    mimeType: 'text/plain',
    buffer: Buffer.from('周三读书会安排在晚上七点。'),
  })
  await expect(dialog(page)).toContainText('晚上七点')
  await back(page)
  await field(page).fill('周三读书会几点开始？')
  await button(page, '发送').tap()
  await expect(page.locator('main .assistant .markup')).toContainText('七点')
  const draft = '那要不要带书？'
  await field(page).fill(draft)
  // Text can arrive while the progress button is still mounted. Measure the completed reply.
  await expect(button(page, '回答选项')).toBeVisible()
  await expect(button(page, '当前进度')).toHaveCount(0)
  await expect(field(page)).toHaveValue(draft)
  await noClipping(page)
  await touchSize(page.locator('main .topbar'))
  await touchSize(page.locator('main .composer-actions'))
  await touchSize(page.locator('main .message-tools'))
  await touchSize(page.locator('main .user'))
  await expect(button(page, '复制回答')).toHaveCount(0)
  await button(page, '查看依据').tap()
  await expect(dialog(page)).toContainText('活动须知.txt')
  for (const action of ['复制回答', '编辑问题', '提醒我', '重新回答', '保存为技能']) {
    await expect(button(page, action)).toHaveCount(0)
  }
  await snap(page, 'answer-sources')
  await dialog(page)
    .getByRole('button', { name: /活动须知/ })
    .tap()
  await expect(button(page, '引用到消息')).toBeVisible()
  await back(page)
  await expect(dialog(page)).toContainText('回答依据')
  await back(page)
  await expect(field(page)).toHaveValue(draft)
  await button(page, '回答选项').tap()
  await expect(button(page, '复制回答')).toBeInViewport()
  await expect(button(page, '引用回答')).toBeInViewport()
  await expect(button(page, '存为项目笔记')).toBeInViewport()
  await expect(button(page, '保存为技能')).not.toBeVisible()
  await expect(dialog(page)).not.toContainText('活动须知.txt')
  await noClipping(page)
  await touchSize(dialog(page))
  await snap(page, 'answer-menu')
  await dialog(page).locator('summary').filter({ hasText: '记忆与技能' }).tap()
  await button(page, '标为已理解').tap()
  await expect(page.getByLabel('已理解', { exact: true })).toBeVisible()
  await expect(field(page)).toHaveValue(draft)
  await page.setViewportSize({ width: 660, height: 320 })
  await button(page, '回答选项').tap()
  await snap(page, 'answer-menu-landscape')
  await button(page, '回答详情').tap()
  await expect(dialog(page)).toContainText('活动须知.txt')
  await back(page)
  await button(page, '引用回答').tap()
  await expect(field(page)).toHaveValue(draft)
  await expect(button(page, '取消引用回答')).toBeVisible()
})

test('项目菜单一眼能找到默认选项，深入到记忆设置后逐层返回，焦点留在原入口', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 360, height: 720 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '深入阅读')
  await field(page).fill('草稿')
  await page.locator('main .title').tap()
  await expect(button(page, '项目要求')).toHaveCount(0)
  await expect(button(page, '项目默认模型与联网')).toBeInViewport()
  await expect(button(page, '存储与导出')).toBeInViewport()
  await snap(page, 'small-space-menu')
  await touchSize(dialog(page))
  await button(page, '项目设置').tap()
  await button(page, '项目记忆').tap()
  await back(page)
  await expect(button(page, '项目记忆')).toBeVisible()
  await expect.soft(button(page, '项目记忆')).toBeFocused({ timeout: 700 })
  await back(page)
  await expect.soft(button(page, '项目设置')).toBeFocused({ timeout: 700 })
  await back(page)
  await expect.soft(page.locator('main .title')).toBeFocused({ timeout: 700 })
  await expect(field(page)).toHaveValue('草稿')
})
