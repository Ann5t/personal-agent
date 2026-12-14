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
import { mkdir, writeFile } from 'node:fs/promises'
import { resolve } from 'node:path'

test('选择技能保留问题，项目技能跨端修改不会自动替换已选版本', async ({
  page,
  host,
  peer,
  provider,
  context,
  request,
}) => {
  await page.setViewportSize({ width: 360, height: 702 })
  await page.route('**/api', async (r) => {
    if (r.request().postDataJSON().op !== 'overview') return r.continue()
    const response = await r.fetch()
    await r.fulfill({ response, json: { ...(await response.json()), platform: 'android' } })
  })
  const [origin, token] = host.url.split('#')
  const local = async (data: Record<string, unknown>) => {
    const response = await request.post(origin + 'api/devices', {
      data,
      headers: { Authorization: 'Bearer ' + token },
    })
    expect(response.ok()).toBeTruthy()
    return response.json()
  }
  await local({ op: 'host', name: '家里的主设备', ip: '127.0.0.1' })
  const { code } = await local({ op: 'issue_code' })
  await page.goto(peer.url)
  await button(page, '连接电脑或服务器').click()
  await page.getByLabel('本机名称').fill('配对手机')
  await page.getByLabel('连接码', { exact: true }).fill(code)
  await button(page, '连接').click()
  await expect(field(page)).toBeEditable()
  await setup(page, provider.url)
  await project(page, '测量方法')
  await field(page).fill('帮我检查这些数据')
  const pick = async () => {
    await button(page, '添加附件').click()
    await button(page, '技能').click()
  }
  await pick()
  await expect(button(page, '导入技能目录')).toHaveCount(0)
  await button(page, '新建技能').click()
  await page.getByLabel('技能名').fill('测量整理')
  await page.getByLabel('何时使用').fill('核对仪器的读数')
  await page.getByLabel('操作步骤').fill('保留原始读数，记录测量误差。标记 A91')
  await expect(page.getByLabel('允许助手按需使用')).not.toBeChecked()
  await noClipping(page)
  await snap(page, 'skill-editor')
  await button(page, '保存技能').click()
  const row = dialog(page).locator('.skill-row .row').filter({ hasText: '测量整理' })
  await expect(row).toBeVisible()
  await snap(page, 'skill-choice')
  await row.click()
  await expect(field(page)).toHaveValue('帮我检查这些数据')
  await expect(button(page, '本次不用技能')).toBeVisible()
  await snap(page, 'skill-draft')
  await page.reload()
  await button(page, '打开导航').click()
  await page
    .getByRole('button', { name: /测量方法/ })
    .first()
    .click()
  await expect(field(page)).toHaveValue('帮我检查这些数据')
  await expect(button(page, '本次不用技能')).toBeVisible()
  const other = await context.newPage()
  await visitWorkspace(other, host.url)
  await other
    .getByRole('button', { name: /测量方法/ })
    .first()
    .click()
  await other.locator('main .title').click()
  await button(other, '项目设置').click()
  await button(other, '项目技能').click()
  await dialog(other).locator('.skill-row .row').first().click()
  await other.getByLabel('操作步骤').fill('先标记新版本 B77')
  await button(other, '保存技能').click()
  await expect(dialog(other).locator('.skill-row .row')).toBeVisible()
  await other.close()
  await button(page, '发送').click()
  await expect(page.locator('main')).toContainText('所选技能已变动')
  expect(provider.calls).toHaveLength(0)
  await expect(field(page)).toHaveValue('帮我检查这些数据')
  await button(page, '技能 · 测量整理').click()
  await row.click()
  await button(page, '发送').click()
  await expect(page.locator('main .assistant .markup')).toHaveCount(1)
  expect(JSON.stringify(provider.calls[0])).toContain('B77')
  expect(JSON.stringify(provider.calls[0])).not.toContain('A91')
  await button(page, '回答选项').click()
  await button(page, '回答详情').click()
  await expect(dialog(page)).toContainText('第 2 版')
  await page.keyboard.press('Escape')
  await dialog(page).locator('summary').filter({ hasText: '记忆与技能' }).click()
  await button(page, '保存为技能').click()
  await expect(page.getByLabel('操作步骤')).not.toHaveValue('')
  await page.keyboard.press('Escape')
  await expect(button(page, '新建技能')).toBeVisible()
  await page.keyboard.press('Escape')
  await expect(button(page, '保存为技能')).toBeVisible()
  await button(page, '关闭').click()
  await pick()
  await button(page, '编辑技能 测量整理').click()
  await button(page, '删除技能').click()
  await page.keyboard.press('Escape')
  await expect(page.getByLabel('技能名')).toHaveValue('测量整理')
  await button(page, '删除技能').click()
  await button(page, '确认删除').click()
  await expect(row).not.toBeVisible()
})

test('桌面从斜线导入标准技能目录，先核对，再按需使用', async ({ page, host, provider }) => {
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await field(page).fill('/')
  await button(page, '选择技能').click()
  const dir = test.info().outputPath('report-measurements')
  await mkdir(resolve(dir, 'references'), { recursive: true })
  await writeFile(
    resolve(dir, 'SKILL.md'),
    '---\nname: report-measurements\ndescription: 有一组测量结果\n---\n校对每一行。标记 CHECK73',
  )
  await writeFile(resolve(dir, 'references/data.md'), 'SAMPLE-909')
  await writeFile(resolve(dir, 'references/.env'), 'SECRET-DO-NOT-INCLUDE')
  const choose = page.waitForEvent('filechooser')
  await button(page, '导入技能目录').click()
  await (await choose).setFiles(dir)
  await expect(page.getByLabel('技能名')).toHaveValue('report-measurements')
  await dialog(page).getByText('核对参考文件 · 1').click()
  await dialog(page).getByText('references/data.md').click()
  await expect(dialog(page)).toContainText('SAMPLE-909')
  await expect(dialog(page)).not.toContainText('SECRET-DO-NOT-INCLUDE')
  await expect(dialog(page)).toContainText('未导入 1 项')
  await page.getByLabel('允许助手按需使用').click()
  await button(page, '保存技能').click()
  await dialog(page).locator('.skill-row .row').first().click()
  await button(page, '本次不用技能').click()
  await expect(field(page)).toHaveValue('')
  await field(page).fill('看看这些表格')
  await button(page, '发送').click()
  await expect(page.locator('main .assistant .markup')).toHaveCount(1)
  const sent = JSON.stringify(provider.calls[0])
  expect(sent).toContain('report-measurements')
  expect(sent).not.toContain('CHECK73')
  expect(sent).not.toContain('SAMPLE-909')
})
