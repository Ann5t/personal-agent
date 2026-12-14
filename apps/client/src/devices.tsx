import type { WindowSettings } from './live-list'
import { useEffect, useRef, useState } from 'react'
import { newer } from './installer'
import { ArrowRight, ChevronRight, Monitor, Smartphone, Link2 } from 'lucide-react'
import { deviceApi, describe, localConnection, beginJoinPoll } from './api'
import type { ClientAccess } from './schema'
import { BackStep, Busy, Header, Problem, Row, useAction } from './primitives'
import { useSession } from './workspace'
import { Invitation, Join } from './invitation'
import { NewCode } from './registration'
import './devices.css'
import { type PreviewStatus } from './preview'
import { DeviceDirectory, RemoveLocal, type Device } from './device-directory'
import {
  type Descriptor,
  type ExecutorStatus,
  platformName,
  localName,
  enableAfterSetup,
  ExecutionOption,
} from './device-role'

type Approval = { device: Descriptor; digits: string; expires: number; preapproved?: boolean }
type State = {
  primary?: Device
  local: Descriptor
  preview?: PreviewStatus
  windows?: WindowSettings
  executor?: ExecutorStatus
  platform: string
  active: Descriptor | null
  remote: Descriptor | null
  addresses: string[]
  public_interfaces: string[]
  default_port: number
  waiting: Approval | null
  host: null | {
    enabled: boolean
    access: ClientAccess
    address: string
    endpoint: string | null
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
const digits = (value: string) => value.slice(0, 3) + ' ' + value.slice(3)
const switchTo = async (remote: boolean, save: () => Promise<void>) => {
  await save()
  await act({ op: 'switch', remote })
  location.reload()
}

const forgetPairing = async (save: () => Promise<void>) => {
  await save()
  await act({ op: 'forget', pairing: localConnection().pairing })
  location.reload()
}

export function ReturnLocal({
  saveAll,
  revoked = false,
  offline = false,
}: {
  saveAll: () => Promise<void>
  revoked?: boolean
  offline?: boolean
}) {
  const [remote, set] = useState(false)
  const { error, run, busy } = useAction()
  useEffect(() => {
    void act({ op: 'status' })
      .then((s) => set(!!s.active))
      .catch(() => {})
  }, [])
  if (revoked)
    return (
      <>
        <button
          className="primary"
          disabled={busy}
          onClick={() => run(() => forgetPairing(saveAll))}
        >
          忘记失效连接
        </button>
        {error && (
          <button className="quiet" onClick={() => location.reload()}>
            重新检查
          </button>
        )}
        <Problem text={error} />
      </>
    )
  if (!remote) return null
  return (
    <>
      {(!offline || localConnection().registered) && (
        <button
          className="quiet"
          disabled={busy}
          onClick={() => run(() => switchTo(false, saveAll))}
        >
          返回本机工作区
        </button>
      )}
      {offline && <RemoveLocal forget={() => forgetPairing(saveAll)} />}
      <Problem text={error} />
    </>
  )
}

function DeviceName({ device, host = false }: { device: Descriptor; host?: boolean }) {
  return (
    <div className="device-name">
      {device.platform === 'android' ? <Smartphone /> : <Monitor />}
      <div>
        <h3>{device.name}</h3>
        <small>
          {host && '主设备 · '}
          {platformName(device)} · {device.version}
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
  const [view, select] = useState<'home' | 'host' | 'join' | 'code'>(standalone ? 'join' : 'home')
  const [name, edit] = useState(localName(info.platform))
  const [ip, choose] = useState('')
  const [custom, customize] = useState(false)
  const [destination, address] = useState('')
  const [port, setPort] = useState('')
  const [invite, display] = useState<Invite>()
  const runOnJoin = useRef(false)
  const [willing, chooseRole] = useState(false)
  const [ask, confirm] = useState(false)
  const [issue, report] = useState('')
  const { busy, error, run, setError } = useAction()
  const current = useRef(0)
  const leaving = useRef(false)
  const mode = useRef('')
  const host = data?.host
  const waiting = data?.waiting
  const pending = host?.pending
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
      const poll = mode.current === 'join'
      const done = poll ? beginJoinPoll() : undefined
      try {
        const next = await act({ op: poll ? 'poll' : 'status' })
        if (!live || ticket !== current.current) return
        report('')
        if (poll && next.active) {
          leaving.current = true
          if (runOnJoin.current) {
            const warning = await enableAfterSetup(next.active.id)
            if (warning) sessionStorage.setItem('execution-warning', warning)
          }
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
        done?.()
        if (live && !leaving.current) timer = window.setTimeout(load, mode.current ? 900 : 2700)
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

      confirm(false)
      if (message) notice(message)
    })
  const show = (next: typeof view) => {
    setError('')
    report('')
    confirm(false)

    select(next)
    if (next === 'join') {
      edit(localName(info.platform))
      chooseRole(false)
    }
    if (next === 'host' && data) {
      edit(data.local.name)
      chooseRole(!!data.executor?.enabled)
      const old = host?.address.split(':')[0] || ''
      const available = [...data.addresses, ...data.public_interfaces]
      choose(available.includes(old) ? old : data.addresses[0])
      customize(!!host?.endpoint)
      const [target, fixed] = host?.endpoint?.split(':') || []
      address(target || '')
      setPort(fixed || String(data.default_port))
    }
  }
  const createInvite = () =>
    perform(async () => {
      if (!host?.enabled) {
        const state = await act({
          op: 'host',
          name,
          ip,
          endpoint: custom ? destination.trim() + ':' + port.trim() : undefined,
        })
        update(state)
        if (willing && !state.executor?.enabled) {
          const warning = await enableAfterSetup('')
          if (warning) report(warning)
        } else if (!willing && state.executor?.enabled) {
          update(await act({ op: 'executor', enabled: false, workspace: '' }))
        }
      }
      const invitation = await deviceApi<Invite>({ op: 'invite' })
      mode.current = 'invite'
      display(invitation)
      select('home')
    })
  const join = (code: string, confirmed?: string) =>
    perform(async () => {
      await saveAll()
      runOnJoin.current = willing
      const state = await act({ op: 'join', code, name, confirmed })
      update(state)
    })
  const change = async (body: Body) => {
    current.current++
    try {
      update(await act(body))
    } finally {
      current.current++
    }
  }
  const directory = (children?: React.ReactNode) => (
    <DeviceDirectory
      remote={!!active}
      local={
        data?.primary
          ? {
              primary: data.primary,
              peers: host?.peers || [],
              self_id: data.primary.device.id,
              access: host?.access || { devices: true, backup: false },
            }
          : undefined
      }
      executor={data?.executor}
      preview={data?.preview}
      windows={data?.windows}
      change={change}
      forget={() => forgetPairing(saveAll)}
      add={active ? () => show('code') : host?.enabled ? createInvite : () => show('host')}
    >
      {children}
    </DeviceDirectory>
  )
  const roleChoice = (
    <ExecutionOption configuring checked={willing} onChange={chooseRole} busy={busy} />
  )
  const errorView = <Problem text={error || issue} />
  let content
  if (!data) content = <Busy />
  else if (waiting?.preapproved)
    content = (
      <>
        <p>
          <Busy /> 正在加入“{waiting.device.name}”…
        </p>
        <button className="quiet" onClick={() => action({ op: 'cancel_join' })}>
          取消连接
        </button>
      </>
    )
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
          请核对两边的数字。加入后可读写项目、配置模型和搜索、确认执行。管理设备和导出加密备份由主设备单独设置。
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
  else if (view === 'code' && (!active || info.client_access?.devices))
    content = <NewCode remote={!!active} close={() => show('home')} />
  else if (invite)
    content = (
      <>
        <h3>用另一台设备扫码</h3>
        {host?.endpoint && <p className="hint">主设备地址 {host.endpoint}</p>}
        <Invitation {...invite} />
        <button
          className="quiet"
          disabled={busy}
          onClick={() =>
            perform(async () => {
              update(await act({ op: 'cancel_invite' }))
              show('code')
            })
          }
        >
          改用直接加入的连接码
        </button>
        <button className="quiet" onClick={() => action({ op: 'cancel_invite' })}>
          取消邀请
        </button>
      </>
    )
  else if (data.remote && active)
    content = directory(
      <>
        {info.linked &&
          info.linked.version !== info.version &&
          (newer(info.version, info.linked.version) && onUpdate ? (
            <button className="subtle" onClick={onUpdate}>
              更新本机 <ChevronRight />
            </button>
          ) : (
            <p className="hint">
              本机 {info.version} · 主设备 {info.linked.version}。请检查更新。
            </p>
          ))}
        {!onMobile && localConnection().registered && (
          <button
            className="quiet"
            disabled={busy}
            onClick={() => perform(() => switchTo(false, saveAll))}
          >
            返回本机工作区
          </button>
        )}
      </>,
    )
  else if (data.remote)
    content = (
      <>
        <DeviceName device={data.remote} host />
        <button
          className="primary"
          disabled={busy}
          onClick={() => perform(() => switchTo(true, saveAll))}
        >
          重新连接
        </button>
        {ask ? (
          <>
            <p>再次加入需要新的连接码。</p>
            <div className="actions">
              <button className="quiet" onClick={() => confirm(false)}>
                取消
              </button>
              <button
                className="subtle danger"
                disabled={busy}
                onClick={() => perform(() => forgetPairing(saveAll))}
              >
                确认移除
              </button>
            </div>
          </>
        ) : (
          <button className="quiet danger" onClick={() => confirm(true)}>
            移除本机
          </button>
        )}
      </>
    )
  else if (view === 'join' && !host?.enabled)
    content = (
      <>
        {!standalone && <h3>连接电脑或服务器</h3>}
        <Join
          role={roleChoice}
          name={name}
          editName={edit}
          join={join}
          pending={busy}
          android={onMobile}
          clearIssue={() => {
            setError('')
            report('')
          }}
        />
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
          本机名称
          <input maxLength={40} value={name} onChange={(e) => edit(e.target.value)} />
        </label>
        {roleChoice}
        <label>
          使用的网络
          <select value={ip} onChange={(e) => choose(e.target.value)}>
            {[...data.addresses, ...(custom ? data.public_interfaces : [])].map((s) => (
              <option key={s} value={s}>
                {s === '127.0.0.1' ? '仅本机测试' : s}
              </option>
            ))}
          </select>
        </label>
        <label className="device-custom">
          <input
            type="checkbox"
            checked={custom}
            onChange={(e) => {
              customize(e.target.checked)
              if (!e.target.checked && !data.addresses.includes(ip)) choose(data.addresses[0])
              if (e.target.checked && ip === '127.0.0.1' && data.public_interfaces.length) {
                choose(data.public_interfaces[0])
                address(data.public_interfaces[0])
              }
            }}
          />
          使用公网 IP 或固定端口
        </label>
        {custom && (
          <div className="device-endpoint">
            <label>
              其他设备连接的 IP
              <input
                inputMode="decimal"
                placeholder="公网 IPv4"
                value={destination}
                onChange={(e) => address(e.target.value)}
                autoComplete="off"
                autoCapitalize="none"
                maxLength={15}
              />
            </label>
            <label>
              设备端口
              <input
                inputMode="numeric"
                maxLength={5}
                value={port}
                onChange={(e) => setPort(e.target.value)}
              />
            </label>
          </div>
        )}
        <p className="hint">
          {ip === '127.0.0.1'
            ? '此选项供本机测试，其他电脑和手机无法直接访问。'
            : custom
              ? '云服务器请填公网 IPv4，只需让设备能访问这个 TCP 端口。管理页仍仅限本机。'
              : '选择手机和电脑可以访问的局域网或专网地址。'}
        </p>
        <button
          className="primary"
          disabled={
            busy || !name.trim() || !ip || (custom && (!destination.trim() || !port.trim()))
          }
          onClick={createInvite}
        >
          开启连接并生成邀请
        </button>
        <button className="quiet" onClick={() => show('home')}>
          取消
        </button>
      </>
    )
  else if (host?.enabled)
    content = directory(
      <>
        <details className="client-access">
          <summary>已连接设备的权限</summary>
          <p className="hint">主设备地址 {host.endpoint || host.address}</p>
          <p className="hint">所有已连接的设备都能配置模型和搜索。以下设置对它们同时生效。</p>
          {(['devices', 'backup'] as const).map((permission) => (
            <label key={permission} className="device-custom">
              <input
                type="checkbox"
                checked={host.access[permission]}
                disabled={busy}
                onChange={(e) => {
                  const enabled = e.target.checked
                  void perform(async () => {
                    update(await act({ op: 'set_client_access', permission, enabled }))
                  })
                }}
              />
              {permission === 'devices' ? '管理设备（添加和移除）' : '导出加密备份'}
            </label>
          ))}
        </details>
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
      </>,
    )
  else {
    const connect = (
      <Row icon={<Link2 />} tail={<ArrowRight />} onClick={() => show('join')}>
        连接电脑或服务器
      </Row>
    )
    content = onMobile
      ? connect
      : directory(
          <>
            {host?.problem && <Problem text={host.problem} />}
            {connect}
          </>,
        )
  }
  return (
    <>
      {standalone && <Header title="连接电脑或服务器" />}
      <div className={(standalone ? 'panel-scroll ' : '') + 'stack device-flow'}>
        {errorView}
        {waiting ? (
          <BackStep
            onBack={() =>
              perform(async () => {
                update(await act({ op: 'cancel_join' }))
                select('join')
              })
            }
          />
        ) : invite && !pending ? (
          <BackStep onBack={() => action({ op: 'cancel_invite' })} />
        ) : ask ? (
          <BackStep onBack={() => confirm(false)} />
        ) : !standalone && view !== 'home' ? (
          <BackStep onBack={() => show('home')} />
        ) : null}
        {content}
      </div>
    </>
  )
}
