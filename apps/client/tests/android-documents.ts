import { ZipReader, Uint8ArrayReader, TextWriter } from '@zip.js/zip.js'
import type { Page } from '@playwright/test'
import { button, dialog, expect, field, noClipping } from './support'
import { randomUUID } from 'node:crypto'
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

type Adb = (...args: string[]) => Buffer

// Never act on a real phone. These steps require the stock Android 35
// Files application in an explicitly selected, disposable emulator.
async function tapFiles(adb: Adb, match: (node: string) => boolean) {
  let point: number[] = []
  await expect
    .poll(
      () => {
        const tree = String(adb('exec-out', 'uiautomator', 'dump', '/dev/tty'))
        for (const node of tree.match(/<node [^>]+>/g) || []) {
          if (
            !/package="com\.(android|google\.android)\.documentsui"/.test(node) ||
            !node.includes('enabled="true"') ||
            !match(node)
          )
            continue
          const rect = node.match(/bounds="\[(\d+),(\d+)\]\[(\d+),(\d+)\]"/)
          if (!rect) continue
          const [x, y, right, bottom] = rect.slice(1).map(Number)
          if (right <= x || bottom <= y) continue
          point = [Math.floor((right + x) / 2), Math.floor((y + bottom) / 2)]
          return true
        }
        return false
      },
      { timeout: 14000, message: 'Android Files did not offer the requested test item' },
    )
    .toBe(true)
  adb('shell', 'input', 'tap', ...point.map(String))
}

async function openDownloads(adb: Adb) {
  // Recent can be empty until MediaStore indexes a freshly pushed file.
  await tapFiles(adb, (node) => /content-desc="(Show roots|显示根目录|显示根文件夹)"/.test(node))
  await tapFiles(
    adb,
    (node) => node.includes('android:id/title"') && /text="(Downloads|下载|下载内容)"/.test(node),
  )
}

function downloads(adb: Adb) {
  return String(
    adb('exec-out', 'find', '/sdcard/Download', '-maxdepth', '1', '-type', 'f', '-print0'),
  )
    .split('\0')
    .map((path) => path.slice('/sdcard/Download/'.length))
    .filter((n) => /^测试项目-资料(?: \(\d+\))?\.zip$/.test(n))
}

export async function androidDocuments(
  page: Page,
  adb: Adb,
  shot: (name: string) => void,
  calls: Record<string, unknown>[],
) {
  expect(String(adb('shell', 'getprop', 'ro.kernel.qemu')).trim()).toBe('1')
  const img = await page.evaluate(() => {
    const c = document.createElement('canvas')
    c.width = 520
    c.height = 360
    const g = c.getContext('2d')!
    g.fillStyle = '#eff5ee'
    g.fillRect(0, 0, 520, 360)
    g.fillStyle = '#1855a9'
    g.fillRect(30, 40, 200, 240)
    g.fillStyle = '#e29736'
    g.fillRect(290, 40, 200, 240)
    return c.toDataURL('image/png').split(',')[1]
  })
  const dir = mkdtempSync(join(tmpdir(), 'pa-picker-'))
  const name = 'qa-' + randomUUID().slice(0, 8) + '.png'
  const target = '/sdcard/Download/' + name
  const local = join(dir, name)
  writeFileSync(local, Buffer.from(img, 'base64'))
  try {
    adb('push', local, target)
    adb(
      'shell',
      'am',
      'broadcast',
      '-a',
      'android.intent.action.MEDIA_SCANNER_SCAN_FILE',
      '-d',
      'file://' + target,
    )
    await button(page, '打开导航').click()
    await button(page, '测试项目').click()
    await expect(page.locator('main .title')).toHaveText('测试项目')
    await button(page, '添加附件').click()
    await button(page, '文件').click()
    await openDownloads(adb)
    await tapFiles(
      adb,
      (node) =>
        node.includes('text="' + name + '"') || node.includes('content-desc="' + name + '"'),
    )
    await expect(button(page, '预览 ' + name).locator('img')).toBeVisible({ timeout: 10000 })
    const start = calls.length
    await field(page).fill('看这张照片')
    await button(page, '发送').click()
    await expect(page.locator('main .assistant .markup')).toHaveCount(1)
    expect(JSON.stringify(calls[start]).includes('data:image/png;base64,' + img)).toBe(true)
    // System picker grants are temporary. The second request must be able
    // to read the version on the hub even when the source URI no longer works.
    adb('shell', 'rm', '-f', target)
    await page.reload()
    await button(page, '打开导航').click()
    await button(page, '测试项目').click()
    await expect(page.locator('main .photo img')).toHaveCount(1)
    await field(page).fill('照片右侧是什么颜色？光学演示')
    await button(page, '发送').click()
    await expect(page.locator('main .assistant .katex')).toHaveCount(5, { timeout: 16000 })
    expect(JSON.stringify(calls[start + 1]).includes('data:image/png;base64,' + img)).toBe(true)
    expect(JSON.stringify(calls[start + 1])).not.toContain('UNRELATED-BOOK-133')
    await noClipping(page)
    shot('formulas')
    await field(page).fill('保留移动端草稿')
    await button(page, '项目资料').click()
    await button(page, '资料位置与导出').click()
    await expect(dialog(page)).toContainText('家里的服务器')
    const before = new Set(downloads(adb))
    await dialog(page)
      .getByRole('button', { name: /只下载项目资料/ })
      .click()
    await tapFiles(
      adb,
      (node) => node.includes(':id/button1"') || /text="(SAVE|Save|保存)"/.test(node),
    )
    let zip = ''
    await expect
      .poll(
        () => {
          const name = downloads(adb).find((n) => !before.has(n))
          if (!name) return false
          zip = name
          return adb('exec-out', 'cat', '/sdcard/Download/' + name).includes(
            Buffer.from([0x50, 0x4b, 0x05, 0x06]),
          )
        },
        { timeout: 16000 },
      )
      .toBe(true)
    const bytes = adb('exec-out', 'cat', '/sdcard/Download/' + zip)
    const reader = new ZipReader(new Uint8ArrayReader(bytes))
    try {
      const entries = await reader.getEntries()
      expect(entries.map((entry) => entry.filename)).toEqual(['项目通知.txt'])
      const [document] = entries
      if (document.directory) throw new Error('缺少导出的文件')
      expect(await document.getData(new TextWriter(), { checkSignature: true })).toBe(
        'UNRELATED-BOOK-133',
      )
    } finally {
      await reader.close()
    }
    // Only the newly observed file in the QA device is removed.
    adb('shell', "rm -f '/sdcard/Download/" + zip + "'")
    await expect(button(page, '资料位置与导出')).toBeVisible()
    adb('shell', 'input', 'keyevent', '4')
    await expect(page.getByRole('dialog')).toHaveCount(0)
    await expect(field(page)).toHaveValue('保留移动端草稿')
    await field(page).fill('')
  } finally {
    adb('shell', 'rm', '-f', target)
    rmSync(local, { force: true })
    const { rmdirSync } = await import('node:fs')
    rmdirSync(dir)
  }
}
