import {
  expect,
  test as base,
  type Page,
  type TestInfo,
  type BrowserContext,
} from '@playwright/test'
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
  calculations: Map<string, string>
  lookups: { source: string; q: string | null }[]
  url: string
  calls: Record<string, unknown>[]
}

async function launchHost(
  use: (h: Host) => Promise<void>,
  testInfo: TestInfo,
  context: BrowserContext,
) {
  const lab = await realpath(process.env.PA_LAB || tmpdir())
  const data = await mkdtemp(join(lab, 'pa-ui-'))
  let task: ReturnType<typeof spawn> | undefined
  let hostDiagnostics = ''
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
      hostDiagnostics = ''
      process.stderr.on('data', (buf) => {
        error += String(buf)
        hostDiagnostics += String(buf)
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
    // Wait for any in-flight platform overrides before stopping even the
    // first peer. A module-level afterEach can belong to a different spec.
    if (!testInfo.errors.length) {
      await Promise.all(context.pages().map((page) => page.unrouteAll({ behavior: 'wait' })))
    }
  } finally {
    const exitedBeforeStop = task && (task.exitCode !== null || task.signalCode !== null)
      ? `exit=${task.exitCode}, signal=${task.signalCode}`
      : ''
    await host.stop()
    if (hostDiagnostics || exitedBeforeStop) {
      console.log(`Test host diagnostics (${exitedBeforeStop || 'running until fixture teardown'}):\n${hostDiagnostics || '(no stderr captured)'}`)
    }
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
  host: async ({ context }, use, testInfo) => launchHost(use, testInfo, context),
  peer: async ({ context }, use, testInfo) => launchHost(use, testInfo, context),
  additional: async ({ context }, use, testInfo) => launchHost(use, testInfo, context),
  provider: async ({}, use) => {
    const calls: Record<string, unknown>[] = []
    const calculations = new Map<string, string>()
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
                supports_persistent_reasoning: true,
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
        const messages = body.input || body.messages
        const question = JSON.stringify(messages.at(-1))
        if (question.includes('普通核对测试') || messages.at(-1).tool_call_id === 'review-lanes') {
          const isJob = question.includes('本次只核对以下事项')
          const report = messages.at(-1).tool_call_id === 'review-lanes'
          const canReview = JSON.stringify(body.tools || []).includes('review_in_parallel')
          const content = report
            ? question.includes('五天') && question.includes('包住宿')
              ? '结果已汇总。'
              : '缺少记录。'
            : isJob
              ? question.includes('核对时间')
                ? '五天'
                : '包住宿'
              : canReview
                ? ''
                : '独立回答。'
          const reply = content
            ? { content }
            : {
                content: null,
                tool_calls: [
                  {
                    id: 'review-lanes',
                    type: 'function',
                    function: {
                      name: 'review_in_parallel',
                      arguments: JSON.stringify({
                        jobs: question.includes('指定用途')
                          ? [
                              { kind: 'research', title: '核对时间' },
                              { kind: 'check', title: '核对待遇' },
                            ]
                          : ['核对时间', '核对待遇'],
                      }),
                    },
                  },
                ],
              }
          res.writeHead(200, { 'Content-Type': 'application/json' })
          res.end(
            JSON.stringify({
              choices: [{ message: reply, finish_reason: content ? 'stop' : 'tool_calls' }],
            }),
          )
          return
        }
        if (body.input && question.includes('原生推进界面')) {
          const persistent = body.reasoning?.experimental?.persistent
          const text = JSON.stringify({
            action: 'done',
            answer: persistent ? '收到原生请求' : '收到分步请求',
          })
          res.writeHead(200, { 'Content-Type': 'application/json' })
          res.end(
            JSON.stringify({
              status: 'completed',
              output: [
                ...(persistent
                  ? [
                      {
                        type: 'reasoning_deadline',
                        deadline: new Date(Date.now() + 86_400_000).toISOString(),
                        reason: 'activated',
                      },
                    ]
                  : []),
                {
                  type: 'message',
                  role: 'assistant',
                  phase: 'final_answer',
                  content: [{ type: 'output_text', text }],
                },
              ],
            }),
          )
          return
        }
        if (
          messages[0].role === 'system' &&
          question.includes('这项工作的记录（含补充要求、待核对材料和回执）')
        ) {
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
        if (question.includes('修改目录内的曲线')) {
          const steps = [
            ['open_folder', { file: 'demo.zip' }],
            [
              'edit_file',
              { file: 'src/chart.py', before: 'total * 1', after: 'total * 2', reason: '高度加倍' },
            ],
            ['remove_work_file', { path: 'old.txt', reason: '移除过期说明' }],
          ] as const
          res.writeHead(200, { 'Content-Type': 'application/json' })
          res.end(
            JSON.stringify({
              choices: [
                {
                  message: {
                    role: 'assistant',
                    content: null,
                    tool_calls: steps.map(([name, args], i) => ({
                      id: 'tool-' + i,
                      type: 'function',
                      function: { name, arguments: JSON.stringify(args) },
                    })),
                  },
                  finish_reason: 'tool_calls',
                },
              ],
            }),
          )
          return
        }
        if (
          question.includes('用登记工具试读温度') ||
          question.includes('用已接入的服务查询温度') ||
          question.includes('把记录中的红改成蓝') ||
          question.includes('制作测点说明文件') ||
          question.includes('执行自动验证算术')
        ) {
          const edit = question.includes('红改成蓝')
          const check = question.includes('执行自动验证算术')
          const device = question.includes('用登记工具试读温度')
          const mcp = question.includes('用已接入的服务查询温度')
          const tool = mcp
            ? 'propose_mcp_tool'
            : device
              ? 'propose_device_tool'
              : check
                ? 'run_python'
                : edit
                  ? 'edit_file'
                  : 'write_file'
          const args = mcp
            ? {
                action: 'device_1_action_1',
                arguments: JSON.stringify({ location: '车间 2', unit: '℃' }),
              }
            : device
              ? { action: 'device_1_action_1' }
              : check
                ? {
                    code: "n=sum([2,3,7]);print('result =',n);emit('计算输出.txt',str(n)+' 测试输出')",
                    inputs: [],
                  }
                : edit
                  ? { file: '说明.txt', before: '红色', after: '蓝色', reason: '按要求修改颜色' }
                  : {
                      path: '测点.md',
                      content: '# 测点说明\\n真实结果 415',
                      append: false,
                      deliver: true,
                    }
          res.writeHead(200, { 'Content-Type': 'application/json' })
          res.end(
            JSON.stringify({
              choices: [
                {
                  message: {
                    role: 'assistant',
                    content: null,
                    tool_calls: [
                      {
                        id: 'tool-test',
                        type: 'function',
                        function: { name: tool, arguments: JSON.stringify(args) },
                      },
                    ],
                  },
                  finish_reason: 'tool_calls',
                },
              ],
            }),
          )
          return
        }
        if (question.includes('拒绝访问')) {
          res.writeHead(401)
          res.end('never-show-this')
          return
        }
        if (question.includes('暂缓答复') && !question.includes('改成两行')) {
          await new Promise((r) => setTimeout(r, 11000))
          if (res.destroyed) return
        }
        if (question.includes('慢回答')) await new Promise((r) => setTimeout(r, 1300))
        const plot =
          'import csv, io\nrows = csv.reader(io.StringIO(input_data.decode("utf-8-sig")))\nnext(rows)\nprint("时间 (s),读数 (mV),两倍读数")\nfor t, value in rows:\n    print(t, value, float(value)*2, sep=",")'
        const answer =
          question.includes('做这次计算') && question.includes('703')
            ? '37 × 19 = 703，计算结果与程序输出一致。'
            : question.includes('示例推导')
              ? '展开各步\n\n\\begin{align*}\nx &= y+1 \\\\\ny &= 3\n\\end{align*}\n\n然后求解\n\n\\begin{equation*}S=a_1+a_2+a_3+a_4+a_5+a_6+a_7+a_8+a_9+a_{10}\\end{equation*}\n\n示例代码 `\\begin{matrix}a\\end{matrix}`'
              : question.includes('光学演示')
                ? '在空气中，焦距为 \\(f\\)，光学功率为 $\\Phi=1/f$。\n\n**薄透镜成像公式**\n\n\\[\n\\frac{1}{f}=\\frac{1}{u}+\\frac{1}{v}\n\\]\n\n对应的光线传递矩阵为\n\n$$\\begin{bmatrix}1&0\\\\-1/f&1\\end{bmatrix}$$\n\n级联两个透镜\n\n$$\nM = \\begin{pmatrix}1&0\\\\-1/f_2&1\\end{pmatrix}\\begin{pmatrix}1&d\\\\0&1\\end{pmatrix}\\begin{pmatrix}1&0\\\\-1/f_1&1\\end{pmatrix}=\\begin{pmatrix}A&B\\\\C&D\\end{pmatrix}\n$$'
                : question.includes('公式边界')
                  ? '用例 `$a^2$`，花费 $5 到 $10。\n\n```python\ns = r"\\(E=mc^2\\)"\n```\n\n保留 $\\notARealCommand{x}$ 和 $\\href{javascript:foo}{点我}$。最后 $a+b$。'
                  : question.includes('给我单页示例')
                    ? '请先看这份网页。\n\n```html\n<h1>Weekday</h1><button>Monday</button>\n```'
                    : question.includes('返回绘图代码')
                      ? '请选一份读数。\n\n```python\n' + plot + '\n```'
                      : question.includes('只要代码')
                        ? '试试下面的代码。\n\n```python\nprint(6 * 7)\n```'
                        : JSON.stringify(
                              messages.filter((m: { role: string }) => m.role === 'user'),
                            ).includes('七点')
                          ? '读书会在 **七点** 开始。'
                          : '已收到。请看[原文](https://example.org/info)。'
        res.writeHead(200, { 'Content-Type': 'text/event-stream' })
        const write = (msg: unknown) => res.write('data: ' + JSON.stringify(msg) + '\n\n')
        const calculation = calculations.get(messages.at(-1).content)
        if (
          (calculation || question.includes('算平均流量') || question.includes('画变化曲线')) &&
          JSON.stringify(body.tools || []).includes('propose_python')
        ) {
          const args = JSON.stringify(
            calculation
              ? { device: 'device_1', title: '手机计算', code: calculation }
              : question.includes('画变化曲线')
                ? { device: 'device_1', title: '按时间整理读数', code: plot }
                : {
                    device: 'device_1',
                    title: question.includes('开发板复测') ? '开发板复测' : '计算平均流量',
                    code:
                      'from statistics import mean\nimport time\nprint("已读取 4 天")\ntime.sleep(1.5)\nprint(mean([62, 71, 85, 90]))' +
                      (question.includes('附文件') ? '\nemit("原始流量.txt", "62 71 85 90")' : ''),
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
      await use({ url: 'http://127.0.0.1:' + address.port + '/v1', calls, lookups, calculations })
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
    await button(page, '将本机设为主设备').click()
    await button(page, '设为主设备').click()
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

export function nonWorkspaceTools(call: Record<string, unknown>) {
  const allowed = new Set([
    'review_in_parallel',
    'list_files',
    'read_file',
    'find_in_files',
    'write_file',
    'edit_file',
    'read_work_file',
    'open_folder',
    'find_work_files',
    'remove_work_file',
    'read_archive',
    'recall',
    'read_media',
    'open_page',
  ])
  return (
    (call.tools || []) as { type: string; name?: string; function?: { name: string } }[]
  ).filter((t) => t.type !== 'function' || !allowed.has(t.name || t.function?.name || ''))
}
