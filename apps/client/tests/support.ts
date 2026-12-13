import { expect, test as base, type Page, type TestInfo } from '@playwright/test'
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import { createServer } from 'node:http'
import { access, mkdtemp, readFile, realpath, rm } from 'node:fs/promises'
import { basename, dirname, join, resolve } from 'node:path'
import { tmpdir } from 'node:os'

const bin =
  process.env.PA_APP ||
  join(
    process.env.CARGO_TARGET_DIR || resolve('../../target'),
    'debug',
    process.platform === 'win32' ? 'personal-agent.exe' : 'personal-agent',
  )
type Host = {
  base: string
  url: string
  data: string
  start: () => Promise<void>
  stop: () => Promise<void>
}
type Mock = {
  lookups: { source: string; q: string | null }[]
  url: string
  calls: Record<string, unknown>[]
}

async function launchHost(use: (h: Host) => Promise<void>, testInfo: TestInfo) {
  const lab = await realpath(process.env.PA_LAB || tmpdir())
  const data = await mkdtemp(join(lab, 'pa-ui-'))
  let task: ReturnType<typeof spawn> | undefined
  let cycle = 0
  const host: Host = {
    data,
    base: '',
    url: '',
    async start() {
      const file = join(data, 'run-' + cycle++)
      await access(bin)
      const process = spawn(bin, ['--data-dir', data, '--ready-file', file, '--headless'], {
        windowsHide: true,
      })
      task = process
      let error = ''
      process.stderr.on('data', (buf) => {
        error += String(buf)
      })
      await expect
        .poll(
          async () => {
            if (process.exitCode !== null) throw Error('Service exited ' + error)
            host.url = await readFile(file, 'utf8').catch(() => '')
            return host.url.length
          },
          { timeout: 12000 },
        )
        .toBeGreaterThan(40)
      host.base = host.url.split('#')[0]
    },
    async stop() {
      if (task && task.exitCode === null && !task.killed) {
        const exited = once(task, 'exit')
        task.kill()
        await exited
      }
    },
  }
  try {
    await host.start()
    await use(host)
  } finally {
    await host.stop()
    if (testInfo.status !== testInfo.expectedStatus || process.env.PA_KEEP_TEST_DATA === '1') {
      console.log('Test data in ' + data)
    } else {
      // Only remove this fixture's own directory, after its child has exited.
      if (
        dirname(data) !== lab ||
        !/^pa-ui-[A-Za-z0-9]{6}$/.test(basename(data)) ||
        (await realpath(data)) !== data
      )
        throw new Error('Unexpected test directory')
      await rm(data, { recursive: true, maxRetries: 5, retryDelay: 150 })
    }
  }
}
export const test = base.extend<{ host: Host; peer: Host; additional: Host; provider: Mock }>({
  host: async ({}, use, testInfo) => launchHost(use, testInfo),
  peer: async ({}, use, testInfo) => launchHost(use, testInfo),
  additional: async ({}, use, testInfo) => launchHost(use, testInfo),
  provider: async ({}, use) => {
    const calls: Record<string, unknown>[] = []
    const lookups: Mock['lookups'] = []
    const mock = createServer(async (req, res) => {
      if (req.url?.startsWith('/v1/engine') && req.url.endsWith('/search')) {
        const source = req.url.split('/')[2]
        let form = ''
        for await (const data of req) form += data
        const args = new URLSearchParams(form)
        if (req.method !== 'POST' || args.get('format') !== 'json' || args.size !== 2) {
          res.writeHead(400).end()
          return
        }
        lookups.push({ source, q: args.get('q') })
        if (source === 'engineContest') {
          res.writeHead(200, { 'Content-Type': 'application/json' }).end(
            JSON.stringify({
              results: [
                {
                  title: '星海杯报名通知',
                  url: 'https://other.example.org/a',
                  content: '提到了星光杯',
                },
                {
                  title: '2020年星光杯报名通知',
                  url: 'https://event.example.org/past',
                  content: '历年资料',
                },
                {
                  title: '关于星光杯报名的通知',
                  url: 'https://event.example.org/news',
                  content: '组委会公布了新的报名时间。',
                },
              ],
            }),
          )
          return
        }
        if (source === 'engineB' && lookups.filter((s) => s.source === source).length === 1) {
          res.writeHead(504).end('private-server-error')
          return
        }
        const a = {
          title: '开放公告',
          url: 'https://library.example.org/a?utm_source=' + source,
          content: '七点到九点开放',
        }
        const b = {
          title: '开放日历',
          url: 'https://library.example.org/b',
          content: '周六下午开放',
        }
        const c = { title: '闭馆安排', url: 'https://library.example.org/c', content: '周一休息' }
        res.writeHead(200, { 'Content-Type': 'application/json' }).end(
          JSON.stringify({
            results:
              source === 'engineNews'
                ? lookups.filter((x) => x.source === 'engineNews').length > 1
                  ? [
                      a,
                      {
                        title: '新馆周五延长开放',
                        content: '新馆本周五开放到晚上九点。',
                        url: 'https://library.example.org/latest',
                      },
                    ]
                  : [a]
                : source === 'engineA'
                  ? [a, b]
                  : source === 'engineB'
                    ? [a, c]
                    : [b, c],
          }),
        )
        return
      }
      if (req.url === '/v1/models') {
        res.writeHead(200, { 'Content-Type': 'application/json' })
        res.end(
          JSON.stringify({
            data: [
              {
                id: 'reader',
                name: '阅读模型',
                tools: ['web_search'],
                effort: { supported_levels: ['low', 'medium', 'high'] },
              },
              {
                id: 'alternate',
                name: '长名称用于检测窄屏时会不会挤掉发送和附件按钮的模型',
                input_modalities: ['text', 'image'],
              },
            ],
          }),
        )
        return
      }
      if (req.url === '/v1/chat/completions' || req.url === '/v1/responses') {
        let bytes = ''
        for await (const data of req) bytes += data
        const body = JSON.parse(bytes)
        calls.push(body)
        const question = JSON.stringify((body.input || body.messages).at(-1))
        const messages = body.input || body.messages
        if (messages[0].role === 'system') {
          const last = messages.at(-1).content as string
          const state = JSON.parse(
            last.split('这项工作的记录（含补充要求、待核对材料和回执）\n').at(-1)!,
          )
          const item = state.本次分工
          const guided = state.补充要求.at(-1)
          const receipts = state.设备回执
          let text = ''
          if (guided) text = '按新要求只列出周末日期。'
          else if (receipts.length)
            text =
              '根据设备回执，' +
              (receipts.at(-1).实际状态 === 'completed'
                ? '平均值为 ' + receipts.at(-1).原始输出节选.trim().split('\n').at(-1)
                : '未执行计算。')
          else if (question.includes('另做一份简介')) {
            await new Promise((r) => setTimeout(r, 4200))
            text = '另一份简介已经返回。'
          } else if (question.includes('算平均流量')) {
            /* use the real tool response below */
          } else if (item) {
            await new Promise((r) =>
              setTimeout(r, item === '对照时间' ? 120 : question.includes('稍等') ? 6000 : 570),
            )
            text = item === '对照时间' ? '周五截止' : '费用 30 元'
          } else if (!state.已收到的分析结果.length || question.includes('反复核对')) {
            text = JSON.stringify({ action: 'divide', jobs: ['对照时间', '对照费用'] })
          } else {
            text = JSON.stringify({
              action: 'done',
              answer: state.已收到的分析结果.map((s: { 返回: string }) => s.返回).join('，') + '。',
            })
          }
          if (text) {
            if (res.destroyed) return
            res.writeHead(200, { 'Content-Type': 'application/json' })
            res.end(
              JSON.stringify(
                body.input
                  ? {
                      status: 'completed',
                      output: [{ type: 'message', content: [{ type: 'output_text', text }] }],
                    }
                  : { choices: [{ message: { content: text }, finish_reason: 'stop' }] },
              ),
            )
            return
          }
        }
        if (question.includes('拒绝访问')) {
          res.writeHead(401)
          res.end('never-show-this')
          return
        }
        if (question.includes('慢回答')) await new Promise((r) => setTimeout(r, 1300))
        const plot =
          'import csv, io\nrows = csv.reader(io.StringIO(input_data.decode("utf-8-sig")))\nnext(rows)\nprint("时间 (s),读数 (mV),两倍读数")\nfor t, value in rows:\n    print(t, value, float(value)*2, sep=",")'
        const answer = question.includes('给我单页示例')
          ? '请先看这份网页。\n\n```html\n<h1>Weekday</h1><button>Monday</button>\n```'
          : question.includes('返回绘图代码')
            ? '请选一份读数。\n\n```python\n' + plot + '\n```'
            : question.includes('只要代码')
              ? '试试下面的代码。\n\n```python\nprint(6 * 7)\n```'
              : question.includes('七点')
                ? '读书会在 **七点** 开始。'
                : '已收到。请看[原文](https://example.org/info)。'
        res.writeHead(200, { 'Content-Type': 'text/event-stream' })
        const write = (msg: unknown) => res.write('data: ' + JSON.stringify(msg) + '\n\n')
        if (
          (question.includes('算平均流量') || question.includes('画变化曲线')) &&
          JSON.stringify(body.tools || []).includes('propose_python')
        ) {
          const args = JSON.stringify(
            question.includes('画变化曲线')
              ? { device: 'device_1', title: '按时间整理读数', code: plot }
              : {
                  device: 'device_1',
                  title: '计算平均流量',
                  code: 'from statistics import mean\nimport time\nprint("已读取 4 天")\ntime.sleep(1.5)\nprint(mean([62, 71, 85, 90]))',
                },
          )
          if (body.input) {
            write({
              type: 'response.completed',
              response: {
                output: [
                  {
                    type: 'function_call',
                    name: 'propose_python',
                    arguments: args,
                    status: 'completed',
                  },
                ],
              },
            })
          } else {
            write({
              choices: [
                {
                  delta: {
                    tool_calls: [
                      {
                        index: 0,
                        function: { name: 'propose_python', arguments: args.slice(0, 39) },
                      },
                    ],
                  },
                },
              ],
            })
            write({
              choices: [
                {
                  delta: { tool_calls: [{ index: 0, function: { arguments: args.slice(39) } }] },
                  finish_reason: 'tool_calls',
                },
              ],
            })
            res.write('data: [DONE]\n\n')
          }
          res.end()
          return
        }
        if (body.input) {
          write({ type: 'response.output_text.delta', delta: answer })
          if (
            question.includes('查原文') &&
            body.tools?.some((t: { type: string }) => t.type === 'web_search')
          ) {
            write({
              type: 'response.completed',
              response: {
                output: [
                  { type: 'web_search_call', status: 'completed' },
                  {
                    type: 'message',
                    content: [
                      {
                        type: 'output_text',
                        text: '图书馆七点开放。',
                        annotations: [
                          {
                            type: 'url_citation',
                            title: '开放公告',
                            url: 'https://library.example.org/a',
                            start_index: 0,
                            end_index: 7,
                          },
                        ],
                      },
                    ],
                  },
                ],
              },
            })
          } else write({ type: 'response.completed' })
        } else {
          write({ choices: [{ delta: { content: answer } }] })
          res.write('data: [DONE]\n\n')
        }
        res.end()
        return
      }
      res.writeHead(404)
      res.end()
    })
    mock.listen(0, '127.0.0.1')
    await once(mock, 'listening')
    const address = mock.address()
    if (!address || typeof address === 'string') throw Error('Local test port')
    try {
      await use({ url: 'http://127.0.0.1:' + address.port + '/v1', calls, lookups })
    } finally {
      mock.closeAllConnections()
      mock.close()
    }
  },
})
export { expect }
export const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true })
export const field = (page: Page) => page.getByRole('textbox', { name: '发送消息', exact: true })
export const dialog = (page: Page) => page.getByRole('dialog').last()
// Exercise the same first-run controls as a user choosing this computer as
// their home server. Clients joining another device use the unmodified start page.
export async function visitWorkspace(page: Page, url: string) {
  await page.goto(url)
  const root = page.locator('main')
  await expect(root).toBeVisible()
  if (await root.locator('.start-box').count()) {
    await button(page, '在本机创建主服务').click()
    await button(page, '创建主服务').click()
  }
  await expect(page.locator('main:not(.start)')).toBeVisible()
}
export async function setup(page: Page, endpoint: string, name = '本机阅读', protocol = 'chat') {
  await button(page, '接入模型').last().click()
  await button(page, '其他服务').click()
  await page.getByLabel('服务名称').fill(name)
  await page.getByLabel('接口类型').selectOption(protocol)
  await page.getByLabel('服务地址').fill(endpoint)
  await button(page, '读取模型列表').click()
  await button(page, '阅读模型').click()
  await page.getByRole('button', { name: /长名称用于/ }).click()
  await button(page, '保存 2 个模型').click()
}
export async function nav(page: Page) {
  // Wait for the page, not the navigation drawer, before choosing a layout.
  await expect(page.getByRole('main')).toBeVisible()
  if (await button(page, '打开导航').isVisible()) await button(page, '打开导航').click()
}
export async function project(page: Page, title: string) {
  await nav(page)
  await button(page, '新建项目').click()
  await page.getByLabel('项目名称').fill(title)
  await dialog(page).getByRole('button', { name: '创建项目' }).click()
  await expect(page.locator('main .title')).toContainText(title)
  await expect(field(page)).toBeEditable()
}
export async function snap(page: Page, name: string) {
  if (process.env.PA_SHOTS)
    await page.screenshot({
      path: join(process.env.PA_SHOTS, name + '.png'),
      animations: 'disabled',
    })
}
export async function noClipping(page: Page) {
  const failures = () =>
    page.locator('button:visible').evaluateAll((nodes) =>
      nodes
        .filter((node) => {
          const r = node.getBoundingClientRect()
          return (
            r.width < 1 ||
            r.x < -1 ||
            r.right > innerWidth + 1 ||
            node.scrollWidth > node.clientWidth + 2
          )
        })
        .map((node) => ({
          label: node.getAttribute('aria-label') || node.textContent,
          x: node.getBoundingClientRect().x,
          right: node.getBoundingClientRect().right,
          width: node.clientWidth,
          scroll: node.scrollWidth,
          window: innerWidth,
        })),
    )
  // Check settled geometry. A newly mounted sheet can still be animating when its text appears.
  await expect.poll(failures, { timeout: 1500 }).toEqual([])
}
