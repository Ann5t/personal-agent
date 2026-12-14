import {
  visitWorkspace,
  setup,
  nav,
  button,
  field,
  snap,
  noClipping,
  test,
  expect,
} from './support'

test('手机上独立公式和矩阵离线显示，长公式只在自身区域滚动', async ({ page, host, provider }) => {
  await page.setViewportSize({ width: 360, height: 780 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await field(page).fill('光学演示，解释 \\(f\\) 和 $u$')
  await button(page, '发送').click()
  await expect(page.locator('.user .katex')).toHaveCount(2)
  const reply = page.locator('.assistant .markup')
  await expect(reply.locator('.katex')).toHaveCount(5)
  await expect(reply.locator('.katex-display')).toHaveCount(3)
  await expect(reply.locator('mfrac').first()).toBeAttached()
  await expect(reply.locator('mtable').first()).toBeAttached()
  await page.evaluate(() => document.fonts.ready.then(() => {}))
  await expect.poll(() => page.evaluate(() => document.fonts.check('16px KaTeX_Main'))).toBe(true)
  expect(
    await reply
      .locator('.display-formula')
      .last()
      .evaluate((el) => el.scrollWidth > el.clientWidth),
  ).toBeTruthy()
  expect(await reply.evaluate((el) => el.scrollWidth <= el.clientWidth + 1)).toBeTruthy()
  await noClipping(page)
  await snap(page, 'math-phone')
  await page.reload()
  await nav(page)
  await page.locator('.nav-chat .chat-face').filter({ hasText: '光学演示' }).first().click()
  await expect(page.locator('.assistant .katex')).toHaveCount(5)
})
test('代码示例、金额和无效命令不变成公式或可点击链接', async ({ page, host, provider }) => {
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await field(page).fill('公式边界，$5 到 $10')
  await button(page, '发送').click()
  const reply = page.locator('.assistant .markup')
  await expect(reply.locator('annotation').last()).toHaveText('a+b')
  await expect(reply.locator('code').first()).toHaveText('$a^2$')
  await expect(reply.locator('pre')).toContainText('\\(E=mc^2\\)')
  await expect(reply).toContainText('$5 到 $10')
  await expect(reply).toContainText('$\\notARealCommand{x}$')
  await expect(reply.locator('a')).toHaveCount(0)
  await expect(page.locator('.user .formula')).toHaveCount(0)
})

test('连续推导可打开完整公式、缩放并复制源文，收起时原问题和草稿都在', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 360, height: 740 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await field(page).fill('示例推导。\\begin{equation}a+b=c\\end{equation}')
  await button(page, '发送').click()
  const result = page.locator('.assistant .markup')
  await expect(page.locator('.user .katex')).toHaveCount(1)
  await expect(result.locator('.katex-display')).toHaveCount(2)
  const tag = page.locator('.user .katex-tag')
  await expect(tag).toBeVisible()
  expect(
    await tag.evaluate(
      (el) =>
        (el.previousElementSibling?.getBoundingClientRect().right || 0) <
        el.getBoundingClientRect().left,
    ),
  ).toBe(true)
  await expect(result.locator('code')).toContainText('\\begin{matrix}')
  await expect(result).toContainText('然后求解')
  const wide = result.locator('.display-formula').last()
  await expect.poll(() => wide.evaluate((el) => !!el.getAttribute('data-scroll'))).toBe(true)
  await field(page).fill('如何继续？')
  await wide.click()
  const overlay = page.getByRole('dialog')
  await expect(overlay.locator('.katex-display')).toBeVisible()
  await expect(overlay.locator('pre')).toContainText('a_{10}')
  await expect
    .poll(() => overlay.locator('.formula').evaluate((el) => el.scrollWidth <= el.clientWidth + 2))
    .toBe(true)
  await page.evaluate(() =>
    Object.defineProperty(navigator, 'clipboard', {
      value: {
        async writeText(source: string) {
          document.documentElement.dataset.math = source
        },
      },
    }),
  )
  await button(page, '复制 LaTeX').click()
  await expect
    .poll(() => page.evaluate(() => document.documentElement.dataset.math))
    .toBe((await overlay.locator('pre').textContent())!)
  await noClipping(page)
  await snap(page, 'formula-overlay')
  await overlay.getByRole('slider').press('End')
  await expect
    .poll(() => overlay.locator('.formula').evaluate((el) => el.scrollWidth > el.clientWidth))
    .toBe(true)
  await overlay.getByRole('button', { name: '完整显示' }).click()
  await expect
    .poll(() => overlay.locator('.formula').evaluate((el) => el.scrollWidth <= el.clientWidth + 2))
    .toBe(true)
  await page.keyboard.press('Escape')
  await expect(overlay).toHaveCount(0)
  await expect(field(page)).toHaveValue('如何继续？')
  await expect(wide).toBeVisible()
})
