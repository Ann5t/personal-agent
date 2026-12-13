import { useEffect, useRef, useState } from 'react'
import { Monitor, Plus, Smartphone } from 'lucide-react'
import { api, describe, deviceApi } from './api'
import { BackStep, Busy, Problem, Row, useAction } from './primitives'
import { Invitation } from './invitation'

type Code = { id: string; code: string; expires: number }
type Member = {
  device: { id: string; name: string; platform: string }
  online: boolean
}
type Members = { peers: Member[]; code_id: string | null }

const members = <T,>(action: string, id?: string) => api<T>({ op: 'members', action, id })

// The connection code is only kept in the view that generated it. In particular,
// no device list or history response ever supplies a previous code.
export function NewCode({ remote, close }: { remote: boolean; close: () => void }) {
  const [manager, manage] = useState(false)
  const [issued, set] = useState<Code>()
  const [ended, finish] = useState(false)
  const [problem, report] = useState('')
  const live = useRef(true)
  const { busy, error, run } = useAction()
  const cancel = (id: string) =>
    remote ? members('cancel', id) : deviceApi({ op: 'cancel_code', id })
  const create = () =>
    run(async () => {
      const result = remote
        ? await members<Code>('issue')
        : await deviceApi<Code>({ op: 'issue_code', manager })
      if (!live.current) {
        void cancel(result.id).catch(() => {})
        return
      }
      finish(false)
      report('')
      set(result)
    })
  useEffect(() => {
    live.current = true
    return () => {
      live.current = false
    }
  }, [])
  useEffect(() => {
    if (!issued || ended) return
    let open = true
    let timer: number | undefined
    const check = async () => {
      try {
        if (Date.now() >= issued.expires) {
          if (open) finish(true)
          return
        }
        const id = remote
          ? (await members<Members>('list')).code_id
          : (await deviceApi<{ host?: { code_id?: string } }>({ op: 'status' })).host?.code_id
        if (!open) return
        report('')
        if (id !== issued.id) {
          finish(true)
          return
        }
      } catch (e) {
        if (open) report(describe(e))
      }
      if (open) timer = window.setTimeout(check, 1700)
    }
    timer = window.setTimeout(check, 1200)
    return () => {
      open = false
      clearTimeout(timer)
    }
  }, [issued, remote, ended])
  return (
    <>
      <h3>{manager ? '添加管理设备' : '添加设备'}</h3>
      {issued && !ended ? (
        <>
          <Invitation {...issued} quick />
          <button
            className="quiet"
            disabled={busy}
            onClick={() =>
              run(async () => {
                await cancel(issued.id)
                close()
              })
            }
          >
            作废连接码
          </button>
        </>
      ) : (
        <>
          <p>
            {ended
              ? '连接码已使用或已失效，返回可查看已加入的设备。'
              : '持码设备可以直接加入，查看和修改项目、使用模型并确认操作。请只交给自己的设备。'}
          </p>
          {!remote && (
            <>
              <label className="check">
                <input
                  type="checkbox"
                  checked={manager}
                  disabled={busy}
                  onChange={(e) => manage(e.target.checked)}
                />
                允许这台设备管理主服务
              </label>
              {manager && (
                <p className="hint">可更改模型和搜索、导出加密备份、添加或移除普通设备。</p>
              )}
            </>
          )}
          {!ended && <p className="hint">5 分钟内可用一次，生成后原来的码和邀请失效。</p>}
          <button className={ended ? 'quiet' : 'primary'} disabled={busy} onClick={create}>
            {busy ? <Busy /> : ended ? '重新生成' : '生成连接码'}
          </button>
          <button className={ended ? 'primary' : 'quiet'} disabled={busy} onClick={close}>
            {ended ? '查看已连接设备' : '取消'}
          </button>
        </>
      )}
      <Problem text={error || problem} />
    </>
  )
}

export function ManagedDevices({ add }: { add: () => void }) {
  const [list, set] = useState<Member[]>([])
  const [selected, select] = useState<Member>()
  const { busy, error, run } = useAction()
  useEffect(() => {
    let open = true
    const controller = new AbortController()
    void run(async () => {
      const result = await api<Members>({ op: 'members', action: 'list' }, controller.signal)
      if (open) set(result.peers)
    })
    return () => {
      open = false
      controller.abort()
    }
  }, [])
  return (
    <section className="stack">
      {selected ? (
        <>
          <BackStep onBack={() => select(undefined)} />
          <p>移除“{selected.device.name}”后，它将不能访问这里的项目和模型。已下载的文件会保留。</p>
          <div className="actions">
            <button className="quiet" disabled={busy} onClick={() => select(undefined)}>
              取消
            </button>
            <button
              className="subtle danger"
              disabled={busy}
              onClick={() =>
                run(async () => {
                  await members('remove', selected.device.id)
                  set(list.filter((m) => m.device.id !== selected.device.id))
                  select(undefined)
                })
              }
            >
              确认移除
            </button>
          </div>
        </>
      ) : (
        <>
          <button className="subtle" disabled={busy} onClick={add}>
            <Plus />
            添加设备
          </button>
          {list.map((m) => (
            <Row
              key={m.device.id}
              icon={m.device.platform === 'android' ? <Smartphone /> : <Monitor />}
              tail={<small>移除</small>}
              onClick={() => select(m)}
            >
              {m.device.name}
              <small>{m.online ? '在线' : '离线'}</small>
            </Row>
          ))}
        </>
      )}
      <Problem text={error} />
    </section>
  )
}
