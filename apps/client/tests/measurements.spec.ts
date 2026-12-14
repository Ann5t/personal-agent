import { visitWorkspace } from './support'
import type { Page } from '@playwright/test'
import {
  test,
  expect,
  button,
  field,
  dialog,
  setup,
  nav,
  project,
  snap,
  noClipping,
} from './support'

const data = '时间 (s),读数 (mV)\n0,22.0\n1,26\n2,18\n3,36\n4,24.00\n5,28.40'
async function upload(page: Page, name: string, text: string) {
  const file = page.waitForEvent('filechooser')
  await button(page, '上传资料').click()
  await (await file).setFiles({ name, mimeType: 'text/csv', buffer: Buffer.from(text) })
  await expect(dialog(page)).toContainText(name)
}

test('只看数据不接入模型，倒序横坐标显示散点，原表保留精确值', async ({ page, host }) => {
  await page.setViewportSize({ width: 320, height: 648 })
  await visitWorkspace(page, host.url)
  await button(page, '先创建项目').click()
  await page.getByLabel('项目名称').fill('读数变化')
  await button(page, '创建项目').click()
  await button(page, '项目资料').click()
  await upload(page, '记录.csv', data + '\n0,1.8e-4')
  await dialog(page).getByText('记录.csv', { exact: true }).click()
  const chart = dialog(page).getByRole('slider')
  await expect.poll(async () => (await chart.boundingBox())?.height || 0).toBeGreaterThan(135)
  await expect(chart).toHaveAttribute('aria-valuenow', '7')
  await expect(dialog(page)).toContainText('散点')
  await expect(dialog(page).locator('.data-readout')).toContainText('1.8e-4')
  await chart.press('Home')
  await expect(chart).toHaveAttribute('aria-valuenow', '1')
  await expect(dialog(page).locator('.data-readout')).toContainText('22.0')
  await dialog(page).getByText('查看原表', { exact: true }).click()
  await expect(dialog(page).getByRole('cell', { name: '24.00' })).toBeVisible()
  await noClipping(page)
  await snap(page, 'scatter')
})

async function prepare(page: Page, url: string, endpoint: string) {
  await visitWorkspace(page, url)
  await setup(page, endpoint)
  await nav(page)
  await button(page, '设置').click()
  await button(page, '我的设备').click()
  await page.locator('.device-item').filter({ hasText: '本机' }).click()
  await page.getByLabel('作为执行端').click()
  await expect(page.getByLabel('作为执行端')).toBeChecked({ timeout: 12000 })
  await button(page, '关闭').click()
  await project(page, '测量记录')
  await button(page, '项目资料').click()
  await upload(page, '传感器读数.csv', data)
  await button(page, '关闭').click()
}

test.describe('@executor 用上传的资料计算', () => {
  test.skip(!process.env.PA_TEST_SANDBOX, '需要隔离运行环境')
  test('用手机查看刚算完的读数，取消采用再另存，重启后打开并追溯来源', async ({
    page,
    host,
    provider,
  }) => {
    test.setTimeout(55000)
    await page.setViewportSize({ width: 390, height: 788 })
    await prepare(page, host.url, provider.url)
    await field(page).fill('用我选的记录画变化曲线')
    await button(page, '发送').click()
    await page.getByRole('button', { name: /等你确认/ }).click()
    await expect(button(page, '仅允许这次')).toBeDisabled()
    await page.getByLabel('计算用的数据').selectOption({ index: 1 })
    await expect(dialog(page)).toContainText('副本')
    await noClipping(page)
    await snap(page, 'measure-consent')
    await page.keyboard.press('Escape')
    await page.getByRole('button', { name: /等你确认/ }).click()
    await expect(button(page, '仅允许这次')).toBeDisabled()
    await page.getByLabel('计算用的数据').selectOption({ index: 1 })
    let fail = true
    await page.route('**/api', (route) => {
      if (fail && route.request().postDataJSON().op === 'decide') {
        fail = false
        return route.fulfill({
          status: 400,
          json: { error: '这台电脑暂时不能接收文件。请检查连接并更新执行端。' },
        })
      }
      return route.continue()
    })
    await page.setViewportSize({ width: 320, height: 600 })
    await button(page, '仅允许这次').click()
    await expect(dialog(page).getByRole('alert')).toBeInViewport({ ratio: 0.98 })
    await expect(dialog(page).getByRole('alert')).toContainText('更新执行端')
    await expect(button(page, '仅允许这次')).toBeInViewport({ ratio: 0.98 })
    await snap(page, 'run-update')
    await page.setViewportSize({ width: 390, height: 788 })
    await button(page, '仅允许这次').click()
    const done = page.getByRole('button', { name: /已完成.*按时间/ })
    await expect(done).toBeVisible({ timeout: 12000 })
    await field(page).fill('后面还想核对另一组')
    await page.getByRole('button', { name: '打开运行结果' }).click()
    await expect(dialog(page)).toContainText('折线')
    const rows = dialog(page).locator('.data-readout')
    await expect(rows).toContainText('28.40')
    const graph = dialog(page).getByRole('slider')
    const bounds = await graph.boundingBox()
    expect(bounds?.height).toBeGreaterThan(173)
    await graph.click({ position: { x: 68, y: 60 } })
    await expect(rows).toContainText('22.0')
    await graph.press('End')
    await snap(page, 'measure-preview')
    await dialog(page).getByRole('slider').press('ArrowLeft')
    await expect(rows).toContainText('24.00')
    await page.getByLabel('纵轴').selectOption('2')
    await expect(rows).toContainText('48')
    await page.setViewportSize({ width: 320, height: 620 })
    await noClipping(page)
    await button(page, '存入项目资料').click()
    await page.getByLabel('保存方式').selectOption('revise')
    await noClipping(page)
    await button(page, '取消').click()
    await button(page, '存入项目资料').click()
    await expect(page.getByLabel('保存方式')).toHaveValue('new')
    await button(page, '保存').click()
    await button(page, '打开已存资料').click()
    await expect(dialog(page).getByRole('slider')).toHaveAttribute('aria-valuenow', '6')
    await button(page, '回到计算所在的回答').click()
    await expect(field(page)).toHaveValue('后面还想核对另一组')
    await host.stop()
    await host.start()
    await visitWorkspace(page, host.url)
    await nav(page)
    await page
      .getByRole('button', { name: /测量记录/ })
      .first()
      .click()
    await done.click()
    await button(page, '打开已存资料').click()
    await expect(dialog(page)).toContainText('计算结果')
    await noClipping(page)
    expect(provider.calls).toHaveLength(1)
  })
  test('电脑从代码发起并明确采用，保留原件，可恢复旧表', async ({ page, host, provider }) => {
    test.setTimeout(52000)
    await prepare(page, host.url, provider.url)
    await field(page).fill('只返回绘图代码')
    await button(page, '发送').click()
    await button(page, '在设备上运行').click()
    await dialog(page)
      .getByRole('button', { name: /Python 3/ })
      .click()
    await expect(button(page, '仅允许这次')).toBeDisabled()
    await page.getByLabel('计算用的数据').selectOption({ index: 1 })
    await button(page, '仅允许这次').click()
    await page.getByRole('button', { name: /已完成/ }).click({ timeout: 12000 })
    await button(page, '存入项目资料').click()
    await page.getByLabel('保存方式').selectOption('revise')
    await button(page, '保存').click()
    await button(page, '打开已存资料').click()
    await noClipping(page)
    await button(page, '来源与历史版本').click()
    await expect(dialog(page)).toContainText('第 2 版')
    await dialog(page)
      .getByRole('button', { name: /第 1 版.*直接上传/ })
      .click()
    await expect(dialog(page).locator('.data-readout')).toContainText('28.40')
    await button(page, '恢复这个版本').click()
    await button(page, '确认恢复').click()
    await expect(dialog(page)).toContainText('第 3 版')
  })
  test('复测结果只能在重新核对当前版本后采用，迟到的旧确认不会修改表格', async ({
    page,
    host,
    provider,
    request,
  }) => {
    test.setTimeout(50000)
    await page.setViewportSize({ width: 342, height: 660 })
    await prepare(page, host.url, provider.url)
    const [origin, token] = host.url.split('#')
    const api = async (data: object) => {
      const res = await request.post(origin + 'api', {
        headers: { Authorization: 'Bearer ' + token },
        data,
      })
      if (!res.ok()) throw Error(await res.text())
      return res.json()
    }
    const [doc] = await api({ op: 'files' })
    await field(page).fill('用我选的记录画变化曲线')
    await button(page, '发送').click()
    await page.getByRole('button', { name: /等你确认/ }).click()
    await page.getByLabel('计算用的数据').selectOption({ index: 1 })
    await button(page, '仅允许这次').click()
    await expect(button(page, '打开运行结果')).toBeVisible({ timeout: 12000 })
    const newer = '时间 (s),读数 (mV)\n0,188\n1,270'
    await api({
      op: 'revise',
      id: doc.id,
      base: 1,
      file: {
        name: doc.name,
        shared: true,
        mime: doc.mime,
        data: Buffer.from(newer).toString('base64'),
      },
    })
    await button(page, '打开运行结果').click()
    const compare = async () => {
      await button(page, '存入项目资料').click()
      await page.getByLabel('保存方式').selectOption('revise')
      await button(page, '核对变化').click()
    }
    await compare()
    await expect(dialog(page).locator('.revision-diff .old')).toContainText('1,270')
    await expect(dialog(page).locator('.revision-diff .new')).toContainText('28.40')
    await noClipping(page)
    await snap(page, 'compare-incoming')
    await api({ op: 'restore', id: doc.id, base: 2, version: 1 })
    await expect(dialog(page)).toContainText('资料又有变化')
    await expect(button(page, '采用结果')).toHaveCount(0)
    await page.keyboard.press('Escape')
    await expect(dialog(page)).toContainText('执行详情')
    await button(page, '取消').click()
    await compare()
    await expect(button(page, '打开第 3 版')).toBeVisible()
    await button(page, '采用结果').click()
    await button(page, '打开已存资料').click()
    await button(page, '来源与历史版本').click()
    await expect(dialog(page)).toContainText('第 4 版')
    const current = await api({ op: 'content', id: doc.id })
    expect(current.table.rows[0]).toEqual(['0', '22.0', '44.0'])
    expect((await api({ op: 'content', id: doc.id, version: 2 })).text).toBe(newer)
    expect((await api({ op: 'content', id: doc.id, version: 3 })).text).toBe(data)
    expect(provider.calls).toHaveLength(1)
  })
})
