import { useEffect, useState } from 'react'
import { api, deviceApi } from './api'
import { Problem, useAction, BackStep } from './primitives'
import type { DeviceTool, RunTarget } from './schema'
import type { ExecutorStatus } from './device-role'
import { useSession } from './workspace'

export function DeviceTools({
  state,
  change,
}: {
  state?: ExecutorStatus
  change: (body: { op: string; [key: string]: unknown }) => Promise<void>
}) {
  const { info, notice } = useSession()
  const [creating, create] = useState(false)
  const [confirm, remove] = useState('')
  const [title, name] = useState('')
  const [path, locate] = useState('')
  const [impact, describe] = useState('')
  const [seconds, limit] = useState('60')
  const [input, requireFile] = useState(false)
  const [mcp, connect] = useState(false)
  type Action = { mcp: NonNullable<DeviceTool['mcp']>; description: string }
  const [choices, offer] = useState<Action[]>([])
  const [index, choose] = useState(-1)
  const selected = mcp ? choices[index] : undefined
  const { error, busy, run, setError } = useAction()
  const workspace = info.linked?.id || ''
  const tools = state?.tools || []
  if (info.platform === 'android') return null
  const reset = (begin: boolean, connector = false) => {
    create(begin)
    connect(connector)
    offer([])
    choose(-1)
    remove('')
    setError('')
    name('')
    locate('')
    describe('')
    limit('60')
    requireFile(false)
  }
  const list = () =>
    run(async () => {
      const result = await deviceApi<Action[]>({ op: 'inspect_mcp', workspace, path: path.trim() })
      choose(-1)
      offer(result)
    })

  const add = () =>
    run(async () => {
      await change({
        op: 'register_program',
        workspace,
        spec: {
          title,
          path: path.trim(),
          impact,
          seconds: Number(seconds),
          input,
          mcp: selected?.mcp,
        },
      })
      reset(false)
      notice(state?.enabled ? '已登记，运行前会请你确认' : '已登记，开启执行端后可使用')
    })
  const forget = (key: string) =>
    run(async () => {
      await change({ op: 'remove_program', workspace, key })
      remove('')
      notice('已移除工具，原程序或服务不受影响')
    })

  return (
    <details
      className="device-role"
      onToggle={(e) => {
        if (!e.currentTarget.open && !busy) reset(false)
      }}
    >
      <summary>本机工具{tools.length > 0 ? ' · ' + tools.length : ''}</summary>
      <div className="stack">
        <p className="hint">
          只登记你信任的程序或服务。它们可以操作真实设备。对话中每次调用都要你确认。
        </p>
        {tools.map((t) => (
          <div key={t.key}>
            <strong>{t.title}</strong>
            {t.mcp && (
              <p className="hint">
                MCP · {t.mcp.name} · {t.mcp.origin === 'stdio' ? '本机程序' : t.mcp.origin}
              </p>
            )}
            <p className="hint">
              {t.impact} · 最长 {t.seconds} 秒{t.input && ' · 需要文件'}
            </p>
            {confirm === t.key ? (
              <>
                <p>移除后将尝试停止正在运行的程序，已发生的操作无法撤销。</p>
                <div className="actions">
                  <button className="quiet" disabled={busy} onClick={() => remove('')}>
                    取消
                  </button>
                  <button className="subtle danger" disabled={busy} onClick={() => forget(t.key)}>
                    确认移除工具
                  </button>
                </div>
              </>
            ) : (
              <button
                className="quiet danger"
                disabled={busy}
                onClick={() => {
                  remove(t.key)
                  create(false)
                  setError('')
                }}
              >
                移除工具
              </button>
            )}
          </div>
        ))}
        {!creating ? (
          <>
            <button className="subtle" onClick={() => reset(true)}>
              登记本机工具
            </button>
            <button className="quiet" onClick={() => reset(true, true)}>
              接入 MCP
            </button>
          </>
        ) : (
          <>
            <BackStep
              onBack={() => {
                if (!busy) reset(false)
              }}
            />
            {mcp && (
              <>
                <label>
                  MCP 地址或程序路径
                  <input
                    value={path}
                    disabled={busy}
                    onChange={(e) => {
                      locate(e.currentTarget.value)
                      choose(-1)
                      offer([])
                      describe('')
                      name('')
                    }}
                    autoComplete="off"
                    spellCheck={false}
                    placeholder="https://… 或本机完整路径"
                  />
                </label>
                <p className="hint">
                  读取列表会连接服务，或以你的账号运行本机程序。支持 HTTPS、本机回环 HTTP 和独立
                  stdio 程序。请勿填入密码或密钥。
                </p>
                <button
                  type="button"
                  className="subtle"
                  onClick={list}
                  disabled={busy || !path.trim()}
                >
                  读取工具列表
                </button>
                {choices.length > 0 && (
                  <label>
                    选择工具
                    <select
                      value={index}
                      disabled={busy}
                      onChange={(e) => {
                        const n = Number(e.currentTarget.value)
                        choose(n)
                        name(choices[n]?.mcp.name.slice(0, 60) || '')
                        describe('')
                      }}
                    >
                      <option value={-1}>请选择</option>
                      {choices.map((i, n) => (
                        <option key={i.mcp.name} value={n}>
                          {i.mcp.name}
                        </option>
                      ))}
                    </select>
                  </label>
                )}
                {selected && (
                  <>
                    <p>{selected.description}</p>
                    <details>
                      <summary>查看参数说明</summary>
                      <pre className="mcp-args">{JSON.stringify(selected.mcp.schema, null, 2)}</pre>
                    </details>
                  </>
                )}
              </>
            )}
            {(!mcp || selected) && (
              <>
                <label>
                  工具名称
                  <input
                    value={title}
                    onChange={(e) => name(e.target.value)}
                    maxLength={60}
                    placeholder="例如 采集光谱"
                  />
                </label>
                {!mcp && (
                  <label>
                    程序完整路径
                    <input
                      value={path}
                      onChange={(e) => locate(e.target.value)}
                      placeholder={
                        info.platform === 'windows'
                          ? 'D:\\Tools\\measure.exe'
                          : '/opt/tools/measure.py'
                      }
                      spellCheck={false}
                    />
                  </label>
                )}
                <label>
                  实际影响
                  <input
                    value={impact}
                    onChange={(e) => describe(e.target.value)}
                    maxLength={240}
                    placeholder="例如 启动仪器测量并保存读数"
                  />
                </label>
                <label>
                  最长运行秒数
                  <input
                    type="number"
                    value={seconds}
                    min="1"
                    max="86400"
                    onChange={(e) => limit(e.target.value)}
                  />
                </label>
                {mcp ? (
                  <p className="hint">
                    工具名和参数说明将发给模型。服务主机名和实际影响仅供已连接设备核对。调用前请检查具体参数和接收方。
                  </p>
                ) : (
                  <>
                    <label className="device-custom">
                      <input
                        type="checkbox"
                        checked={input}
                        onChange={(e) => requireFile(e.target.checked)}
                      />
                      每次选一份文件给程序读取
                    </label>
                    <p className="hint">
                      支持本机可执行程序和 Python 3 脚本。程序从临时目录无参数启动
                      {input && '，选定内容保存为 input.bin'}
                      ，输出回到对话。工具名称会提供给模型，路径仅留在本机。
                    </p>
                  </>
                )}
              </>
            )}
            <div className="actions">
              <button className="quiet" disabled={busy} onClick={() => reset(false)}>
                取消
              </button>
              {(!mcp || selected) && (
                <button
                  className="primary"
                  disabled={
                    busy ||
                    !title.trim() ||
                    !path.trim() ||
                    !impact.trim() ||
                    !Number.isInteger(Number(seconds)) ||
                    Number(seconds) < 1 ||
                    Number(seconds) > 86400
                  }
                  onClick={add}
                >
                  确认登记
                </button>
              )}
            </div>
          </>
        )}
        <Problem text={error} />
      </div>
    </details>
  )
}

export function RemoteTools({ id }: { id: string }) {
  const [tools, set] = useState<DeviceTool[]>([])
  useEffect(() => {
    const c = new AbortController()
    api<RunTarget[]>({ op: 'targets' }, c.signal)
      .then((items) => {
        if (!c.signal.aborted) set(items.find((t) => t.id === id)?.tools || [])
      })
      .catch(() => {})
    return () => c.abort()
  }, [id])
  return tools.length ? (
    <p className="hint">可请求运行 {tools.map((t) => t.title).join('、')}</p>
  ) : null
}
