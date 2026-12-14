import { test, expect, visitWorkspace, field } from './support'

// WCAG 2.2 AA normal-text contrast (1.4.3). Placeholders are instructions, not disabled content.
test('输入提示文字在桌面和手机视口都有足够的对比度', async ({ page, host }) => {
  await visitWorkspace(page, host.url)
  const contrast = async () =>
    field(page).evaluate((input) => {
      const values = (text: string) => (text.match(/[\d.]+/g) || []).map(Number)
      const luminance = (rgb: number[]) => {
        const parts = rgb.slice(0, 3).map((part) => {
          const v = part / 255
          return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4
        })
        return parts[0] * 0.2126 + parts[1] * 0.7152 + parts[2] * 0.0722
      }
      const placeholder = getComputedStyle(input, '::placeholder')
      const foreground = values(placeholder.color)
      let background = 'rgb(255, 255, 255)'
      for (let node: Element | null = input; node; node = node.parentElement) {
        const color = getComputedStyle(node).backgroundColor
        const parts = values(color)
        if (parts.length < 4 || parts[3] >= 0.99) {
          background = color
          break
        }
      }
      const rear = luminance(values(background))
      const front = luminance(foreground)
      return {
        ratio: (Math.max(front, rear) + 0.05) / (Math.min(front, rear) + 0.05),
        opacity: Number(placeholder.opacity),
        text: input.getAttribute('placeholder'),
      }
    })
  for (const viewport of [
    { width: 1280, height: 850 },
    { width: 390, height: 795 },
  ]) {
    await page.setViewportSize(viewport)
    const result = await contrast()
    expect(result.text).toBeTruthy()
    expect(result.opacity).toBe(1)
    expect(result.ratio).toBeGreaterThanOrEqual(4.5)
  }
})
