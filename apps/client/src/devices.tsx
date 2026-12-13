import { useEffect, useRef, useState } from 'react'
import { newer } from './installer'
import { ArrowRight, ChevronRight, Monitor, Smartphone, Plus, Link2 } from 'lucide-react'
import { deviceApi, describe } from './api'
import { Busy, Header, Problem, Row, useAction } from './primitives'
import { useSession } from './workspace'
import { Invitation, Join } from './invitation'
import './devices.css'
import { PreviewEntry, type PreviewStatus } from './preview'
import { ExecutorEntry, type ExecutorStatus } from './runs'

type Descriptor = {
  id: string
  name: string
  version: string
  platform: string
  architecture: string
}
type Device = { device: Descriptor; online: boolean; since: number }
type Approval = { device: Descriptor; digits: string; expires: number }
type State = {
  preview?: PreviewStatus
  executor?: ExecutorStatus
  platform: string
  active: Descriptor | null
  remote: Descriptor | null
  addresses: string[]
  waiting: Approval | null
  host: null | {
    enabled: boolean
    address: string
    device: Descriptor
    problem: string | null
    peers: Device[]
    pending: Approval | null
    expires: number | null
  }
}
type Invite = { code: string; expires: number }
type Body = { op: string; [key: string]: unknown }
const act = (body: Body) => deviceApi<State>(body)
const localName = (platform: string) =>
  platform === 'android' ? '安卓手机' : platform === 'windows' ? 'Windows 电脑' : 'Linux 电脑'
const digits = (value: string) => value.slice(0, 3) + ' ' + value.slice(3)
const switchTo = async (remote: boolean, save: () => Promise<void>) => {
  await save()
  await act({ op: 'switch', remote })
  location.reload()
}

export function ReturnLocal({ saveAll }: { saveAll: () => Promise<void> }) {
  const [remote, set] = useState(false)
  const { error, run, busy } = useAction()
  useEffect(() => {
    void act({ op: 'status' })
      .then((s) => set(!!s.active))
      .catch(() => {})
  }, [])
  if (!remote) return null
  return (
    <>
      <button className="quiet" disabled={busy} onClick={() => run(() => switchTo(false, saveAll))}>
        返回本机
      </button>
      <Problem text={error} />
    </>
  )
}

function DeviceName({ device }: { device: Descriptor }) {
  return (
    <div className="device-name">
      {device.platform === 'android' ? <Smartphone /> : <Monitor />}
      <div>
        <h3>{device.name}</h3>
        <small>
          {device.platform} · {device.architecture} · {device.version}
        </small>
      </div>
    </div>
  )
}

export function Devices({
  standalone = false,
  onUpdate,
}: {
  standalone?: boolean
  onUpdate?: () => void
}) {
  const { info, saveAll, notice } = useSession()
  const [data, set] = useState<State>()
  const [view, select] = useState<'home' | 'host' | 'join'>(standalone ? 'join' : 'home')
  const [name, edit] = useState(localName(info.platform))
  const [ip, choose] = useState('')
  const [invite, display] = useState<Invite>()
  const [selected, inspect] = useState('')
  const [ask, confirm] = useState(false)
  const [issue, report] = useState('')
  const { busy, error, run, setError } = useAction()
  const current = useRef(0)
  const leaving = useRef(false)
  const mode = useRef('')
  const host = data?.host
  const waiting = data?.waiting
  const pending = host?.pending
  const peer = host?.peers.find((p) => p.device.id === selected)
  const active = data?.active
  const onMobile = info.platform === 'android'
  const update = (next: State) => {
    set(next)
    if (!next.host?.expires) display(undefined)
    mode.current = next.waiting ? 'join' : next.host?.expires || next.host?.pending ? 'invite' : ''
  }
  useEffect(() => {
    let live = true,
      timer: number | undefined
    async function load() {
      const ticket = current.current
      try {
        const poll = mode.current === 'join'
        const next = await act({ op: poll ? 'poll' : 'status' })
        if (!live || ticket !== current.current) return
        report('')
        if (poll && next.active) {
          leaving.current = true
          sessionStorage.setItem('just-connected', next.active.id)
          location.reload()
          return
        }
        if (poll && !next.waiting) report('本次连接已结束，请重新获取邀请。')
        if (mode.current === 'invite' && !next.host?.expires && !next.host?.pending)
          report('邀请已失效，请重新添加设备。')
        update(next)
      } catch (e) {
        if (!live || ticket !== current.current) return
        report(describe(e))
        if (mode.current === 'join') {
          try {
            const status = await act({ op: 'status' })
            if (live && ticket === current.current) update(status)
          } catch {
            /* The next status poll retries the local service. */
          }
        }
      } finally {
        if (live) timer = window.setTimeout(load, mode.current ? 900 : 2700)
      }
    }
    void load()
    return () => {
      live = false
      clearTimeout(timer)
      if (!leaving.current && mode.current)
        void act({ op: mode.current === 'join' ? 'cancel_join' : 'cancel_invite' }).catch(() => {})
    }
  }, [])
  const perform = (fn: () => Promise<void>) =>
    run(async () => {
      current.current++
      report('')
      try {
        await fn()
      } finally {
        current.current++
      }
    })
  const action = (body: Body, message?: string) =>
    perform(async () => {
      const next = await act(body)
      update(next)
      select('home')
      inspect('')
      confirm(false)
      if (message) notice(message)
    })
  const show = (next: typeof view) => {
    setError('')
    report('')
    confirm(false)
    inspect('')
    select(next)
    if (next === 'host' && data) {
      edit(host?.device.name || localName(info.platform))
      const old = host?.address.split(':')[0] || ''
      choose(data.addresses.includes(old) ? old : data.addresses[0])
    }
  }
  const createInvite = () =>
    perform(async () => {
      if (!host?.enabled) {
        const state = await act({ op: 'host', name, ip })
        update(state)
      }
      const invitation = await deviceApi<Invite>({ op: 'invite' })
      mode.current = 'invite'
      display(invitation)
      select('home')
    })
  const join = (code: string) =>
    perform(async () => {
      await saveAll()
      const state = await act({ op: 'join', code, name })
      update(state)
    })
  const errorView = <Problem text={error || issue} />
  let content
  if (!data) content = <Busy />
  else if (waiting)
    content = (
      <>
        <h3>请在{waiting.device.name}上确认</h3>
        <p>核对两边的数字。连接后会打开电脑上的对话，本机记录保留在原处。</p>
        <strong aria-label={'核对数字 ' + Array.from(waiting.digits).join(' ')} className="digits">
          {digits(waiting.digits)}
        </strong>
        <p className="hint">
          <Busy /> 正在等待确认…
        </p>
        <button className="quiet" onClick={() => action({ op: 'cancel_join' })}>
          取消连接
        </button>
      </>
    )
  else if (pending)
    content = (
      <>
        <DeviceName device={pending.device} />
        <h3>允许这台设备连接？</h3>
        <p>
          请核对两边的数字。允许后，它能查看和修改项目、访问对话与资料、使用已接入的模型。模型密钥留在这里。
        </p>
        <strong aria-label={'核对数字 ' + Array.from(pending.digits).join(' ')} className="digits">
          {digits(pending.digits)}
        </strong>
        <div className="actions">
          <button
            className="subtle"
            disabled={busy}
            onClick={() =>
              action({ op: 'approve', id: pending.device.id, allow: false }, '已拒绝连接')
            }
          >
            拒绝
          </button>
          <button
            className="primary"
            disabled={busy}
            onClick={() =>
              action({ op: 'approve', id: pending.device.id, allow: true }, '已允许连接')
            }
          >
            数字一致，允许
          </button>
        </div>
      </>
    )
  else if (invite)
    content = (
      <>
        <h3>用另一台设备扫码</h3>
        <Invitation {...invite} />
        <button className="quiet" onClick={() => action({ op: 'cancel_invite' })}>
          取消邀请
        </button>
      </>
    )
  else if (data.remote)
    content = (
      <>
        <DeviceName device={active && info.linked ? info.linked : data.remote} />
        {active &&
          info.linked &&
          info.linked.version !== info.version &&
          (newer(info.version, info.linked.version) && onUpdate ? (
            <button className="subtle" onClick={onUpdate}>
              更新本机 <ChevronRight />
            </button>
          ) : (
            <p className="hint">
              本机 {info.version}。
              {newer(info.linked.version, info.version)
                ? '请先在电脑上更新并重启主服务。'
                : '请核对两端的版本。'}
            </p>
          ))}
        <p>
          {active
            ? '正在查看这台电脑上的记录，未发送的草稿保存在本机。'
            : '现在使用本机记录。切换后会打开电脑上的项目，本机记录仍然保留。'}
        </p>
        <button
          className="primary"
          disabled={busy}
          onClick={() => perform(() => switchTo(!active, saveAll))}
        >
          {active ? '返回本机' : '使用这台电脑'}
        </button>
        {ask ? (
          <>
            <p>本机将忘记连接凭据。下次需要重新配对。电脑不在线时，还需在电脑上移除此设备。</p>
            <div className="actions">
              <button className="quiet" onClick={() => confirm(false)}>
                取消
              </button>
              <button
                className="subtle"
                disabled={busy}
                onClick={() =>
                  perform(async () => {
                    await saveAll()
                    await act({ op: 'forget' })
                    location.reload()
                  })
                }
              >
                确认断开
              </button>
            </div>
          </>
        ) : (
          <button className="quiet" onClick={() => confirm(true)}>
            忘记这台电脑
          </button>
        )}
      </>
    )
  else if (view === 'join' && !host?.enabled)
    content = (
      <>
        {!standalone && <h3>连接我的电脑</h3>}
        <Join name={name} editName={edit} join={join} pending={busy} android={onMobile} />
        {!standalone && (
          <button className="quiet" onClick={() => show('home')}>
            返回
          </button>
        )}
      </>
    )
  else if (view === 'host')
    content = (
      <>
        <h3>让其他设备连接这里</h3>
        <label>
          这台电脑的名称
          <input maxLength={40} value={name} onChange={(e) => edit(e.target.value)} />
        </label>
        <label>
          使用的网络
          <select value={ip} onChange={(e) => choose(e.target.value)}>
            {data.addresses.map((s) => (
              <option key={s} value={s}>
                {s === '127.0.0.1' ? '仅本机测试' : s}
              </option>
            ))}
          </select>
        </label>
        <p className="hint">
          {ip === '127.0.0.1'
            ? '此选项供本机测试，其他电脑和手机无法直接访问。'
            : '选择手机能访问的局域网或专网地址。只有你确认的设备才能读取和修改这里的内容。'}
        </p>
        <button className="primary" disabled={busy || !name.trim() || !ip} onClick={createInvite}>
          开启连接并生成邀请
        </button>
        <button className="quiet" onClick={() => show('home')}>
          取消
        </button>
      </>
    )
  else if (peer)
    content = (
      <>
        <DeviceName device={peer.device} />
        <p className="hint">
          {peer.online ? '在线' : '离线'} · {new Date(peer.since).toLocaleDateString('zh-CN')} 加入
        </p>
        {ask ? (
          <>
            <p>移除后，此设备无法再读取或修改电脑上的记录。已经下载到设备上的文件会保留。</p>
            <div className="actions">
              <button className="subtle" onClick={() => confirm(false)}>
                取消
              </button>
              <button
                className="primary"
                disabled={busy}
                onClick={() => action({ op: 'remove', id: peer.device.id }, '设备已移除')}
              >
                确认移除
              </button>
            </div>
          </>
        ) : (
          <button className="quiet danger" onClick={() => confirm(true)}>
            移除设备
          </button>
        )}
        <button className="quiet" onClick={() => show('home')}>
          返回
        </button>
      </>
    )
  else if (host?.enabled)
    content = (
      <>
        <div>
          <h3>{host.device.name}</h3>
          <p className="hint">{host.address} · 已开放连接</p>
        </div>
        <button className="subtle" disabled={busy} onClick={createInvite}>
          <Plus />
          添加设备
        </button>
        <div>
          {host.peers.map((p) => (
            <Row
              key={p.device.id}
              icon={p.device.platform === 'android' ? <Smartphone /> : <Monitor />}
              tail={<ChevronRight />}
              onClick={() => inspect(p.device.id)}
            >
              {p.device.name}
              <small>{p.online ? '在线' : '离线'}</small>
            </Row>
          ))}
        </div>
        {ask ? (
          <>
            <p>这台电脑不再接收连接，已配对的设备会离线。项目资料和配对记录会保留。</p>
            <div className="actions">
              <button className="quiet" onClick={() => confirm(false)}>
                取消
              </button>
              <button className="subtle" onClick={() => action({ op: 'shutdown' })}>
                确认关闭
              </button>
            </div>
          </>
        ) : (
          <button className="quiet" onClick={() => confirm(true)}>
            关闭设备连接
          </button>
        )}
      </>
    )
  else
    content = (
      <>
        {host?.problem && <Problem text={host.problem} />}
        {!onMobile && (
          <>
            <h3>允许自己的设备连接</h3>
            <p>在手机上打开这里的项目和对话。只有经过你确认的设备才能连接。</p>
            <button className="primary" onClick={() => show('host')}>
              <Plus />
              添加设备
            </button>
          </>
        )}
        <Row icon={<Link2 />} tail={<ArrowRight />} onClick={() => show('join')}>
          连接我的电脑
        </Row>
      </>
    )
  return (
    <>
      {standalone && <Header title="连接我的电脑" />}
      <div className={(standalone ? 'panel-scroll ' : '') + 'stack device-flow'}>
        {errorView}
        {content}
        {data &&
          view === 'home' &&
          !standalone &&
          !selected &&
          !waiting &&
          !pending &&
          !invite &&
          !ask && (
            <>
              <ExecutorEntry state={data.executor} key={String(data.executor?.enabled)} />
              <PreviewEntry state={data.preview} />
            </>
          )}
      </div>
    </>
  )
}
