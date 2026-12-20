import { expect, test, type Page } from '@playwright/test'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

const source = resolve('../browser-clip')
const url = 'https://example.test/books?private=never-copy#session'
const moduleUrl = 'https://example.test/excerpt.js'

async function read(page: Page, mode: 'selection' | 'article' = 'selection') {
  return page.evaluate(
    async ({ mode, expected, js }) => {
      const { excerpt } = await import(js)
      return excerpt(mode, expected)
    },
    { mode, expected: url, js: moduleUrl },
  )
}

test.beforeEach(async ({ page }) => {
  await page.route('**/*', (route) => {
    if (route.request().url() === moduleUrl)
      return route.fulfill({ path: resolve(source, 'excerpt.js'), contentType: 'text/javascript' })
    return route.fulfill({
      contentType: 'text/html; charset=UTF-8',
      body: `<title>Private</title><nav>上一页</nav>
        <main><h1>周六</h1><p>日落 17:<em>20</em></p>
        <p id="choice">从南门出发，沿河走。</p>
        <div style="opacity:0">透明</div><div hidden>隐藏</div><i aria-hidden="true">装饰</i>
        <span style="position:absolute;left:-9900px">屏幕外</span>
        <form><p>请填写地址</p><input type=password value="不复制"><textarea>未提交</textarea></form>
        <div contenteditable="true">编辑中</div><iframe srcdoc="<p>子窗口</p>"></iframe>
        </main><footer>页脚</footer>`,
    })
  })
  await page.goto(url)
})

test('只临时访问当前标签，既无常驻代码也无站点或剪贴板读取权限', () => {
  const manifest = JSON.parse(readFileSync(resolve(source, 'manifest.json'), 'utf8'))
  expect(manifest.permissions.sort()).toEqual(['activeTab', 'scripting'])
  for (const key of [
    'host_permissions',
    'optional_permissions',
    'content_scripts',
    'background',
    'externally_connectable',
  ])
    expect(manifest).not.toHaveProperty(key)
  expect(manifest.content_security_policy.extension_pages).toContain("connect-src 'none'")
})

test('选文只取选中范围，没有选文时不自动改读正文', async ({ page }) => {
  expect(await read(page)).toEqual({ empty: true })
  await page.locator('#choice').evaluate((el) => {
    const range = document.createRange()
    range.setStart(el.firstChild!, 1)
    range.setEnd(el.firstChild!, 5)
    getSelection()!.addRange(range)
  })
  expect(await read(page)).toEqual({ text: '南门出发' })
  await page.evaluate(() => history.pushState({}, '', '/other'))
  expect((await read(page)).error).toContain('切换')
})

test('选文和正文都排除输入区、隐藏文字、内嵌页面和网址', async ({ page }) => {
  const expected = { text: '周六\n日落 17:20\n从南门出发，沿河走。' }
  expect(await read(page, 'article')).toEqual(expected)
  await page.locator('main').evaluate((el) => getSelection()!.selectAllChildren(el))
  expect(await read(page)).toEqual(expected)
  await page.locator('textarea').focus()
  expect((await read(page)).error).toContain('输入框')
})

test('过长内容要求缩小范围，不静默截断', async ({ page }) => {
  await page.locator('main').evaluate((el) => {
    el.textContent = '长'.repeat(48001)
  })
  expect((await read(page, 'article')).error).toContain('太长')
})
