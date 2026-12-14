import { test, expect, visitWorkspace, field, button, snap, noClipping } from './support'
import { createServer } from 'node:http'
import { once } from 'node:events'

test('整份解析只选明示的原件，撤下一份不会把下一份错当成它，重开草稿不继承外发授权', async ({
  page,
  host,
}) => {
  const sent: string[] = [],
    removed: string[] = []
  const srv = createServer(async (req, res) => {
    if (req.method === 'DELETE') {
      removed.push(req.url!)
      res
        .writeHead(200, { 'content-type': 'application/json' })
        .end(JSON.stringify({ id: 'file-api-test123', deleted: true }))
      return
    }
    const parts: Buffer[] = []
    for await (const c of req) parts.push(Buffer.from(c))
    const data = Buffer.concat(parts).toString()
    res.writeHead(200, { 'content-type': 'application/json' })
    if (req.url === '/files') {
      const filename = /filename="([^"]+)"/.exec(data)?.[1]
      sent.push(data)
      res.end(JSON.stringify({ filename, id: 'file-api-test123', bytes: 8, purpose: 'user_data' }))
      return
    }
    const body = JSON.parse(data)
    const text = JSON.stringify(body.messages.at(-1)).includes('file-api-test123')
      ? '已收到所选原件'
      : '没有整份解析'
    res.end(
      JSON.stringify({
        choices: [{ message: { role: 'assistant', content: text }, finish_reason: 'stop' }],
      }),
    )
  })
  srv.listen(0, '127.0.0.1')
  try {
    await once(srv, 'listening')
    const bind = srv.address()
    if (!bind || typeof bind === 'string') throw Error('local test server')
    const [origin, token] = host.url.split('#')
    const r = await page.request.post(origin + 'api', {
      headers: { Authorization: 'Bearer ' + token },
      data: {
        op: 'configure',
        input: {
          service: {
            name: '测试接入',
            endpoint: 'http://127.0.0.1:' + bind.port,
            api: 'deepseek',
            models: [{ id: 'deepseek-flash', name: 'DeepSeek V4.1 Flash', images: true }],
          },
          key: 'local-only',
        },
      },
    })
    expect(r.ok()).toBe(true)
    await page.setViewportSize({ width: 360, height: 720 })
    await visitWorkspace(page, host.url)
    const choose = page.waitForEvent('filechooser')
    await button(page, '添加附件').click()
    await (
      await choose
    ).setFiles(
      ['作业', '笔记', '草稿'].map((n, i) => ({
        name: n + '.md',
        mimeType: 'text/markdown',
        buffer: Buffer.from('sample-' + i),
      })),
    )
    await field(page).fill('解释所选原件')
    const opt = async () => {
      await button(page, '选择本条消息的模型和联网').click()
      await page.locator('.original-choice summary').click()
    }
    await opt()
    await page.getByLabel('笔记.md', { exact: true }).check()
    await noClipping(page)
    await snap(page, 'parse-original')
    await button(page, '关闭选择').click()
    await button(page, '移除 作业.md').click()
    await expect(page.getByText('将交给服务解析 1 份原件')).toBeVisible()
    expect(sent).toHaveLength(0)
    await page.reload()
    await expect(field(page)).toHaveValue('解释所选原件')
    await expect(page.getByText('将交给服务解析 1 份原件')).toHaveCount(0)
    await opt()
    await expect(page.getByLabel('笔记.md', { exact: true })).not.toBeChecked()
    await page.getByLabel('笔记.md', { exact: true }).check()
    await button(page, '关闭选择').click()
    await button(page, '发送').click()
    await expect(page.locator('main .assistant .markup')).toContainText('已收到所选原件')
    expect(sent).toHaveLength(1)
    expect(sent[0]).toContain('sample-1')
    expect(sent[0]).not.toContain('sample-2')
    await expect.poll(() => removed).toEqual(['/files/file-api-test123'])
  } finally {
    srv.close()
  }
})
