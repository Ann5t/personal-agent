import type { WindowSettings } from './live-list'
import { useEffect, useRef, useState, type ReactNode } from 'react'
import {
  AppWindow,
  MonitorPlay,
  ChevronRight,
  Monitor,
  Smartphone,
  Server,
  Cpu,
} from 'lucide-react'
import { api, describe } from './api'
import { BackStep, Busy, Problem, Row, useAction } from './primitives'
import { ExecutionOption, platformName, type Descriptor, type ExecutorStatus } from './device-role'
import { PreviewEntry, type PreviewStatus } from './preview'
import { useSession } from './workspace'
import { DeviceTools, RemoteTools } from './device-tools'
import type { ClientAccess } from './schema'

import type { LabPackage } from './device-role'

function OptionalRuntime({
  name,
  state,
  hint,
  children,
  removeLabel,
  busy,
  change,
}: {
  name: string
  state: LabPackage
  hint: string
  children?: React.ReactNode
  removeLabel: string
  busy: boolean
  change: (ready: boolean) => void
}) {
  const { installing, ready, bytes, total, issue } = state
  const percent = Math.floor((bytes * 100) / Math.max(total, 1))
  return (
    <details className="python-pack">
      <summary>
        {installing
          ? (percent >= 100 ? '正在校验' : '正在准备') + ' · ' + name + ' ' + percent + '%'
          : ready
            ? name + '已就绪'
            : issue
              ? name + '未就绪'
              : '添加' + name}
      </summary>
      <p className="hint">{ready ? '仅在隔离区内使用。移除不影响已保存的文件。' : hint}</p>
      {children}
      <Problem text={issue || ''} />
      <button
        type="button"
        className="soft"
        disabled={busy}
        onClick={() => change(!ready && !installing)}
      >
        {ready ? removeLabel : installing ? '取消下载' : '下载并校验'}
      </button>
    </details>
  )
}

export type Device = {
  device: Descriptor
  label: string
  online: boolean
  executor: boolean
  ready: boolean
  since?: number
  roles: {
    python: boolean
    preview: boolean
    tools?: boolean
    browser?: boolean
    desktop?: boolean
  }
}
export type Directory = { primary: Device; peers: Device[]; self_id: string; access: ClientAccess }

function DeviceIcon({ device, primary }: { device: Descriptor; primary: boolean }) {
  if (primary) return <Server />
  if (device.platform === 'android') return <Smartphone />
  return device.platform === 'linux' ? <Cpu /> : <Monitor />
}

function status(row: Device, primary: boolean) {
  const roles = [primary ? '主设备' : '客户端']
  if (row.executor) roles.push(row.ready || !row.online ? '执行端' : '执行端未就绪')
  return roles.join(' · ')
}

export function DeviceDirectory({
  local,
  remote,
  executor,
  preview,
  windows,
  change,
  forget,
  add,
  children,
}: {
  local?: Directory
  remote: boolean
  executor?: ExecutorStatus
  preview?: PreviewStatus
  windows?: WindowSettings
  change: (body: { op: string; [key: string]: unknown }) => Promise<void>
  forget: () => Promise<void>
  add: () => void
  children?: ReactNode
}) {
  const { info, notice, panel } = useSession()
  const [other, set] = useState<Directory>()
  const [issue, report] = useState('')
  const [selected, inspect] = useState('')
  const [name, edit] = useState('')
  const [mode, show] = useState<'view' | 'rename' | 'remove'>('view')
  const { run, busy, error, setError } = useAction()
  const revision = useRef(0)
  const list = remote ? other : local
  const canManage = !remote || (!!list?.access.devices && !!info.client_access?.devices)
  // A client can change its own grants before the next directory heartbeat.
  // Use the local sandbox result right away, not the previous remote lease.
  const rows = list
    ? [list.primary, ...list.peers].map((item) => {
        if (!remote || item.device.id !== list.self_id || !executor) return item
        const roles = {
          python: executor.enabled && executor.target?.runtime !== 'Local tools',
          tools: executor.enabled && !!executor.tools?.length,
          preview: !!preview?.enabled,
          browser: !!windows?.browser.enabled,
          desktop: !!windows?.desktop.enabled,
        }
        return {
          ...item,
          roles,
          executor: roles.python || roles.tools || roles.preview || roles.browser || roles.desktop,
          ready:
            executor.ready ||
            !!preview?.ready ||
            !!windows?.browser.ready ||
            !!windows?.desktop.ready,
        }
      })
    : []
  const row = rows.find((m) => m.device.id === selected)
  const own = selected === list?.self_id
  const primary = selected === list?.primary.device.id
  const open = (id = '') => {
    inspect(id)
    show('view')
    setError('')
  }
  const back = () => (mode === 'view' ? open() : open(selected))
  useEffect(() => {
    if (!remote) return
    const controller = new AbortController()
    let timer: number | undefined
    const load = async () => {
      const ticket = revision.current
      try {
        if (document.hidden) return
        const result = await api<Directory>({ op: 'members', action: 'list' }, controller.signal)
        if (controller.signal.aborted || ticket !== revision.current) return
        if (!result.primary) throw Error('请更新主设备后查看完整列表。')
        set(result)
        report('')
      } catch (e) {
        if (!controller.signal.aborted && ticket === revision.current) report(describe(e))
      } finally {
        if (!controller.signal.aborted) timer = window.setTimeout(load, 3500)
      }
    }
    void load()
    return () => {
      clearTimeout(timer)
      controller.abort()
    }
  }, [remote, info.client_access?.devices])
  const save = () =>
    run(async () => {
      const id = selected
      if (!row || !id) return
      if (remote) {
        const next = await api<Directory>({
          op: 'members',
          action: 'rename',
          id,
          name: name.trim(),
        })
        revision.current++
        set(next)
      } else await change({ op: 'rename', id, name: name.trim() })
      open()
      notice('设备名已更新')
    })
  const remove = () =>
    run(async () => {
      if (!row || primary) return
      if (own) return forget()
      if (remote) {
        await api({ op: 'members', action: 'remove', id: selected })
        revision.current++
        set(
          (prev) => prev && { ...prev, peers: prev.peers.filter((m) => m.device.id !== selected) },
        )
      } else await change({ op: 'remove', id: selected })
      open()
      notice('已移除设备')
    })
  if (!list)
    return issue ? (
      <>
        <Problem text={error || issue} />
        {remote && <RemoveLocal forget={forget} />}
        {children}
      </>
    ) : (
      <Busy />
    )
  const problem = <Problem text={error || issue} />
  if (selected && !row)
    return (
      <>
        <BackStep onBack={() => open()} />
        <p>这台设备已移除。</p>
      </>
    )
  if (!row)
    return (
      <>
        {problem}
        {canManage ? (
          <button className="subtle add-device" onClick={add}>
            添加设备
          </button>
        ) : (
          <p className="hint">要添加或移除其他设备，请在主设备上开启“管理设备”。</p>
        )}
        <div className="device-list">
          {rows.map((item) => {
            const d = item.device,
              isHost = d.id === list.primary.device.id
            const isSelf = d.id === list.self_id
            return (
              <Row
                key={d.id}
                icon={<DeviceIcon device={d} primary={isHost} />}
                className="device-item"
                onClick={() => open(d.id)}
                tail={<ChevronRight />}
              >
                <span className="device-title">
                  <bdi>{item.label}</bdi>
                  {isSelf && <span className="here">本机</span>}
                </span>
                <small>
                  {platformName(d)} · {status(item, isHost)}
                </small>
                <span className={'presence' + (item.online ? ' online' : '')}>
                  {item.online ? '在线' : '离线'}
                </span>
              </Row>
            )
          })}
        </div>
        {children}
      </>
    )
  const d = row.device
  return (
    <>
      <BackStep onBack={back} />
      <div className="device-name">
        <DeviceIcon device={d} primary={primary} />
        <div>
          <h3>
            <bdi>{row.label}</bdi>
            {own && '（本机）'}
          </h3>
          <small>
            {platformName(d)} · {status(row, primary)} · {row.online ? '在线' : '离线'}
          </small>
        </div>
      </div>
      {problem}
      {mode === 'rename' ? (
        <>
          <label>
            设备名称
            <input
              value={name}
              maxLength={40}
              autoFocus
              disabled={busy}
              onChange={(e) => edit(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter' && !e.nativeEvent.isComposing && name.trim()) void save()
              }}
            />
          </label>
          <div className="actions">
            <button className="quiet" onClick={back} disabled={busy}>
              取消
            </button>
            <button
              className="primary"
              onClick={save}
              disabled={busy || !name.trim() || name.trim() === d.name}
            >
              保存
            </button>
          </div>
        </>
      ) : mode === 'remove' ? (
        <>
          <p>
            {own
              ? '移除本机后，需要新的连接码才能重新加入。主设备上的项目和资料会保留。'
              : '移除后，这台设备将无法再访问这里的项目和模型。已下载的文件会保留。'}
          </p>
          <div className="actions">
            <button className="quiet" onClick={back} disabled={busy}>
              取消
            </button>
            <button className="subtle danger" onClick={remove} disabled={busy}>
              确认移除
            </button>
          </div>
        </>
      ) : (
        <>
          <p className="hint">
            版本 {d.version}
            {row.since ? ' · ' + new Date(row.since).toLocaleDateString('zh-CN') + ' 加入' : ''}
          </p>
          {(canManage || own) && (
            <button
              className="subtle"
              disabled={busy}
              onClick={() => {
                edit(d.name)
                show('rename')
              }}
            >
              修改名称
            </button>
          )}
          {row.online && (row.roles.browser || row.roles.desktop) && (
            <Row
              icon={<MonitorPlay />}
              tail={<ChevronRight />}
              onClick={() => panel({ view: 'live', device: selected })}
            >
              查看设备现场
            </Row>
          )}
          {own ? (
            <div className="device-options">
              <ExecutionOption
                checked={!!executor?.enabled}
                busy={busy}
                onChange={(enabled) =>
                  void run(async () => {
                    await change({ op: 'executor', enabled, workspace: info.linked?.id || '' })
                    notice(enabled ? '本机已开启执行' : '本机已关闭执行')
                  })
                }
              />
              <Problem text={executor?.problem || ''} />
              {!info.linked &&
                info.platform !== 'android' &&
                executor?.enabled &&
                executor.target?.runtime !== 'Local tools' &&
                (executor.ready || executor.auto_checks) && (
                  <div className="device-role">
                    <label className="device-custom">
                      <input
                        type="checkbox"
                        checked={!!executor.auto_checks}
                        disabled={busy}
                        onChange={(e) => {
                          const enabled = e.currentTarget.checked
                          void run(async () => {
                            await change({ op: 'auto_checks', enabled })
                            notice(enabled ? '已允许自动验证' : '已关闭自动验证')
                          })
                        }}
                      />
                      允许助手自动验证
                    </label>
                    <p className="hint">
                      所有已绑定设备的对话都可以在本机隔离运行 Python 和已准备的
                      Node.js。使用文件副本，不联网，输出会交给本轮模型。每次最长 20 秒。
                    </p>
                  </div>
                )}
              {info.platform !== 'android' &&
                executor?.packages &&
                (executor.packages.ready ||
                  executor.packages.installing ||
                  executor.packages.issue ||
                  (executor.auto_checks && !info.linked)) && (
                  <OptionalRuntime
                    name="常用 Python 依赖"
                    state={executor.packages}
                    hint="从 PyPI 下载约 8 MB 到本机，供隔离区计算、处理表格和文档。下载时不会上传项目内容。"
                    removeLabel="移除本机依赖"
                    busy={busy}
                    change={(enabled) => void run(() => change({ op: 'python_packages', enabled }))}
                  >
                    <p className="hint">{executor.packages.modules.join(' · ')}</p>
                  </OptionalRuntime>
                )}
              {info.platform !== 'android' &&
                executor?.node &&
                (executor.node.ready ||
                  executor.node.installing ||
                  executor.node.issue ||
                  (executor.auto_checks && !info.linked)) && (
                  <OptionalRuntime
                    name="Node.js"
                    state={executor.node}
                    hint={`从 nodejs.org 下载约 ${Math.ceil(executor.node.total / 1e6)} MB，在隔离区验证 JavaScript 和部分 TypeScript，不改动系统安装。`}
                    removeLabel="移除 Node.js"
                    busy={busy}
                    change={(enabled) => void run(() => change({ op: 'node_runtime', enabled }))}
                  >
                    <p className="hint">Node.js {executor.node.version} · 不能联网安装 npm 包</p>
                  </OptionalRuntime>
                )}
              {preview?.enabled && !executor?.enabled && (
                <p className="hint">已开启独立网页预览，本机仍可执行预览。</p>
              )}
              <DeviceTools state={executor} change={change} />
              <PreviewEntry state={preview} />
              {info.platform !== 'android' && (
                <Row
                  icon={<AppWindow />}
                  tail={<ChevronRight />}
                  onClick={() => panel({ view: 'windowsSetup' })}
                >
                  浏览器和虚拟桌面
                </Row>
              )}
            </div>
          ) : (
            <>
              <p className="hint">
                {row.executor
                  ? [
                      row.roles.python && '隔离计算',
                      row.roles.tools && '设备工具',
                      row.roles.preview && '独立网页预览',
                      row.roles.browser && '独立浏览器',
                      row.roles.desktop && '虚拟桌面',
                    ]
                      .filter(Boolean)
                      .join(' · ') || '已开启执行'
                  : '未开启执行'}
                。要更改执行设置，请在那台设备上操作。
              </p>
              {row.roles.tools && row.online && <RemoteTools key={selected} id={selected} />}
            </>
          )}
          {!primary && (own || canManage) && (
            <button className="quiet danger" disabled={busy} onClick={() => show('remove')}>
              {own ? '移除本机' : '移除设备'}
            </button>
          )}
        </>
      )}
    </>
  )
}

export function RemoveLocal({ forget }: { forget: () => Promise<void> }) {
  const [confirm, ask] = useState(false)
  const { run, busy, error } = useAction()
  return confirm ? (
    <>
      <BackStep onBack={() => ask(false)} />
      <p>
        本机将清除连接信息，重新加入需要新的连接码。主设备若未收到通知，还需要在它的设备列表中移除本机。
      </p>
      <Problem text={error} />
      <div className="actions">
        <button className="quiet" disabled={busy} onClick={() => ask(false)}>
          取消
        </button>
        <button className="subtle danger" disabled={busy} onClick={() => run(forget)}>
          确认移除
        </button>
      </div>
    </>
  ) : (
    <button className="quiet danger" onClick={() => ask(true)}>
      移除本机
    </button>
  )
}
