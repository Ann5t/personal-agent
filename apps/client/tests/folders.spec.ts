import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { join } from 'node:path'
import {
  test,
  expect,
  field,
  button,
  dialog,
  noClipping,
  project,
  setup,
  snap,
  visitWorkspace,
} from './support'

test('导入工作目录不带上凭据和构建产物，能找靠后的文件，手机核对后再采用', async ({
  page,
  host,
  provider,
}) => {
  const path = test.info().outputPath('demo')
  for (const sub of ['src', 'target', '.git']) await mkdir(join(path, sub), { recursive: true })
  const initial = 'def price(total):\n    return total * 1\n'
  await writeFile(join(path, 'src/chart.py'), initial)
  await writeFile(join(path, 'old.txt'), '旧说明')
  for (const key of ['.env', 'target/test', '._unused', '.git/config'])
    await writeFile(join(path, key), 'omit-me-for-' + key)
  for (let i = 0; i < 76; i++)
    await writeFile(join(path, 'src/' + i + '.ts'), 'export const num = ' + i)
  await writeFile(join(path, 'src/z-last.ts'), 'export const finalValue = 83')
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await project(page, '应用')
  await button(page, '项目资料').click()
  async function select() {
    const choose = page.waitForEvent('filechooser')
    await button(page, '导入文件夹').click()
    await (await choose).setFiles(path)
    await expect(dialog(page).getByText('已跳过 3 份')).toBeVisible()
    await dialog(page).getByLabel('筛选文件路径').fill('unused')
    await dialog(page)
      .getByRole('checkbox', { name: /unused/ })
      .uncheck()
  }
  await select()
  await snap(page, 'directory-import')
  await button(page, '导入所选文件').click()
  await dialog(page).getByText('demo.zip', { exact: true }).first().click({ timeout: 12500 })
  await dialog(page).getByLabel('搜索目录内的文件').fill('z-last')
  await dialog(page).getByText('src/z-last.ts', { exact: true }).click({ timeout: 10000 })
  await expect(dialog(page)).toContainText('finalValue = 83')
  await button(page, '返回目录').click()
  await button(page, '返回').click()
  await select()
  await button(page, '导入所选文件').click()
  await expect(dialog(page)).toContainText('同名目录已有第 1 版')
  await button(page, '返回').click()
  await button(page, '关闭').click()
  await page.setViewportSize({ width: 360, height: 760 })
  await field(page).fill('修改目录内的曲线')
  await button(page, '发送').click()
  await button(page, '核对修改').click({ timeout: 12750 })
  const delta = dialog(page).locator('.folder-delta')
  await expect(delta).toHaveCount(2)
  await expect(delta.filter({ hasText: 'old.txt' })).toContainText('移除')
  const script = delta.filter({ hasText: 'src/chart.py' })
  await script.locator('summary').click()
  await expect(script.locator('.revision-diff .old')).toContainText('total * 1')
  await expect(script.locator('.revision-diff .new')).toContainText('total * 2')
  await noClipping(page)
  await snap(page, 'directory-review')
  await button(page, '采用修改').click()
  await expect(button(page, '已采用 · 第 2 版')).toBeVisible()
  expect(JSON.stringify(provider.calls)).not.toContain('omit-me-for-')
  expect(await readFile(join(path, 'src/chart.py'), 'utf8')).toEqual(initial)
})
