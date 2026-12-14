// Run explicitly on a disposable, unpaired foreground QA WebView after installing
// the current QA build. Uses synthetic files and the system under test only.
import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { join } from 'node:path'
import type { Browser } from '@playwright/test'
import { writeFileSync } from 'node:fs'
import { test, expect, button, dialog, field, nav, setup } from './support'

const serial = process.env.PA_TEST_EMULATOR
const pkg = 'io.github.ann5t.personalagent'
if (serial)
  test('安卓模拟器 · 大文件项目资料中断重启、拒绝错原件、续传保存后继续提问', async ({
    playwright,
    host,
    provider,
  }) => {
    test.setTimeout(300_000)
    expect(serial).toMatch(/^(emulator-\d+|127\.0\.0\.1:\d+)$/)
    const adb = (...args: string[]) =>
      execFileSync('adb', ['-s', serial, ...args], { timeout: 20000, maxBuffer: 32 * 1024 * 1024 })
    expect(String(adb('shell', 'getprop', 'ro.kernel.qemu')).trim()).toBe('1')
    const firstPid = String(adb('shell', 'pidof', pkg)).trim()
    expect(firstPid).toMatch(/^\d+$/)
    const [url, token] = host.url.split('#')
    const call = async (body: object, devices = false) => {
      const res = await fetch(url + (devices ? 'api/devices' : 'api'), {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', Authorization: 'Bearer ' + token },
        body: JSON.stringify(body),
      })
      expect(res.status).toBe(200)
      return res.json()
    }
    const manage = (body: object) => call(body, true)
    const state = await manage({ op: 'host', ip: '127.0.0.1', name: '续传验收服务' })
    const space = (await call({ op: 'create', kind: 'project', title: '超长续传验收' })).id
    const reverse = 'tcp:' + state.host.address.split(':')[1]
    const forwards: string[] = []
    let reversed = false
    let browser: Browser | undefined
    const shot = (name: string) => {
      if (process.env.PA_SHOTS)
        writeFileSync(
          join(process.env.PA_SHOTS, 'android-transfer-' + name + '.png'),
          adb('exec-out', 'screencap', '-p'),
        )
    }
    try {
      adb('reverse', '--no-rebind', reverse, reverse)
      reversed = true
      const port = String(
        adb('forward', 'tcp:0', 'localabstract:webview_devtools_remote_' + firstPid),
      ).trim()
      forwards.push(port)
      browser = await playwright.chromium.connectOverCDP('http://127.0.0.1:' + port, {
        noDefaults: true,
      })
      const [page] = browser.contexts()[0].pages()
      await expect(page).toHaveTitle('个人助手')
      await expect(page.getByRole('heading', { name: '连接你的设备' })).toBeVisible()
      await button(page, '连接电脑或服务器').click()
      await page.getByLabel('连接码', { exact: true }).fill((await manage({ op: 'issue_code' })).code)
      await button(page, '连接').click()
      await expect(field(page)).toBeEditable({ timeout: 15000 })
      await setup(page, provider.url)
      await nav(page)
      await button(page, '超长续传验收').click()
      await expect(page.locator('main .title')).toContainText('超长续传验收')
      await button(page, '项目资料').click()
      const unit = 1024 * 1024
      const name = '超长续传样本.txt'
      const header = Buffer.from('蓝鲸计划：项目资料分块续传验收样本\n', 'utf8')
      const size = 2 * unit + 13
      const sample = Buffer.concat([header, Buffer.alloc(size - header.length, 0x61)])
      const sampleFile = { name, mimeType: 'text/plain', buffer: sample }
      const wrong = Buffer.from(sample)
      wrong[wrong.length - 1] ^= 1
      const wrongFile = { name, mimeType: 'text/plain', buffer: wrong }
      let stop = true
      const offsets: number[] = []
      await page.route('**/api', async (route) => {
        const body = route.request().postDataJSON()
        if (body?.op === 'stage' && body.input?.action === 'append') {
          offsets.push(body.input.offset)
          if (stop && body.input.offset >= unit) return route.abort('failed')
        }
        await route.continue()
      })
      await expect(dialog(page)).toBeVisible()
      await page.getByLabel('上传资料文件').setInputFiles(sampleFile)
      await expect(button(page, '继续上传')).toBeVisible({ timeout: 30000 })
      expect(offsets[0]).toBe(0)
      expect(offsets).toContain(unit)
      await expect(dialog(page)).toContainText('已保存 0 / 1')
      stop = false
      await button(page, '关闭').click()
      await browser.close().catch(() => {})
      browser = undefined
      adb('shell', 'am', 'force-stop', pkg)
      await expect
        .poll(
          () => {
            try {
              return String(adb('shell', 'pidof', pkg)).trim()
            } catch {
              return ''
            }
          },
          { timeout: 15000 },
        )
        .toBe('')
      adb('shell', 'am', 'start', '-W', '-n', pkg + '/.MainActivity')
      await expect
        .poll(
          () => {
            try {
              return String(adb('shell', 'pidof', pkg)).trim()
            } catch {
              return ''
            }
          },
          { timeout: 15000 },
        )
        .toMatch(/^\d+$/)
      const restarted = String(adb('shell', 'pidof', pkg)).trim()
      const port2 = String(
        adb('forward', 'tcp:0', 'localabstract:webview_devtools_remote_' + restarted),
      ).trim()
      forwards.push(port2)
      let reopened: Browser | undefined
      let lastError: unknown
      for (let attempt = 0; attempt < 40 && !reopened; attempt++) {
        try {
          reopened = await playwright.chromium.connectOverCDP('http://127.0.0.1:' + port2, {
            noDefaults: true,
          })
        } catch (error) {
          lastError = error
          await new Promise((resolve) => setTimeout(resolve, 500))
        }
      }
      if (!reopened) throw lastError
      browser = reopened
      const [page2] = browser.contexts()[0].pages()
      await expect(field(page2)).toBeEditable({ timeout: 30000 })
      await nav(page2)
      await button(page2, '超长续传验收').click()
      await expect(page2.locator('main .title')).toContainText('超长续传验收')
      await button(page2, '项目资料').click()
      await expect(button(page2, '选择原件')).toBeVisible({ timeout: 15000 })
      await expect(dialog(page2)).toContainText('已传 49%')
      await expect(dialog(page2)).toContainText('请重新选择原文件，核对后接着传。')
      shot('pending')
      await page2.getByLabel('选择原件文件').setInputFiles(wrongFile)
      await expect(dialog(page2)).toContainText('这份文件的内容与上次不同')
      await expect(button(page2, '选择原件')).toBeVisible()
      expect(await call({ op: 'files', space })).toHaveLength(0)
      await page2.getByLabel('选择原件文件').setInputFiles(sampleFile)
      await expect(dialog(page2).getByText(name, { exact: true }).first()).toBeVisible({
        timeout: 30000,
      })
      await expect(button(page2, '选择原件')).toHaveCount(0)
      const files = await call({ op: 'files', space })
      expect(files.filter((doc: { name: string }) => doc.name === name)).toHaveLength(1)
      const saved = files.find((doc: { name: string }) => doc.name === name)
      expect(saved.size).toBe(size)
      expect(saved.digest).toBe(createHash('sha256').update(sample).digest('hex'))
      shot('saved')
      await button(page2, '关闭').click()
      await expect(dialog(page2)).toHaveCount(0)
      const before = provider.calls.length
      await field(page2).fill('请读项目资料《超长续传样本.txt》的开头，只回答计划名称。')
      await button(page2, '发送').click()
      await expect(page2.locator('main .assistant .markup')).toHaveCount(1, { timeout: 30000 })
      expect(provider.calls.length).toBe(before + 1)
      expect(JSON.stringify(provider.calls.at(-1))).toContain('蓝鲸计划')
    } finally {
      await browser?.close().catch(() => {})
      for (const port of forwards) {
        try {
          adb('forward', '--remove', 'tcp:' + port)
        } catch {}
      }
      if (reversed) {
        try {
          adb('reverse', '--remove', reverse)
        } catch {}
      }
    }
  })
