import { useState, useEffect, useRef, useLayoutEffect } from 'react'
import { AppWindow, Keyboard, ChevronRight, RefreshCw, ZoomIn, ZoomOut } from 'lucide-react'
import { api, deviceApi, describe } from './api'
import { useSession } from './workspace'
import { BackStep, Header, Problem, Busy, Row, useAction } from './primitives'
import { newRequest, type PageSource } from './schema'
import './preview.css'

export type PreviewStatus = {
  checks?: boolean
  enabled: boolean
  ready: boolean
  problem: string | null
}
type Target = { code: string; name: string; platform: string }
type Offer = { title: string; ticket: string; targets: Target[]; assets?: string[] }
type Options = Offer | { active: string } | { other: { id: string; title: string; name: string } }
type Frame = { image: string; width: number; height: number; overflow: boolean; issues: number }
type ScreenState = {
  id: string
  name: string
  title: string
  mine: boolean
  held: boolean
  busy: boolean
  revision: number
  number: number
  frame: Frame | null
}
type Input =
  | { action: 'text'; value: string }
  | { action: 'key'; key: string }
  | { action: 'tap'; x: number; y: number }
  | { action: 'scroll'; x: number; y: number; dy: number }
  | { action: 'size'; wide: boolean }
type Change = { kind: 'take' | 'give' } | { kind: 'input'; operation: Input }

const preview = <T,>(input: object, signal?: AbortSignal) =>
  api<T>({ op: 'preview', input }, signal)

export function PreviewButton({ source }: { source: PageSource }) {
  const { panel } = useSession()
  const open = (
    <button
      className={source.type === 'answer' ? 'quiet' : 'subtle'}
      onClick={() => panel({ view: 'preview', source })}
    >
      <AppWindow />
      预览网页
    </button>
  )
  return open
}

export function PreviewEntry({ state }: { state?: PreviewStatus }) {
  const { info, panel } = useSession()
  if (info.platform === 'android') return null
  return (
    <Row
      icon={<AppWindow />}
      tail={<ChevronRight />}
      onClick={() => panel({ view: 'allowPreview' })}
    >
      独立网页预览
      {state?.enabled && (
        <small>{state.ready ? '已开启' : state.problem ? '需要检查' : '检查中'}</small>
      )}
    </Row>
  )
}

export function AllowPreview() {
  const { info, back, notice } = useSession()
  const [status, set] = useState<PreviewStatus>()
  const open = useRef(false)
  const { busy, error, run, setError } = useAction()
  useEffect(() => {
    open.current = true
    const controller = new AbortController()
    deviceApi<{ preview: PreviewStatus }>({ op: 'status' }, controller.signal)
      .then((r) => set(r.preview))
      .catch((e) => {
        if (!controller.signal.aborted) setError(describe(e))
      })
    return () => {
      open.current = false
      controller.abort()
    }
  }, [setError])
  const toggle = (enabled: boolean) =>
    run(async () => {
      await deviceApi({ op: 'preview', enabled, workspace: info.linked?.id || '' })
      notice(enabled ? '可以在这台电脑上预览了' : '已关闭独立网页预览')
      if (open.current) back()
    })
  return (
    <>
      <Header title="独立网页预览" previous />
      <div className="panel-scroll stack">
        <p>
          网页在独立的临时浏览器中运行。已绑定的设备可以旁观或接管，无法使用日常浏览器的登录状态。
        </p>
        <p className="hint">远程打开预览需要逐次确认。网页里的脚本会运行，请只选你信任的内容。</p>
        {!status && !error && <Busy />}
        <Problem text={error || status?.problem || ''} />
        {status && (
          <>
            {(!status.enabled || status.problem) && (
              <button className="primary" onClick={() => toggle(true)} disabled={busy}>
                {busy ? '正在检查浏览器…' : status.problem ? '重新检查' : '在这台电脑开启'}
              </button>
            )}
            {!info.linked && status.ready && (
              <div className="device-role">
                <label className="device-custom">
                  <input
                    type="checkbox"
                    checked={!!status.checks}
                    disabled={busy}
                    onChange={(e) => {
                      const enabled = e.currentTarget.checked
                      void run(async () => {
                        const result = await deviceApi<{ preview: PreviewStatus }>({
                          op: 'page_checks',
                          enabled,
                        })
                        if (open.current) set(result.preview)
                      })
                    }}
                  />
                  允许助手自动检查离线网页
                </label>
                <p className="hint">
                  所有已绑定设备的对话可在新的隔离窗口测试工作副本。文字、操作结果和截图将交给本次模型。不能访问外部网站。
                </p>
              </div>
            )}
            {status.enabled && (
              <button className="subtle" onClick={() => toggle(false)} disabled={busy}>
                关闭本机预览
              </button>
            )}
          </>
        )}
      </div>
    </>
  )
}

type Props = { source: PageSource; visible: boolean; previous: boolean }

export function PagePreview({ source, previous, visible }: Props) {
  const { info, panel, back } = useSession()
  const [options, setOptions] = useState<Options>()
  const [selected, select] = useState('')
  const [retry, refresh] = useState(0)
  const { busy, error, run, setError } = useAction()
  const active = options && 'active' in options ? options.active : null
  const reload = () => {
    setOptions(undefined)
    select('')
    setError('')
    refresh((n) => n + 1)
  }
  useEffect(() => {
    if (!visible || active) return
    const controller = new AbortController()
    setOptions(undefined)
    setError('')
    let timer = 0
    const check = async () => {
      try {
        const result = await preview<Options>({ kind: 'options', source }, controller.signal)
        if (controller.signal.aborted) return
        setOptions(result)
        if ('targets' in result) {
          const devices = result.targets
          select(devices.length === 1 ? devices[0].code : '')
          // A desktop can take a moment to register after its browser test.
          if (!devices.length) timer = window.setTimeout(check, 2200)
        }
      } catch (e) {
        if (!controller.signal.aborted) setError(describe(e))
      }
    }
    void check()
    return () => {
      controller.abort()
      clearTimeout(timer)
    }
  }, [visible, active, retry, source, setError])
  if (active) return <Screen id={active} visible={visible} previous={previous} reload={reload} />
  const mobile = info.platform === 'android'
  const offer = options && 'targets' in options ? options : null
  const target = offer?.targets.find((t) => t.code === selected)
  const begin = () =>
    run(async () => {
      if (!offer || !target) return
      const result = await preview<{ active: string }>({
        kind: 'begin',
        source,
        ticket: offer.ticket,
        target: target.code,
      })
      setOptions(result)
    })
  return (
    <>
      <Header title="预览网页" previous={previous} />
      <div className="panel-scroll stack preview-setup">
        <Problem text={error} />
        {!options && !error && <Busy />}
        {options && 'other' in options && (
          <>
            <h3>{options.other.name} 正在预览</h3>
            <p>{options.other.title}</p>
            <p className="hint">一次可以打开一个网页。结束后，其他设备也会退出这次预览。</p>
            <button
              className="subtle"
              disabled={busy}
              onClick={() =>
                run(async () => {
                  await preview({ kind: 'end', id: options.other.id })
                  reload()
                })
              }
            >
              结束上一个预览
            </button>
          </>
        )}
        {offer &&
          (!offer.targets.length ? (
            <>
              <h3>还没有可用的预览设备</h3>
              <p>
                {mobile && !info.linked
                  ? '先把这部手机和电脑连接起来。'
                  : '在目标设备上打开「设置 → 我的设备」，点本机，开启「独立网页预览」。'}
              </p>
              {(!mobile || !info.linked) && (
                <button
                  className="subtle"
                  onClick={() => panel({ view: mobile ? 'devices' : 'allowPreview' })}
                >
                  {mobile ? '连接电脑或服务器' : '在这台电脑上设置'}
                </button>
              )}
            </>
          ) : (
            <>
              <h3>{offer.title}</h3>
              {offer.targets.length === 1 ? (
                <p>
                  {target?.name === '这台电脑'
                    ? '在这台电脑打开'
                    : '在「' + target?.name + '」打开'}
                </p>
              ) : (
                <label className="stack">
                  运行位置
                  <select value={selected} onChange={(e) => select(e.target.value)}>
                    <option value="">选择一台电脑</option>
                    {offer.targets.map((t) => (
                      <option key={t.code} value={t.code}>
                        {t.name} · {t.platform === 'windows' ? 'Windows' : 'Linux'}
                      </option>
                    ))}
                  </select>
                </label>
              )}
              {offer.assets?.length ? (
                <details className="preview-assets">
                  <summary>同时发送 {offer.assets.length} 份网页资源</summary>
                  <p className="hint">
                    含入口所在文件夹及下级目录的脚本、样式、图片和字体。请先核对是否愿意共享。
                  </p>
                  <ul>
                    {offer.assets.map((item) => (
                      <li key={item} dir="auto">
                        {item}
                      </li>
                    ))}
                  </ul>
                </details>
              ) : null}
              <p>
                {offer.assets?.length
                  ? '只把网页和列出的资源交给所选设备。'
                  : '只把这一份网页交给所选电脑。'}
                临时浏览器会运行页面内的脚本，不使用你的登录状态。请只打开可信内容。
              </p>
              <p className="hint">
                外部资源受限。已连接的设备可以看画面、点按和滚动。无人查看 45 秒后关闭，最长 10
                分钟。
              </p>
            </>
          ))}
        {(error || (offer && !offer.targets.length)) && (
          <button className="quiet" disabled={busy} onClick={reload}>
            <RefreshCw />
            重新检查
          </button>
        )}
      </div>
      {!!offer?.targets.length && (
        <footer className="panel-foot preview-buttons">
          <button className="quiet" disabled={busy} onClick={back}>
            取消
          </button>
          <button className="primary" disabled={busy || !target || !!error} onClick={begin}>
            打开一次
          </button>
        </footer>
      )}
    </>
  )
}

function PreviewKeyboard({ locked, send }: { locked: boolean; send: (operation: Input) => void }) {
  const [editing, edit] = useState(false)
  const [text, type] = useState('')
  if (!editing)
    return (
      <button
        type="button"
        className="quiet"
        aria-label="输入测试文字"
        disabled={locked}
        onClick={() => edit(true)}
      >
        <Keyboard />
      </button>
    )
  const cancel = () => {
    edit(false)
    type('')
  }
  const keys = [
    ['Tab', '下一个'],
    ['Backspace', '退格'],
    ['Enter', '回车'],
    ['Escape', 'Esc'],
  ]
  return (
    <div className="preview-keyboard">
      <BackStep onBack={cancel} />
      <form
        onSubmit={(e) => {
          e.preventDefault()
          if (!locked && text) {
            send({ action: 'text', value: text })
            cancel()
          }
        }}
      >
        <input
          aria-label="要输入预览网页的文字"
          autoFocus
          maxLength={512}
          autoComplete="off"
          value={text}
          onChange={(e) => type(e.currentTarget.value)}
          placeholder="测试内容，请勿输入密码"
        />
        <button className="primary" disabled={locked || !text}>
          输入
        </button>
      </form>
      <div>
        {keys.map(([key, label]) => (
          <button
            key={key}
            className="quiet"
            type="button"
            disabled={locked}
            onClick={() => send({ action: 'key', key })}
          >
            {label}
          </button>
        ))}
        <button type="button" className="quiet" onClick={cancel}>
          收起
        </button>
      </div>
    </div>
  )
}

function Screen({
  id,
  visible,
  previous,
  reload,
}: {
  id: string
  visible: boolean
  previous: boolean
  reload: () => void
}) {
  const { back } = useSession()
  const [viewer] = useState(newRequest)
  const [screen, setScreen] = useState<ScreenState>()
  const [lost, disconnect] = useState('')
  const [pending, wait] = useState(false)
  const action = useRef(false)
  const epoch = useRef(0)
  const number = useRef(0)
  const alive = useRef(false)
  const apply = (next: ScreenState) => {
    number.current = next.number
    setScreen((old) => ({ ...next, frame: next.frame || old?.frame || null }))
  }
  useEffect(() => {
    if (!visible || lost) return
    let generation = 0
    let live = true,
      timer = 0
    let request: AbortController | undefined
    const tick = async () => {
      if (!live || document.hidden) return
      const cycle = generation
      if (!action.current) {
        const turn = epoch.current
        const abort = new AbortController()
        request = abort
        const deadline = window.setTimeout(() => abort.abort(), 6500)
        try {
          const next = await preview<ScreenState>(
            { kind: 'view', id, viewer, known: number.current },
            abort.signal,
          )
          if (live && turn === epoch.current) apply(next)
        } catch (e) {
          if (live && turn === epoch.current) {
            disconnect(abort.signal.aborted ? '连接超时。请重新检查画面。' : describe(e))
            return
          }
        } finally {
          clearTimeout(deadline)
        }
      }
      if (live && !document.hidden && generation === cycle) timer = window.setTimeout(tick, 470)
    }
    const leave = () => {
      alive.current = false
      generation++
      epoch.current++
      request?.abort()
      clearTimeout(timer)
      void preview({ kind: 'leave', id, viewer }).catch(() => {})
    }
    const display = () => {
      if (document.hidden) {
        leave()
        setScreen(undefined)
        number.current = 0
      } else {
        alive.current = true
        void tick()
      }
    }
    document.addEventListener('visibilitychange', display)
    display()
    return () => {
      live = false
      document.removeEventListener('visibilitychange', display)
      leave()
    }
  }, [id, viewer, visible, lost])
  const control = async (change?: Change) => {
    if (action.current || !alive.current || (!screen && change)) return
    action.current = true
    wait(true)
    const turn = ++epoch.current
    const abort = new AbortController()
    const deadline = window.setTimeout(() => abort.abort(), 7000)
    try {
      if (!change) {
        await preview({ kind: 'end', id }, abort.signal)
        if (alive.current && turn === epoch.current) back()
      } else {
        const data = await preview<ScreenState>(
          { kind: 'control', id, viewer, revision: screen!.revision, change },
          abort.signal,
        )
        if (alive.current && turn === epoch.current) apply(data)
      }
    } catch (e) {
      if (alive.current && turn === epoch.current)
        disconnect(abort.signal.aborted ? '没有收到确认。操作不会自动重试。' : describe(e))
    } finally {
      clearTimeout(deadline)
      action.current = false
      wait(false)
    }
  }
  const send = (operation: Input) => void control({ kind: 'input', operation })
  const frame = screen?.frame
  const held = screen?.held && !screen.mine
  const locked = !!lost || pending || !!screen?.busy || !frame
  const wide = frame && frame.width > 500
  return (
    <>
      <Header title={screen?.name || '网页预览'} previous={previous} />
      {lost ? (
        <div className="panel-scroll stack">
          <Problem text={lost} />
          <button className="subtle" onClick={reload}>
            重新查看
          </button>
        </div>
      ) : (
        <>
          <div className="preview-line">
            <span role="status">
              {!frame
                ? '正在打开网页…'
                : screen?.mine
                  ? '你在操作'
                  : held
                    ? '其他设备正在操作'
                    : '正在旁观'}
            </span>
            {frame &&
              (screen?.mine ? (
                <button
                  className="quiet"
                  disabled={locked}
                  aria-label={wide ? '切换到手机尺寸' : '切换到电脑尺寸'}
                  onClick={() => send({ action: 'size', wide: !wide })}
                >
                  {wide ? '电脑尺寸' : '手机尺寸'}
                  <RefreshCw />
                </button>
              ) : (
                <span>{wide ? '电脑尺寸' : '手机尺寸'}</span>
              ))}
          </div>
          {frame ? (
            <Viewport
              key={frame.width}
              frame={frame}
              mine={!!screen?.mine}
              enabled={!!screen?.mine && !locked}
              send={send}
            />
          ) : (
            <div className="frame-bed">
              <Busy />
            </div>
          )}
          <footer className="panel-foot preview-buttons">
            {screen?.mine && <PreviewKeyboard send={send} locked={locked} />}
            <button className="quiet" disabled={pending} onClick={() => control()}>
              结束预览
            </button>
            <button
              className="primary"
              disabled={locked || held}
              onClick={() => control({ kind: screen?.mine ? 'give' : 'take' })}
            >
              {screen?.mine ? '交还' : '接管'}
            </button>
          </footer>
        </>
      )}
    </>
  )
}

function Viewport({
  frame,
  mine,
  enabled,
  send,
}: {
  frame: Frame
  mine: boolean
  enabled: boolean
  send: (op: Input) => void
}) {
  const [zoomed, zoom] = useState(false)
  const [zoomable, setZoomable] = useState(frame.width > 500)
  const area = useRef<HTMLDivElement>(null)
  const picture = useRef<HTMLImageElement>(null)
  const pinch = useRef<{ span: number; width: number; u: number; v: number } | undefined>(undefined)
  const start = useRef<
    | {
        id: number
        x: number
        y: number
        image: string
        left: number
        top: number
        drag: boolean
        mayTap: boolean
      }
    | undefined
  >(undefined)
  useLayoutEffect(() => {
    const el = area.current
    if (!el) return
    const resize = () => {
      const small = frame.width > el.clientWidth * 1.16 || frame.height > el.clientHeight * 1.16
      setZoomable(small)
      if (!small) zoom(false)
    }
    resize()
    const watch = new ResizeObserver(resize)
    watch.observe(el)
    return () => watch.disconnect()
  }, [frame.width, frame.height])
  useLayoutEffect(() => {
    const el = area.current
    const img = picture.current
    if (!el || !img) return
    start.current = undefined
    pinch.current = undefined
    // A common centred page occupies half a wide viewport. Begin by fitting
    // that column, then let the reader zoom further around their fingers.
    img.style.width = zoomed
      ? Math.min(frame.width, Math.max(560, (el.clientWidth - 18) * 1.94)) + 'px'
      : ''
    el.scrollLeft = zoomed ? (el.scrollWidth - el.clientWidth) / 2 : 0
    el.scrollTop = 0
  }, [zoomed, frame.width])
  useEffect(() => {
    start.current = undefined
  }, [mine])

  const point = (el: HTMLImageElement, x: number, y: number) => {
    const r = el.getBoundingClientRect()
    return {
      x: Math.floor(((x - r.left) * frame.width) / r.width),
      y: Math.floor(((y - r.top) * frame.height) / r.height),
    }
  }
  const scroll = (x: number, y: number, delta: number) => {
    const dy = Math.max(-700, Math.min(700, Math.round(delta)))
    if (dy !== 0) send({ action: 'scroll', x, y, dy })
  }
  return (
    <>
      <div
        className={'frame-bed' + (zoomed ? ' zoomed' : '')}
        ref={area}
        onTouchStart={(e) => {
          if (e.touches.length > 1) start.current = undefined
          if (!zoomed || e.touches.length !== 2 || !picture.current) return
          e.stopPropagation()
          const [a, b] = [e.touches[0], e.touches[1]]
          const r = picture.current.getBoundingClientRect()
          pinch.current = {
            span: Math.max(1, Math.hypot(a.clientX - b.clientX, a.clientY - b.clientY)),
            width: r.width,
            u: ((a.clientX + b.clientX) / 2 - r.left) / r.width,
            v: ((a.clientY + b.clientY) / 2 - r.top) / r.height,
          }
        }}
        onTouchMove={(e) => {
          const img = picture.current,
            g = pinch.current
          if (!zoomed || e.touches.length !== 2 || !img || !g) return
          e.stopPropagation()
          const [a, b] = [e.touches[0], e.touches[1]]
          const factor = Math.hypot(a.clientX - b.clientX, a.clientY - b.clientY) / g.span
          img.style.width =
            Math.min(
              frame.width * 2,
              Math.max(Math.min(e.currentTarget.clientWidth - 18, frame.width), factor * g.width),
            ) + 'px'
          const r = img.getBoundingClientRect()
          e.currentTarget.scrollLeft += r.left + r.width * g.u - (a.clientX + b.clientX) / 2
          e.currentTarget.scrollTop += r.top + r.height * g.v - (a.clientY + b.clientY) / 2
        }}
        onTouchCancel={() => {
          pinch.current = undefined
          start.current = undefined
        }}
        onTouchEnd={(e) => {
          if (e.touches.length < 2) pinch.current = undefined
          if (zoomed || mine) e.stopPropagation()
        }}
      >
        <img
          ref={picture}
          width={frame.width}
          height={frame.height}
          className={'remote-page' + (mine ? ' controlled' : '')}
          alt="网页实时画面"
          draggable={false}
          src={'data:image/jpeg;base64,' + frame.image}
          onPointerDown={(e) => {
            if (!e.isPrimary) start.current = undefined
            if ((!enabled && !zoomed) || !e.isPrimary || e.button !== 0 || !area.current) return
            e.currentTarget.setPointerCapture(e.pointerId)
            start.current = {
              id: e.pointerId,
              x: e.clientX,
              y: e.clientY,
              image: frame.image,
              left: area.current.scrollLeft,
              top: area.current.scrollTop,
              drag: false,
              mayTap: enabled,
            }
          }}
          onPointerMove={(e) => {
            const p = start.current,
              el = area.current
            if (!p || e.pointerId !== p.id || !el) return
            const dx = p.x - e.clientX,
              dy = p.y - e.clientY
            if (Math.hypot(dx, dy) > 8) p.drag = true
            if (zoomed && p.drag) {
              el.scrollLeft = p.left + dx
              el.scrollTop = p.top + dy
            }
          }}
          onPointerCancel={() => {
            start.current = undefined
          }}
          onPointerUp={(e) => {
            const p = start.current
            if (!p || p.id !== e.pointerId) return
            start.current = undefined
            if (
              !enabled ||
              !p.mayTap ||
              p.image !== frame.image ||
              (zoomed && (p.drag || Math.hypot(p.x - e.clientX, p.y - e.clientY) > 8))
            )
              return
            const { x, y } = point(e.currentTarget, p.x, p.y)
            if (x < 0 || y < 0 || x >= frame.width || y >= frame.height) return
            const dy = p.y - e.clientY
            if (Math.abs(dy) > 10)
              scroll(x, y, (dy * frame.height) / e.currentTarget.getBoundingClientRect().height)
            else if (!p.drag && Math.abs(p.x - e.clientX) < 10) send({ action: 'tap', x, y })
          }}
          onWheel={(e) => {
            if (!enabled || zoomed) return
            const { x, y } = point(e.currentTarget, e.clientX, e.clientY)
            scroll(x, y, e.deltaY * (e.deltaMode === 1 ? 30 : 1))
          }}
        />
      </div>
      <div className="preview-feedback">
        <span>
          {zoomed
            ? mine
              ? '拖动查看，点按操作'
              : '拖动查看'
            : frame.issues > 0
              ? `资源或脚本异常 · ${frame.issues} 处`
              : frame.overflow
                ? '页面超出当前宽度'
                : mine
                  ? '可点按或上下滑动'
                  : '页面宽度合适'}
          <span className="preview-dimensions">
            {' '}
            · {frame.width} × {frame.height}
          </span>
        </span>
        {zoomable && (
          <button className="quiet" onClick={() => zoom((z) => !z)}>
            {zoomed ? (
              <>
                <ZoomOut />
                适应屏幕
              </>
            ) : (
              <>
                <ZoomIn />
                放大画面
              </>
            )}
          </button>
        )}
      </div>
    </>
  )
}
