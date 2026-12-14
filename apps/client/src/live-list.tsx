import { useEffect, useState } from 'react'
import { ChevronRight, Globe2, Monitor, Settings2 } from 'lucide-react'
import { api, describe, deviceApi } from './api'
import { useSession } from './workspace'
import { BackStep, Busy, Header, Problem, Row, useAction } from './primitives'
import { newRequest, type PublicDns } from './schema'
import './live.css'

type Env = 'browser' | 'desktop'
export const environments = { browser: '独立浏览器', desktop: '虚拟桌面' }
type Status = {
  enabled: boolean
  ready: boolean
  problem?: string | null
  saved: boolean
  dns?: PublicDns | null
}
export type WindowSettings = Record<Env, Status>
type Slot = {
  offer: string
  device: string
  session?: string | null
  window: Env
  name: string
  platform: string
  failed: boolean
}
export const remote = <T = void,>(input: object, signal?: AbortSignal) =>
  api<T>({ op: 'window', input }, signal)

export function LiveList({
  previous,
  visible,
  device,
}: {
  previous: boolean
  visible: boolean
  device?: string
}) {
  const { info, panel } = useSession()
  const [items, set] = useState<Slot[]>()
  const { error, setError, busy, run } = useAction()
  const [problem, report] = useState('')
  const [choose, select] = useState<Slot>()
  useEffect(() => {
    if (!visible) return
    let timer = 0
    const controller = new AbortController()
    const refresh = async () => {
      try {
        if (!document.hidden) {
          const all = await remote<Slot[]>({ kind: 'list' }, controller.signal)
          if (!controller.signal.aborted) {
            set(all.filter((item) => !device || item.device === device))
            report('')
          }
        }
      } catch (e) {
        if (!controller.signal.aborted) report(describe(e))
      }
      if (!controller.signal.aborted) timer = window.setTimeout(refresh, 3000)
    }
    void refresh()
    return () => {
      controller.abort()
      window.clearTimeout(timer)
    }
  }, [device, visible])
  const open = (item: Slot) =>
    run(async () => {
      const viewer = newRequest()
      const session =
        item.session ||
        (await remote<{ session: string }>({ kind: 'start', offer: item.offer, viewer })).session
      select(undefined)
      panel({ view: 'screen', session, viewer, name: item.name, env: item.window })
    })
  const cancel = () => {
    select(undefined)
    setError('')
  }
  const mobile = info.platform === 'android'
  return (
    <>
      <Header
        title={choose ? '打开' + environments[choose.window] : '设备现场'}
        previous={previous || !!choose}
      />
      <div className="panel-scroll stack live-list">
        <Problem text={error || problem} />
        {choose ? (
          <>
            <BackStep onBack={cancel} />
            <h3>{choose.name}</h3>
            <p>
              {choose.window === 'browser'
                ? '在专用浏览器里打开网页。会保留网站的登录状态。'
                : '启动专用虚拟机。磁盘副本上的更改会保留，虚拟机没有网络。'}
            </p>
            <p className="hint">
              打开后由你接管。画面不会自动发给模型。返回会暂停接管，窗口仍在运行。
            </p>
            <div className="live-bar">
              <button className="subtle" disabled={busy} onClick={cancel}>
                取消
              </button>
              <button className="primary" disabled={busy} onClick={() => void open(choose)}>
                打开并接管
              </button>
            </div>
          </>
        ) : (
          <>
            {!items && !problem && <Busy />}
            {items?.length === 0 && !problem && (
              <>
                <h3>还没有可查看的窗口</h3>
                <p className="hint">
                  在执行设备上开启独立浏览器或虚拟桌面。Linux 可在「连接码与设备」里设置。
                </p>
              </>
            )}
            {items?.map((slot) => (
              <Row
                key={slot.offer}
                disabled={busy}
                icon={slot.window === 'browser' ? <Globe2 /> : <Monitor />}
                tail={<ChevronRight />}
                onClick={() => {
                  setError('')
                  if (slot.session) void open(slot)
                  else select(slot)
                }}
              >
                {environments[slot.window]}
                <small>
                  {slot.name} ·{' '}
                  {slot.session ? '查看现场' : slot.failed ? '连接中断，核对后再打开' : '未打开'}
                </small>
              </Row>
            ))}
            {!mobile && (
              <Row
                icon={<Settings2 />}
                tail={<ChevronRight />}
                onClick={() => panel({ view: 'windowsSetup' })}
              >
                设置本机独立环境
              </Row>
            )}
            {mobile && !device && (
              <button className="quiet" onClick={() => panel({ view: 'devices' })}>
                我的设备
              </button>
            )}
          </>
        )}
      </div>
    </>
  )
}

export function SetupWindows() {
  const { info, notice } = useSession()
  const [settings, set] = useState<WindowSettings>()
  const [env, pick] = useState<Env>()
  const [erase, ask] = useState(false)
  const [disk, path] = useState('')
  const [dns, resolve] = useState<PublicDns>('system')
  const { busy, error, run, setError } = useAction()
  useEffect(() => {
    const abort = new AbortController()
    deviceApi<{ windows: WindowSettings }>({ op: 'status' }, abort.signal)
      .then((x) => set(x.windows))
      .catch((e) => {
        if (!abort.signal.aborted) setError(describe(e))
      })
    return () => abort.abort()
  }, [setError])
  const status = env && settings?.[env]
  const change = (enabled: boolean, erase = false) =>
    run(async () => {
      const result = await deviceApi<{ windows: WindowSettings }>({
        op: 'set_window',
        window: env,
        workspace: info.linked?.id || '',
        enabled,
        erase,
        image: enabled && env === 'desktop' && !status?.saved ? disk.trim() : undefined,
        dns: enabled && env === 'browser' ? dns : undefined,
      })
      set(result.windows)
      ask(false)
      path('')
      pick(undefined)
      notice(
        erase
          ? '已清除专用环境'
          : enabled
            ? '已开启，可从「设备现场」打开'
            : '已关闭，保留专用数据',
      )
    })
  const back = () => {
    if (erase) ask(false)
    else {
      path('')
      pick(undefined)
    }
    setError('')
  }
  return (
    <>
      <Header title={env ? environments[env] : '本机独立环境'} previous />
      <div className="panel-scroll stack live-list">
        {!settings && !error && <Busy />}
        {!env &&
          settings &&
          (['browser', 'desktop'] as Env[]).map((kind) => (
            <Row
              key={kind}
              icon={kind === 'browser' ? <Globe2 /> : <Monitor />}
              tail={<ChevronRight />}
              onClick={() => {
                setError('')
                resolve(settings[kind].dns || info.public_dns || 'system')
                pick(kind)
              }}
            >
              {environments[kind]}
              <small>
                {settings[kind].ready
                  ? '已开启'
                  : settings[kind].enabled
                    ? '检查环境'
                    : settings[kind].saved
                      ? '已关闭 · 保留数据'
                      : '未开启'}
              </small>
            </Row>
          ))}
        {env && status && (
          <>
            <BackStep onBack={back} />
            <Problem text={status.problem || ''} />
            {erase ? (
              <>
                <h3>清除{env === 'browser' ? '此浏览器的登录信息和资料' : '虚拟磁盘副本'}？</h3>
                <p>
                  此操作无法撤销。
                  {env === 'desktop' ? '不会删除原始镜像。' : '不会改动日常使用的浏览器。'}
                </p>
                <div className="live-bar">
                  <button className="subtle" disabled={busy} onClick={back}>
                    取消
                  </button>
                  <button
                    className="danger"
                    disabled={busy}
                    onClick={() => void change(false, true)}
                  >
                    确认清除
                  </button>
                </div>
              </>
            ) : status.enabled ? (
              <>
                <p>
                  {status.ready
                    ? '已授权绑定的设备查看和操作这个独立环境。'
                    : '环境未就绪，可以关闭后重新检查。'}
                </p>
                <p className="hint">
                  关闭会结束当前窗口。请先保存工作{env === 'desktop' ? '并关机' : ''}
                  。专用数据会保留在本机。
                </p>
                <button className="subtle" disabled={busy} onClick={() => void change(false)}>
                  关闭并保留数据
                </button>
              </>
            ) : (
              <>
                {env === 'browser' ? (
                  <>
                    <p>
                      专用浏览器只打开公开 HTTPS 网页，登录状态会保留。
                      {info.platform === 'windows'
                        ? '需要 Microsoft Edge。'
                        : '需要 Chromium 和 Python 3。'}
                    </p>
                    <label>
                      域名解析
                      <select
                        aria-label="域名解析"
                        disabled={busy}
                        value={dns}
                        onChange={(e) => resolve(e.target.value as PublicDns)}
                      >
                        <option value="system">系统</option>
                        <option value="cloudflare">Cloudflare</option>
                        <option value="google">Google</option>
                      </select>
                    </label>
                    {dns !== 'system' && (
                      <p className="hint">访问的网站域名会发给所选的 DNS 服务。</p>
                    )}
                  </>
                ) : (
                  <>
                    <p>
                      需要 QEMU x86_64 和 1.5 GB
                      可用内存。只操作磁盘副本，不共享本机文件，不连接网络。
                    </p>
                    {!status.saved && (
                      <label>
                        可启动的 x86 磁盘镜像
                        <input
                          value={disk}
                          disabled={busy}
                          onChange={(e) => path(e.target.value)}
                          placeholder="本机 .img 或 .raw 的完整路径"
                          autoComplete="off"
                        />
                      </label>
                    )}
                  </>
                )}
                <p className="hint">
                  开启后，所有已绑定的设备都能查看和操作这个环境，包括已登录的账号。
                </p>
                <button
                  className="primary"
                  disabled={busy || (env === 'desktop' && !status.saved && !disk.trim())}
                  onClick={() => void change(true)}
                >
                  {busy
                    ? '正在准备…'
                    : status.saved
                      ? '重新开启'
                      : env === 'desktop'
                        ? '导入副本并开启'
                        : '允许并开启'}
                </button>
                {status.saved && (
                  <button className="danger" disabled={busy} onClick={() => ask(true)}>
                    清除专用数据
                  </button>
                )}
              </>
            )}
          </>
        )}
        <Problem text={error} />
      </div>
    </>
  )
}
