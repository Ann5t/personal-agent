import { useEffect, useRef, useState } from 'react'
import { ArrowRight, Ellipsis, LockKeyhole } from 'lucide-react'
import { BackStep, Busy, Header, Icon, Problem, Row } from './primitives'
import { checkFiles, describe } from './api'
import { useSession } from './workspace'
import type { Panel } from './schema'
import { environments } from './live-list'
import { LiveFrame } from './live-frame'
import { LivePlan, AskScreen } from './live-guide'
import { useLive, type Command } from './use-live'

type Pane = 'text' | 'keys' | 'more' | 'share' | 'end' | 'power' | 'give' | 'capture'
const keyNames = {
  Enter: '回车',
  Tab: 'Tab',
  Escape: 'Esc',
  Backspace: '退格',
  Delete: '删除',
  Space: '空格',
  SelectAll: '全选',
  ArrowLeft: '左',
  ArrowRight: '右',
  ArrowUp: '上',
  ArrowDown: '下',
  PageUp: '上页',
  PageDown: '下页',
  Home: 'Home',
  End: 'End',
}

export function DeviceScreen({
  session,
  viewer,
  env,
  name,
  visible,
}: Extract<Panel, { view: 'screen' }> & { visible: boolean }) {
  const { popPanel, notice, update, draft, space, ready, close } = useSession()
  const {
    current: d,
    error,
    offline,
    pending,
    act,
    retry,
    fail,
  } = useLive(session, viewer, visible, popPanel)
  const [pane, open] = useState<Pane>()
  const [full, zoom] = useState(false)
  const entry = useRef<HTMLInputElement>(null)
  const site = useRef<HTMLInputElement>(null)
  const browser = env === 'browser'
  const frame = d?.frame
  const working = pending || !!d?.busy
  const mine = !!d?.mine
  const input = !!frame && mine && d?.fresh && !working
  const advisor = !!frame && d?.fresh && !working && !d.held && !d.private
  const target = d?.plan?.matches ? d.plan.action : undefined
  const cancel = () => open(undefined)
  useEffect(() => {
    if (
      !visible ||
      !d ||
      (!d.mine && ['text', 'keys', 'power', 'give'].includes(pane || '')) ||
      ((d.mine || d.private) && ['share', 'capture'].includes(pane || ''))
    )
      open(undefined)
  }, [d?.mine, d?.private, visible, !!d, pane])
  const back = () => {
    if (pane === 'power' || pane === 'end' || pane === 'capture') open('more')
    else cancel()
  }
  const send = (operation: Command) => {
    if (!input) return
    cancel()
    void act({ kind: 'input', operation })
  }
  const capture = () => {
    if (!advisor || !frame || !ready || space?.archived) return
    try {
      const file = new File(
        [Uint8Array.from(atob(frame.image), (c) => c.charCodeAt(0))],
        environments[env] + '-' + Date.now() + '.jpg',
        { type: 'image/jpeg' },
      )
      const next = [...draft.attachments, { file, shared: false }]
      checkFiles(next)
      update({ attachments: next })
      close()
      notice('已把截图放进输入框，尚未发送')
    } catch (e) {
      fail(describe(e))
    }
  }
  const openPage = () => {
    const url = site.current?.value.trim() || ''
    if (!url || !input) return
    if (site.current) site.current.value = ''
    send({ action: 'open', url: url.includes('://') ? url : 'https://' + url })
  }
  return (
    <div className={'screen-shell' + (full ? ' wide' : '')}>
      <Header
        title={environments[env] + ' · ' + name}
        previous
        actions={
          <Icon label="现场选项" onClick={() => open(pane === 'more' ? undefined : 'more')}>
            <Ellipsis />
          </Icon>
        }
      />
      {full && <BackStep onBack={() => zoom(false)} />}
      {pane && pane !== 'share' && <BackStep onBack={back} />}
      <div className="panel-scroll stack live-list live-screen">
        <Problem text={error} />
        {offline ? (
          <button className="subtle" onClick={retry}>
            重新连接
          </button>
        ) : (
          !d && !error && <Busy />
        )}
        {d && (
          <>
            {mine && (
              <div className="live-private">
                <LockKeyhole />
                你正在接管{frame?.private ? ' · 敏感页面' : ''}
              </div>
            )}
            {browser && mine && (
              <div className="live-address">
                <input
                  ref={site}
                  aria-label="公开 HTTPS 网址"
                  placeholder={frame?.site || '输入公开 HTTPS 网址'}
                  autoComplete="off"
                  autoCapitalize="none"
                  spellCheck={false}
                  inputMode="url"
                  maxLength={2048}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter' && !e.nativeEvent.isComposing) {
                      e.preventDefault()
                      openPage()
                    }
                  }}
                />
                <Icon label="打开网址" disabled={!input} onClick={openPage}>
                  <ArrowRight />
                </Icon>
              </div>
            )}
            {frame?.site && (
              <p className="hint live-origin">
                当前网站 <bdi>{frame.site}</bdi>
              </p>
            )}
            {frame ? (
              <LiveFrame
                frame={frame}
                empty={browser && !frame.site && !frame.private}
                send={send}
                control={mine}
                working={working || !d.fresh}
                full={full}
                expand={() => zoom(!full)}
                target={target && 'x' in target ? target : undefined}
              />
            ) : d.hidden ? (
              <p className="live-hidden">
                {d.held
                  ? '其他设备正在接管，画面已隐藏。'
                  : d.private
                    ? '画面包含敏感内容，请接管后查看。'
                    : '当前画面已隐藏，请接管后查看。'}
              </p>
            ) : (
              <p className="live-hidden">
                <Busy />
                正在获取画面…
              </p>
            )}
            {d.note && (
              <p className="hint" role="status">
                {d.note}
              </p>
            )}
            {pane === 'more' && (
              <div className="live-plan">
                {mine && browser && (
                  <>
                    <Row disabled={!input} onClick={() => send({ action: 'back' })}>
                      网页后退
                    </Row>
                    <Row disabled={!input} onClick={() => send({ action: 'reload' })}>
                      重新加载
                    </Row>
                    <Row
                      disabled={!input}
                      onClick={() => send({ action: 'size', wide: (frame?.width || 0) <= 400 })}
                    >
                      {(frame?.width || 0) <= 400 ? '桌面宽度' : '手机宽度'}
                    </Row>
                  </>
                )}
                {mine && !browser && (
                  <Row disabled={!input} onClick={() => open('power')}>
                    请求虚拟机关机
                  </Row>
                )}
                {advisor && ready && !space?.archived && (
                  <Row onClick={() => open('capture')}>截图放入对话</Row>
                )}
                <Row
                  disabled={working || (!mine && d.held)}
                  className="danger"
                  onClick={() => open('end')}
                >
                  结束窗口
                </Row>
                <p className="hint">
                  {d.count
                    ? '已执行 ' +
                      d.count +
                      ' 步' +
                      (d.last ? ' · 上次 ' + new Date(d.last).toLocaleTimeString('zh-CN') : '')
                    : '本次尚未操作'}
                </p>
              </div>
            )}
            {pane === 'give' && (
              <div className="live-plan stack">
                <p>交还后，已绑定设备可以旁观。请先离开敏感页面。画面不会自动发给模型。</p>
                <div className="live-bar">
                  <button className="subtle" onClick={cancel}>
                    取消
                  </button>
                  <button
                    className="primary"
                    disabled={!input || d.private}
                    onClick={() => {
                      cancel()
                      void act({ kind: 'give' })
                    }}
                  >
                    确认交还
                  </button>
                </div>
              </div>
            )}
            {pane === 'capture' && (
              <div className="live-plan stack">
                <p>
                  {frame && (
                    <img
                      className="live-thumb"
                      src={'data:image/jpeg;base64,' + frame.image}
                      alt="即将加入草稿的画面"
                    />
                  )}
                  把当前整张画面作为附件保存到「{space?.title || '新对话'}」草稿？请避开敏感信息。
                </p>
                <div className="live-bar">
                  <button className="subtle" onClick={back}>
                    取消
                  </button>
                  <button className="primary" disabled={!advisor} onClick={capture}>
                    加入草稿
                  </button>
                </div>
              </div>
            )}
            {(pane === 'end' || pane === 'power') && (
              <div className="live-plan stack">
                <p>
                  {pane === 'end'
                    ? '将结束所有设备对这个窗口的访问。会保留专用数据，但未保存的内容可能丢失。'
                    : '向虚拟机发送一次电源按键。请先保存待处理工作。'}
                </p>
                <div className="live-bar">
                  <button className="subtle" onClick={back}>
                    取消
                  </button>
                  <button
                    className="danger"
                    disabled={working}
                    onClick={() =>
                      pane === 'end' ? void act({ kind: 'end' }) : send({ action: 'power' })
                    }
                  >
                    {pane === 'end' ? '确认结束' : '发送电源按键'}
                  </button>
                </div>
              </div>
            )}
            {pane === 'text' && mine && (
              <div className="live-plan stack">
                <label>
                  输入到当前焦点
                  <input
                    autoFocus
                    type="password"
                    ref={entry}
                    autoComplete="off"
                    autoCapitalize="none"
                    spellCheck={false}
                    maxLength={browser ? 2048 : 256}
                    placeholder={browser ? '输入后点发送' : '仅支持英文键盘字符'}
                  />
                </label>
                <div className="live-bar">
                  <button className="subtle" onClick={cancel}>
                    取消
                  </button>
                  <button
                    className="primary"
                    disabled={!input}
                    onClick={() => {
                      const text = entry.current?.value
                      if (!text || !input) return
                      if (entry.current) entry.current.value = ''
                      send({ action: 'type', text })
                    }}
                  >
                    发送输入
                  </button>
                </div>
              </div>
            )}
            {pane === 'keys' && mine && (
              <div className="live-keys">
                {Object.entries(keyNames).map(([key, label]) => (
                  <button
                    className="subtle"
                    key={key}
                    disabled={!input}
                    onClick={() => send({ action: 'key', key })}
                  >
                    {label}
                  </button>
                ))}
              </div>
            )}
            {pane === 'share' && (
              <AskScreen
                image={frame?.image}
                busy={!advisor}
                cancel={cancel}
                send={(ask) => {
                  cancel()
                  void act({}, ask)
                }}
              />
            )}
            {d.plan && !pane && (
              <LivePlan
                plan={d.plan}
                busy={working || !advisor}
                decide={(yes) =>
                  void act({ kind: yes ? 'allow' : 'decline', nonce: d.plan?.nonce })
                }
              />
            )}
          </>
        )}
      </div>
      {d && !pane && (
        <footer className="panel-foot live-bar">
          {mine ? (
            <>
              <button className="subtle" disabled={!input} onClick={() => open('text')}>
                输入
              </button>
              <button className="quiet" disabled={!input} onClick={() => open('keys')}>
                按键
              </button>
              <button
                className="primary"
                disabled={!input || d.private}
                onClick={() => open('give')}
              >
                交还
              </button>
            </>
          ) : (
            <>
              <button
                className="subtle"
                disabled={d.held || working}
                onClick={() => void act({ kind: 'take' })}
              >
                接管
              </button>
              {advisor && !d.plan && (
                <button className="primary" disabled={working} onClick={() => open('share')}>
                  请助手看
                </button>
              )}
            </>
          )}
        </footer>
      )}
    </div>
  )
}
