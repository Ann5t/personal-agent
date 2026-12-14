import {
  test,
  expect,
  button,
  field,
  project,
  setup,
  visitWorkspace,
  noClipping,
  snap,
} from './support'

test('系统语音只写回原草稿，取消和迟到的识别结果不影响新话题', async ({
  page,
  host,
  peer,
  request,
}) => {
  await page.setViewportSize({ width: 320, height: 640 })
  const [origin, token] = host.url.split('#')
  const manage = async (data: object) => {
    const response = await request.post(origin + 'api/devices', {
      data,
      headers: { Authorization: 'Bearer ' + token },
    })
    expect(response.ok()).toBeTruthy()
    return response.json()
  }
  await manage({ op: 'host', name: '本机', ip: '127.0.0.1' })
  const { code } = await manage({ op: 'issue_code' })
  await page.route('**/api', async (r) => {
    if (r.request().postDataJSON().op !== 'overview') return r.continue()
    const response = await r.fetch()
    await r.fulfill({ response, json: { ...(await response.json()), platform: 'android' } })
  })
  await page.addInitScript(() => {
    Object.assign(window, {
      PersonalAgent: {
        ready: () => {},
        watching: () => false,
        watch: () => {},
        hasRecognition: () => true,
        dictate: (id: string) => {
          document.body.dataset.request = id
        },
        hasReader: () => false,
      },
    })
  })
  await page.goto(peer.url)
  await button(page, '连接电脑或服务器').click()
  await page.getByLabel('连接码', { exact: true }).fill(code)
  await button(page, '连接').click()
  await expect(field(page)).toBeEditable()
  const listen = async () => {
    await button(page, '添加附件').click()
    await noClipping(page)
    await page.getByRole('button', { name: /语音输入.*可能联网/ }).click()
    return page.evaluate(() => document.body.dataset.request!)
  }
  const receive = (id: string, status: string, text: string) =>
    page.evaluate(
      ([id, status, text]) => window.speechResult!([id, status, text]),
      [id, status, text],
    )
  await field(page).fill('我记得')
  const cancel = await listen()
  expect(cancel).toMatch(/^[a-f0-9]{32}$/)
  await receive(cancel, 'cancelled', '此结果无效')
  await expect(field(page)).toHaveValue('我记得')
  const current = await listen()
  await receive(cancel, 'dictated', '错误的输入')
  await receive(current, 'dictated', '是在七点')
  await expect(field(page)).toHaveValue('我记得 是在七点')
  const slow = await listen()
  await field(page).fill('已经修改')
  await receive(slow, 'dictated', '别覆盖')
  await expect(field(page)).toHaveValue('已经修改')
  const late = await listen()
  await project(page, '另一件事')
  await receive(late, 'dictated', '迟到的语音')
  await expect(field(page)).toHaveValue('')
  await receive(await listen(), 'failed', '')
  await expect(page.getByText('系统未识别到语音，草稿没有改变。')).toBeVisible()
  await expect(field(page)).toHaveValue('')
})
test('朗读只选择本机语音，不读链接，换对话即停止，离线语音缺失时不回退到网络', async ({
  page,
  host,
  provider,
}) => {
  await page.setViewportSize({ width: 360, height: 720 })
  await page.addInitScript(() => {
    Object.defineProperty(window, 'speechSynthesis', {
      value: Object.assign(new EventTarget(), {
        getVoices: () => [
          { lang: 'zh-CN', name: '在线', localService: false },
          ...(document.body.dataset.unavailable
            ? []
            : [{ lang: 'zh_CN', name: '离线', localService: true }]),
        ],
        speak: (item: SpeechSynthesisUtterance) => {
          document.body.dataset.audio = item.voice!.name + item.text
        },
        cancel: () => {
          document.body.dataset.audio = '停止'
        },
      }),
    })
    Object.defineProperty(window, 'SpeechSynthesisUtterance', {
      value: class {
        constructor(public text: string) {}
      },
    })
  })
  await visitWorkspace(page, host.url)
  await setup(page, provider.url)
  await field(page).fill('请提供一则消息')
  await button(page, '发送').click()
  await expect(button(page, '回答选项')).toBeVisible()
  const read = async () => {
    await button(page, '回答选项').click()
    await button(page, '朗读回答').click()
  }
  const spoken = () => page.evaluate(() => document.body.dataset.audio)
  await read()
  await expect(button(page, '停止朗读')).toBeVisible()
  expect(await spoken()).toBe('离线已收到。请看原文。')
  await snap(page, 'reading-stop')
  await button(page, '停止朗读').click()
  expect(await spoken()).toBe('停止')
  await page.evaluate(() => {
    document.body.dataset.unavailable = '1'
  })
  await read()
  await expect(page.getByText(/本机朗读不可用/)).toBeVisible()
  expect(await spoken()).toBe('停止')
  await page.evaluate(() => {
    delete document.body.dataset.unavailable
  })
  await read()
  await expect(button(page, '停止朗读')).toBeVisible()
  await project(page, '读到这里')
  await expect(button(page, '停止朗读')).toHaveCount(0)
  expect(await spoken()).toBe('停止')
})
