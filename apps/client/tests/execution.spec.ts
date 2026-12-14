import { writeFile } from 'node:fs/promises'
import { nonWorkspaceTools } from './support'
import { visitWorkspace, project } from './support'
import { test, expect, button, field, dialog, setup, nav, snap, noClipping } from './support'
import type { Page } from '@playwright/test'

async function executor(page: Page) {
  await nav(page)
  await button(page, '设置').click()
  await button(page, '我的设备').click()
  await page.locator('.device-item').filter({ hasText: '本机' }).click()
  await expect(dialog(page)).toContainText('逐次确认')
  await page.getByLabel('作为执行端').click()
  await expect(page.getByLabel('作为执行端')).toBeChecked({ timeout: 12000 })
  await button(page, '关闭').click()
}

test('没有开放设备时，代码块仍可阅读，能找到应该从哪里设置', async ({ page, host, provider }) => {
  await page.setViewportSize({ width: 360, height: 720 })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await field(page).fill('只要代码')
  await button(page, '发送').click()
  await button(page, '在设备上运行').click()
  await expect(dialog(page)).toContainText('没有可用的执行端')
  await expect(button(page, '仅允许这次')).toHaveCount(0)
  await page.keyboard.press('Escape')
  await expect(page.locator('article pre')).toContainText('print(6 * 7)')
  expect(nonWorkspaceTools(provider.calls[0])).toEqual([])
  await noClipping(page)
})

test.describe('@executor 已通过隔离检查的桌面安装', () => {
  test.skip(!process.env.PA_TEST_SANDBOX, '需要支持隔离运行的完整版')
  test('手机退出授权界面保留草稿。拒绝后可以发起新请求并看到真实输出', async ({
    page,
    host,
    provider,
  }) => {
    test.setTimeout(55000)
    await visitWorkspace(page, host.url)
    await setup(page, provider.url)
    await executor(page)
    await page.setViewportSize({ width: 390, height: 800 })
    await field(page).fill('请算平均流量')
    await button(page, '发送').click()
    const open = page.getByRole('button', { name: /等你确认/ })
    await expect(open).toBeVisible()
    await field(page).fill('下一件事')
    await open.click()
    await expect(dialog(page)).toContainText('print(mean(')
    await snap(page, 'phone-once')
    await noClipping(page)
    await page.keyboard.press('Escape')
    await expect(open).toBeVisible()
    await expect(field(page)).toHaveValue('下一件事')
    await button(page, '设备进度').click()
    await button(page, '跳过').click()
    await expect(page.locator('main .result-entry')).toContainText('已跳过')
    await field(page).fill('再算平均流量')
    await button(page, '发送').click()
    await open.click()
    await page.setViewportSize({ width: 320, height: 635 })
    await noClipping(page)
    await button(page, '仅允许这次').click()
    await expect(page.locator('.result-entry').last()).toContainText('已读取 4 天', {
      timeout: 12000,
    })
    await expect(page.locator('.result-entry').last()).toContainText('已完成', { timeout: 12000 })
    await expect(page.locator('.result-entry').last()).toContainText('77')
    await snap(page, 'narrow-run')
    await noClipping(page)
    await button(page, '设备进度').click()
    await expect(dialog(page).locator('.result-entry')).toHaveCount(2)
    expect(provider.calls).toHaveLength(2)
  })
  test('电脑从普通的 Python 代码块发起一次计算，返回原回答，重开后仍有结果', async ({
    page,
    host,
    provider,
  }) => {
    test.setTimeout(42000)
    await visitWorkspace(page, host.url)
    await setup(page, provider.url)
    await executor(page)
    await field(page).fill('只要代码')
    await button(page, '发送').click()
    await button(page, '在设备上运行').click()
    await dialog(page)
      .getByRole('button', { name: /Python 3/ })
      .click()
    await expect(dialog(page)).toContainText('隔离环境')
    await snap(page, 'manual-run')
    await button(page, '仅允许这次').click()
    await expect(page.locator('main .result-entry')).toContainText('42', { timeout: 12000 })
    await page.reload()
    await nav(page)
    await page
      .getByRole('button', { name: /只要代码/ })
      .first()
      .click()
    await expect(page.locator('main .result-entry')).toContainText('42')
    await button(page, '设备进度').click()
    await expect(dialog(page)).toContainText('已完成')
    await dialog(page).getByText('查看代码和时间').click()
    await expect(dialog(page)).toContainText('print(6 * 7)')
    await noClipping(page)
  })
})

test('自动验证与向设备派发分开授权，运行记录和产出可核对', async ({ page, host, provider }) => {
  test.skip(!process.env.PA_TEST_SANDBOX, '需要隔离运行环境')
  test.setTimeout(55000)
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await nav(page)
  await button(page, '设置').click()
  await button(page, '我的设备').click()
  await page.locator('.device-item').filter({ hasText: '本机' }).click()
  await expect(page.getByLabel('允许助手自动验证')).toHaveCount(0)
  await page.getByLabel('作为执行端').click()
  const allow = page.getByLabel('允许助手自动验证')
  await expect(allow).toBeVisible({ timeout: 12000 })
  await expect(allow).not.toBeChecked()
  await allow.click()
  await expect(allow).toBeChecked()
  await snap(page, 'check-grant')
  const option = page.getByText('添加常用 Python 依赖', { exact: true })
  await expect(option).toBeVisible()
  await option.click()
  await expect(button(page, '下载并校验')).toBeEnabled()
  await expect(page.locator('.python-pack').filter({ has: option })).toContainText('sympy')
  await option.click()
  const node = page.getByText('添加Node.js', { exact: true })
  await node.click()
  await expect(page.locator('.python-pack').filter({ has: node })).toContainText('TypeScript')
  await expect(button(page, '下载并校验')).toBeEnabled()
  await node.click()
  await button(page, '关闭').click()
  await page.setViewportSize({ width: 360, height: 760 })
  await field(page).fill('执行自动验证算术')
  await button(page, '发送').click()
  await button(page, '计算输出.txt').click({ timeout: 16500 })
  await expect(dialog(page)).toContainText('12 测试输出')
  await button(page, '关闭').click()
  await button(page, '查看依据').click()
  await dialog(page)
    .getByText(/工作记录 · 1 步/)
    .click()
  await dialog(page)
    .getByText(/隔离运行 · 正常退出/)
    .click()
  await expect(dialog(page)).toContainText('result = 12')
  await expect(button(page, '复制验证代码')).toBeVisible()
  await noClipping(page)
  await snap(page, 'check-evidence')
  expect(provider.calls).toHaveLength(2)
})

test('确认一次执行时可要求同一模型解读输出，不追加文件或下一项任务', async ({
  page,
  host,
  provider,
}) => {
  test.skip(!process.env.PA_TEST_SANDBOX, '需要隔离运行环境')
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await executor(page)
  await page.setViewportSize({ width: 320, height: 635 })
  const text = '做这次计算'
  provider.calculations.set(text, 'print(37*19)')
  await field(page).fill(text)
  await button(page, '发送').click()
  await page.getByRole('button', { name: /等你确认/ }).click()
  const explain = dialog(page).getByRole('checkbox', { name: /解读一次/ })
  await expect(explain).not.toBeChecked()
  await explain.check()
  await noClipping(page)
  await snap(page, 'readout-approve')
  await button(page, '仅允许这次').click()
  await expect(page.locator('main .reading-result')).toContainText('37 × 19 = 703', {
    timeout: 18000,
  })
  await expect(page.locator('main .result-entry')).toHaveCount(1)
  expect(provider.calls).toHaveLength(2)
  expect(JSON.stringify(provider.calls[1])).toContain('703')
  await noClipping(page)
  await snap(page, 'readout-result')
  await button(page, '打开运行结果').click()
  await expect(dialog(page)).toContainText('结果解读')
})

test('手机派发任意格式数据的一段，运行结果中的文件可直接打开', async ({ page, host, provider }) => {
  test.skip(!process.env.PA_TEST_SANDBOX, '需要隔离运行环境')
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await executor(page)
  await project(page, '原始读数')
  await page.setViewportSize({ width: 360, height: 760 })
  await button(page, '项目资料').click()
  const picker = page.waitForEvent('filechooser')
  await button(page, '上传资料').click()
  const raw = Buffer.alloc(1048576 + 95, 0)
  raw.write('tangent 37', 1048572, 'utf8')
  await (
    await picker
  ).setFiles({ name: '原件.test-set', mimeType: 'application/octet-stream', buffer: raw })
  await expect(dialog(page)).toContainText('原件.test-set', { timeout: 12000 })
  await button(page, '关闭').click()
  const prompt = '读取编号'
  provider.calculations.set(
    prompt,
    "data = input_file.read()\nprint('got',len(data))\nemit('片段.txt',data)",
  )
  await field(page).fill(prompt)
  await button(page, '发送').click()
  await page.getByRole('button', { name: /等你确认/ }).click()
  await expect(button(page, '仅允许这次')).toBeDisabled()
  await dialog(page).getByRole('combobox').selectOption({ index: 1 })
  await dialog(page).getByLabel('只发送指定片段').check()
  await dialog(page).getByLabel('起点（从 0 开始）').fill('1048572')
  await expect(button(page, '仅允许这次')).toBeDisabled()
  await dialog(page).getByLabel('字节数').fill('10')
  await expect(button(page, '仅允许这次')).toBeEnabled()
  await noClipping(page)
  await snap(page, 'byte-window')
  await button(page, '仅允许这次').click()
  await expect(page.locator('main .result-entry')).toContainText('got 10', { timeout: 16000 })
  await button(page, '片段.txt').click()
  await expect(dialog(page)).toContainText('tangent 37')
  await noClipping(page)
})

test('@executor 登记的真实程序明确影响，在窄屏上确认后执行且可撤销登记', async ({
  page,
  host,
  provider,
}, testInfo) => {
  test.skip(!process.env.PA_TEST_SANDBOX)
  test.setTimeout(55000)
  const file = testInfo.outputPath('read-qa.py')
  await writeFile(file, "print('measured=21.0')\n")
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  const details = async () => {
    await nav(page)
    await button(page, '设置').click()
    await button(page, '我的设备').click()
    await page.locator('.device-item').filter({ hasText: '本机' }).click()
    await dialog(page).locator('summary').filter({ hasText: '本机工具' }).click()
  }
  await details()
  await button(page, '登记本机工具').click()
  await page.getByLabel('工具名称').fill('试读温度')
  await page.getByLabel('程序完整路径').fill(file)
  await page.getByLabel('实际影响').fill('打开测温仪并记录一次')
  await page.getByLabel('最长运行秒数').fill('45')
  await button(page, '确认登记').click()
  await expect(button(page, '移除工具')).toBeVisible()
  await page.getByLabel('作为执行端').click()
  await expect(page.getByLabel('作为执行端')).toBeChecked({ timeout: 12000 })
  await button(page, '关闭').click()
  await page.setViewportSize({ width: 320, height: 630 })
  await field(page).fill('用登记工具试读温度')
  await button(page, '发送').click()
  await page.getByRole('button', { name: /等你确认/ }).click()
  const d = dialog(page)
  await expect(d).toContainText('打开测温仪并记录一次')
  await expect(d).toContainText('45 秒')
  await expect(d).not.toContainText('不联网')
  await expect(d).not.toContainText('20 秒')
  await expect(d.locator('pre')).toHaveCount(0)
  await noClipping(page)
  await snap(page, 'tool-permission')
  await button(page, '仅允许这次').click()
  await expect(page.locator('.result-entry').last()).toContainText('measured=21.0', {
    timeout: 12000,
  })
  await details()
  await button(page, '移除工具').click()
  await button(page, '确认移除工具').click()
  await expect(button(page, '移除工具')).toHaveCount(0)
  await noClipping(page)
})

test('@executor 只选择一个 MCP 工具，窄屏核对参数后调用，返回结果可查', async ({
  page,
  host,
  provider,
}, testInfo) => {
  test.skip(!process.env.PA_TEST_SANDBOX)
  test.setTimeout(51000)
  const file = testInfo.outputPath('climate-fixture.py')
  await writeFile(
    file,
    `import sys, json
for line in sys.stdin:
    data=json.loads(line)
    if 'id' not in data:continue
    response={'id':data['id'],'jsonrpc':'2.0'}
    if data['method']=='initialize':
        response['result']={'protocolVersion':'2025-11-25','serverInfo':{'name':'env','version':'1'},'capabilities':{'tools':{}}}
    elif data['method']=='tools/list':
        response['result']={'tools':[{'name':name,'inputSchema':{'type':'object','properties':{'location':{'type':'string','title':'位置'},'unit':{'type':'string','title':'单位'}}}} for name in ['get_temperature','never_exposed']]}
    elif data['method']=='tools/call':
        response['result']={'content':[{'type':'text','text':data['params']['arguments']['location']+' = 35.5℃'}]}
    else:
        response['error']={'code':-32601,'message':'unknown method'}
    print(json.dumps(response),flush=True)
`,
  )
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await nav(page)
  await button(page, '设置').click()
  await button(page, '我的设备').click()
  await page.locator('.device-item').filter({ hasText: '本机' }).click()
  await dialog(page).locator('summary').filter({ hasText: '本机工具' }).click()
  await button(page, '接入 MCP').click()
  await page.getByLabel('MCP 地址或程序路径').fill(file)
  await button(page, '读取工具列表').click()
  await page
    .getByRole('combobox', { name: '选择工具', exact: true })
    .selectOption('0', { timeout: 16000 })
  await page.getByLabel('工具名称').fill('读取传感器')
  await page.getByLabel('实际影响').fill('仅向本地测试程序查询温度')
  await button(page, '确认登记').click()
  await expect(button(page, '移除工具')).toBeVisible()
  await page.getByLabel('作为执行端').click()
  await expect(page.getByLabel('作为执行端')).toBeChecked({ timeout: 12000 })
  await button(page, '关闭').click()
  await page.setViewportSize({ width: 320, height: 660 })
  await field(page).fill('用已接入的服务查询温度')
  await button(page, '发送').click()
  await page.getByRole('button', { name: /等你确认/ }).click()
  const prompt = JSON.stringify(provider.calls[0])
  expect(prompt).toContain('get_temperature')
  expect(prompt).not.toContain('never_exposed')
  expect(prompt).not.toContain('climate-fixture.py')
  await expect(dialog(page)).toContainText('仅向本地测试程序查询温度')
  await expect(dialog(page).locator('.mcp-args dt')).toHaveCount(2)
  await expect(dialog(page).locator('.mcp-args dt').first()).toContainText('位置')
  await expect(dialog(page).locator('.mcp-args dd').first()).toContainText('车间 2')
  await noClipping(page)
  await snap(page, 'mcp-consent')
  await button(page, '仅允许这次').click()
  await expect(page.locator('.result-entry').last()).toContainText('车间 2 = 35.5℃', {
    timeout: 15000,
  })
})
