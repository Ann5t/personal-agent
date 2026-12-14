// Run explicitly against an unpaired, foreground QA WebView on a disposable
// emulator. No application install, data reset, real model or cloud host.
import { execFileSync } from 'node:child_process'
import { randomUUID } from 'node:crypto'
import { join } from 'node:path'
import { writeFileSync } from 'node:fs'
import { test, expect, button, field, noClipping } from './support'
import { swipe, touch } from './touch'
import { androidDocuments } from './android-documents'
import type { Space } from '../src/schema'

const serial = process.env.PA_TEST_EMULATOR
if (serial)
  test('安卓模拟器 · 首次选择执行、侧栏触控、隔离运算、改名、撤销和移除', async ({
    playwright,
    host,
    provider,
  }) => {
    test.setTimeout(210_000)
    expect(serial).toMatch(/^(emulator-\d+|127\.0\.0\.1:\d+)$/)
    const adb = (...args: string[]) =>
      execFileSync('adb', ['-s', serial, ...args], { timeout: 12000, maxBuffer: 8 * 1024 * 1024 })
    expect(String(adb('shell', 'getprop', 'ro.kernel.qemu')).trim()).toBe('1')
    const pid = String(adb('shell', 'pidof', 'io.github.ann5t.personalagent')).trim()
    expect(pid).toMatch(/^\d+$/)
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
    const state = await manage({ op: 'host', ip: '127.0.0.1', name: '家里的服务器' })
    const reverse = 'tcp:' + state.host.address.split(':')[1]
    const port = String(
      adb('forward', 'tcp:0', 'localabstract:webview_devtools_remote_' + pid),
    ).trim()
    const shot = (name: string) => {
      if (process.env.PA_SHOTS)
        writeFileSync(
          join(process.env.PA_SHOTS, 'android-' + name + '.png'),
          adb('exec-out', 'screencap', '-p'),
        )
    }
    let reversed = false
    let browser
    try {
      adb('reverse', '--no-rebind', reverse, reverse)
      reversed = true
      browser = await playwright.chromium.connectOverCDP('http://127.0.0.1:' + port, {
        noDefaults: true,
      })
      const [page] = browser.contexts()[0].pages()
      await expect(page).toHaveTitle('个人助手')
      await expect(page.getByRole('heading', { name: '连接你的设备' })).toBeVisible()
      await call({
        op: 'configure',
        input: {
          service: {
            api: 'chat',
            name: '模拟模型',
            endpoint: provider.url,
            models: [{ id: 'qa', images: true }],
          },
        },
      })
      const project = await call({ op: 'create', kind: 'project', title: '测试项目' })
      const conversation = await call({ op: 'create', kind: 'chat', title: '旅行笔记' })
      const currentChat = async () =>
        (await call({ op: 'overview' })).spaces.find((item: Space) => item.id === conversation.id)
      const members = async () => (await manage({ op: 'status' })).host.peers
      const targets = () => call({ op: 'targets' })
      const click = async (label: string) => button(page, label).click({ timeout: 10000 })
      await click('连接电脑或服务器')
      const role = page.getByLabel('作为执行端')
      await expect(role).not.toBeChecked()
      await role.check()
      await page
        .getByLabel('连接码', { exact: true })
        .fill((await manage({ op: 'issue_code' })).code)
      await click('连接')
      await expect(field(page)).toBeEditable({ timeout: 15000 })
      // Inspect the actual platform's capabilities. Never start a microphone in automation.
      const voice = await page.evaluate(() => {
        const native = window.PersonalAgent!
        return {
          input: native.hasRecognition!(),
          output: native.hasReader!(),
          methods: [typeof native.dictate, typeof native.readAloud, typeof native.stopReading],
        }
      })
      expect(voice.methods).toEqual(['function', 'function', 'function'])
      expect(typeof voice.output).toBe('boolean')
      await click('添加附件')
      await expect(page.getByRole('button', { name: /语音输入/ })).toHaveCount(voice.input ? 1 : 0)
      await click('取消')
      await expect.poll(targets, { timeout: 16000 }).toHaveLength(1)
      const [phone] = await targets()
      expect(phone.platform).toBe('android')
      if (process.env.PA_TEST_DOCUMENTS === '1') {
        await call({
          op: 'upload',
          space: project.id,
          files: [
            {
              name: '项目通知.txt',
              mime: 'text/plain',
              shared: true,
              data: Buffer.from('UNRELATED-BOOK-133').toString('base64'),
            },
          ],
        })
        await androidDocuments(page, adb, shot, provider.calls)
      }
      await click('打开导航')
      const row = button(page, conversation.title)
      await expect(row).toBeInViewport()
      const destination = page
        .getByRole('navigation', { name: '主导航' })
        .getByRole('button', { name: project.title, exact: true })
      await touch(page, row, destination, true)
      await expect.poll(async () => (await currentChat()).parent).toBe(project.id)
      await expect(button(page, '收起测试项目的对话')).toBeVisible()
      await swipe(page, row, 90)
      await expect(button(page, '归档')).toBeVisible()
      expect((await currentChat()).archived).toBe(false)
      shot('swipe')
      await click('归档')
      await expect.poll(async () => (await currentChat()).archived).toBe(true)
      await click('设置')
      await click('我的设备')
      const mine = page.locator('.device-item').filter({ hasText: '本机' })
      await expect(mine).toContainText(/Android .*客户端.*执行端.*在线/)
      await noClipping(page)
      shot('devices')

      const exercise = async (text: string, code: string) => {
        provider.calculations.set(text, code)
        const input = {
          request: randomUUID(),
          text,
          space: project.id,
          choice: (await call({ op: 'overview' })).defaults,
        }
        const sent = await call({ op: 'send', input })
        const run = async () =>
          (await call({ op: 'thread', id: project.id })).runs.find(
            (r: { ticket: { message: string } }) => r.ticket.message === sent.answer,
          )
        await expect.poll(async () => (await run())?.stage).toBe('waiting')
        const item = await run()
        expect(item.ticket.proposal.code).toBe(code)
        const args = { op: 'decide', id: item.ticket.id, fingerprint: item.fingerprint }
        if (text === '基础运算') {
          await manage({ op: 'rename', id: phone.id, name: '随身手机' })
          expect((await targets())[0].name).toBe('随身手机')
        }
        let grant
        if (text === '按字节计算') {
          const data = Buffer.alloc(1048576, 65)
          data[data.length - 1] = 90
          const [doc] = await call({
            op: 'upload',
            space: project.id,
            files: [
              {
                name: '数据.txt',
                mime: 'text/plain',
                shared: true,
                data: data.toString('base64'),
              },
            ],
          })
          grant = {
            id: doc.id,
            name: doc.name,
            size: doc.size,
            version: doc.version,
            digest: doc.digest,
          }
        }
        await call({ ...args, decision: 'allow', input: grant })
        if (text === '取消计算') {
          await expect.poll(async () => (await run()).stage, { timeout: 10000 }).toBe('running')
          await call({ ...args, decision: 'stop' })
        }
        await expect
          .poll(async () => (await run()).stage, { timeout: 30000 })
          .toMatch(/^(completed|failed|stopped)$/)
        return run()
      }
      expect(
        (await exercise('基础运算', 'x = [62,71,85,90]\nprint(sum(x)//len(x))')).output.trim(),
      ).toBe('77')
      expect(
        (await exercise('按字节计算', 'print(len(input_data),input_data[-1])')).output.trim(),
      ).toBe('1048576 90')
      expect((await exercise('拒绝文件', 'print(open("/not-a-file.txt").read())')).stage).toBe(
        'failed',
      )
      expect((await exercise('取消计算', 'while True: pass')).stage).toBe('stopped')
      expect((await exercise('再次运行', 'print(7*6)')).output.trim()).toBe('42')
      await expect(mine).toContainText('随身手机')
      await mine.click()
      await expect(role).toBeChecked()
      shot('my-device')
      await role.click()
      await expect(role).not.toBeChecked()
      await expect.poll(targets).toHaveLength(0)
      await expect.poll(async () => (await members())[0].executor).toBe(false)
      await role.click()
      await expect(role).toBeChecked({ timeout: 15000 })
      await expect.poll(targets, { timeout: 15000 }).toHaveLength(1)
      await click('移除本机')
      await click('确认移除')
      await expect.poll(members).toHaveLength(0)
      await expect(button(page, '连接电脑或服务器')).toBeVisible()
    } finally {
      await browser?.close().catch(() => {})
      if (reversed) adb('reverse', '--remove', reverse)
      adb('forward', '--remove', 'tcp:' + port)
    }
  })
