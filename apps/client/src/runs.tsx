import { useEffect, useState } from 'react'
import { ongoing } from './goal-state'
import {
  Check,
  ChevronRight,
  CircleAlert,
  CircleCheck,
  Clock3,
  MonitorPlay,
  Play,
  Square,
  Terminal,
} from 'lucide-react'
import { api, deviceApi, describe } from './api'
import { Busy, Header, Icon, Problem, Row, useAction } from './primitives'
import { useSession } from './workspace'
import { useExecutionInput, useResult, Output, SaveResult } from './run-data'
import { date, newRequest, type DeviceRun, type RunStage, type RunTarget } from './schema'
import './runs.css'

const stages: Record<RunStage, string> = {
  waiting: '等你确认',
  approved: '已同意，等待设备接收',
  received: '设备已接收',
  granted: '正在启动',
  running: '运行中',
  stopping: '停止请求已发出',
  stopped: '已停止',
  completed: '已完成',
  rejected: '已跳过',
  expired: '已过期',
  failed: '运行失败',
  uncertain: '无法确认结果',
}
const canStop = (s: RunStage) => ['approved', 'received', 'granted', 'running'].includes(s)
const active = (s: RunStage) => canStop(s) || s === 'stopping' || s === 'waiting'
const system = (t: RunTarget) =>
  (t.platform === 'windows' ? 'Windows' : 'Linux') +
  ' ' +
  (t.architecture === 'aarch64' ? 'ARM64' : 'x64')
export type ExecutorStatus = {
  enabled: boolean
  ready: boolean
  problem?: string
  target?: RunTarget
}

function Runtime({ target }: { target: RunTarget }) {
  return (
    <div>
      <h3>{target.name}</h3>
      <p className="hint">
        {system(target)} · {target.runtime}
      </p>
    </div>
  )
}

export function ExecutorEntry({ state }: { state?: ExecutorStatus }) {
  const { panel, info } = useSession()
  if (info.platform === 'android' && !info.linked) return null
  return (
    <Row
      className="executor-row"
      icon={<MonitorPlay />}
      tail={<ChevronRight />}
      onClick={() => panel({ view: 'executor' })}
    >
      {info.platform === 'android' ? '可执行的电脑' : '在本机运行 Python'}
      {state?.enabled && (
        <small>{state.ready ? '已开启' : state.problem ? '需要检查' : '检查中'}</small>
      )}
    </Row>
  )
}

function Targets({ pick, chosen }: { pick?: (t: RunTarget) => void; chosen?: RunTarget }) {
  const [devices, set] = useState<RunTarget[]>()
  const [issue, report] = useState('')
  useEffect(() => {
    let live = true
    const load = async () => {
      try {
        const list = await api<RunTarget[]>({ op: 'targets' })
        if (live) {
          set(list)
          report('')
        }
      } catch (e) {
        if (live) report(describe(e))
      }
    }
    void load()
    const timer = window.setInterval(load, 5000)
    return () => {
      live = false
      clearInterval(timer)
    }
  }, [])
  if (issue) return <Problem text={issue} />
  if (!devices) return <Busy />
  if (!devices.length)
    return <p>没有可用的电脑。在要运行代码的电脑上打开“设置 → 我的设备 → 在本机运行 Python”。</p>
  return (
    <div className="stack">
      {devices.map((t) =>
        pick ? (
          <Row
            key={t.id}
            icon={<Terminal />}
            aria-pressed={chosen?.id === t.id}
            onClick={() => pick(t)}
            tail={chosen?.id === t.id ? <Check /> : undefined}
          >
            {t.name}
            <small>
              {system(t)} · {t.runtime}
            </small>
          </Row>
        ) : (
          <Runtime key={t.id} target={t} />
        ),
      )}
    </div>
  )
}

export function Executor() {
  const { info } = useSession()
  const [state, set] = useState<ExecutorStatus>()
  const { run, busy, error } = useAction()
  const mobile = info.platform === 'android'
  const enabled = state?.enabled && !state?.problem
  useEffect(() => {
    if (!mobile)
      void run(async () => {
        set((await deviceApi<{ executor: ExecutorStatus }>({ op: 'status' })).executor)
      })
  }, [])
  const toggle = (next: boolean) =>
    run(async () => {
      const value = await deviceApi<{ executor: ExecutorStatus }>({
        op: 'executor',
        enabled: next,
        workspace: info.linked?.id || '',
      })
      set(value.executor)
    })
  return (
    <>
      <Header title={mobile ? '可执行的电脑' : '在本机运行 Python'} previous />
      <div className="panel-scroll stack run-view">
        {mobile ? (
          <Targets />
        ) : (
          <>
            {state?.target && <Runtime target={state.target} />}
            {enabled ? (
              <p>已为{info.linked?.name || '本机'}开启。每次运行仍需你核对代码并允许。</p>
            ) : (
              <p>
                让{info.linked?.name || '本机'}
                和它已配对的设备在这台电脑上申请计算。每次都要在其中一台设备上确认。
              </p>
            )}
            <p>
              仅运行 Python 标准库代码。隔离进程不能联网或改动个人文件。最长 20 秒，只回传文字。
            </p>
            <p className="hint">
              模型会收到设备名称、系统和运行环境。追问时可能包含结果节选。只连接你自己的设备。
            </p>
            {info.platform === 'windows' ? (
              <p className="hint">
                检查和执行使用{' '}
                <a
                  href="https://github.com/microsoft/mxc/blob/v1.2.0/docs/telemetry.md"
                  target="_blank"
                  rel="noopener noreferrer"
                >
                  微软 MXC
                </a>
                。在受支持的系统上，微软会收集必要的运行和错误诊断信息。
                <a
                  href="https://privacy.microsoft.com/privacystatement"
                  target="_blank"
                  rel="noopener noreferrer"
                >
                  隐私声明
                </a>
              </p>
            ) : (
              <p className="hint">
                这台电脑需要系统 Python 3 和 bubblewrap，并允许创建用户命名空间。
              </p>
            )}
            <Problem text={error || state?.problem || ''} />
            {error.includes('安装') && (
              <a
                href="https://github.com/Ann5t/personal-agent/releases"
                target="_blank"
                rel="noopener noreferrer"
              >
                查看安装包
              </a>
            )}
          </>
        )}
      </div>
      {!mobile && state && (
        <footer className="panel-foot">
          {state.enabled && state.problem && (
            <button className="quiet" disabled={busy} onClick={() => toggle(false)}>
              关闭
            </button>
          )}
          <button
            className={enabled ? 'subtle' : 'primary'}
            disabled={busy}
            onClick={() => toggle(!enabled)}
          >
            {busy ? <Busy /> : enabled ? '关闭本机执行' : '检查并开启'}
          </button>
        </footer>
      )}
    </>
  )
}

export function ProgressButton() {
  const { thread, panel } = useSession()
  const entries = thread?.runs || []
  const goals = ongoing(thread)
  if (!entries.length && !goals.length) return null
  const pending =
    entries.some((x) => x.stage === 'waiting') ||
    goals.some((g) => g.details.progress?.state === 'paused')
  return (
    <Icon
      className={pending ? 'attention' : ''}
      label={goals.length ? '当前进度' : '设备进度'}
      onClick={() => {
        if (!goals.length)
          panel({ view: 'progress', id: entries.length === 1 ? entries[0].ticket.id : undefined })
        else if (
          goals.length === 1 &&
          !entries.some((e) => e.ticket.message !== goals[0].id && active(e.stage))
        )
          panel({ view: 'goal', id: goals[0].id })
        else panel({ view: 'ongoing' })
      }}
    >
      <MonitorPlay />
      <span>进度</span>
    </Icon>
  )
}

function Status({ stage }: { stage: RunStage }) {
  if (stage === 'waiting') return <Clock3 className="pending" />
  if (stage === 'completed') return <CircleCheck />
  if (stage === 'failed' || stage === 'uncertain') return <CircleAlert className="error" />
  if (active(stage)) return <Busy />
  return <MonitorPlay />
}

export function RunCard({ item, list = false }: { item: DeviceRun; list?: boolean }) {
  const { panel } = useSession()
  const { ticket, stage, output } = item
  const preview = output.split('\n').slice(0, 5).join('\n').slice(0, 440)
  return (
    <div className={'result-entry' + (list ? ' compact' : '')}>
      <Row
        icon={<Status stage={stage} />}
        tail={<ChevronRight />}
        onClick={() => panel({ view: 'progress', id: ticket.id })}
      >
        {stages[stage]}
        <small>
          {ticket.proposal.target.name} · {ticket.proposal.title}
        </small>
      </Row>
      {preview && !list && (
        <button
          className="result-peek"
          aria-label="打开运行结果"
          onClick={() => panel({ view: 'progress', id: ticket.id })}
        >
          <span dir="auto">
            {preview}
            {preview.length < output.length ? '…' : ''}
          </span>
        </button>
      )}
    </div>
  )
}

function confirmText(target: RunTarget, service?: string) {
  return (
    '仅在「' +
    target.name +
    '」的隔离环境中运行一次。最长 20 秒，不联网，不改动个人文件。' +
    (service
      ? '运行状态和输出节选会自动发送给' + service + '，用于继续这项工作。'
      : '文字结果回到本对话，追问时可能发给模型。')
  )
}

function Script({ code }: { code: string }) {
  return (
    <pre className="review-code" dir="ltr" tabIndex={0} aria-label="将要运行的代码">
      {code}
    </pre>
  )
}

export function RunView({ id, previous }: { id?: string; previous: boolean }) {
  const { thread, refresh, notice, close, offline } = useSession()
  const { busy, run, error } = useAction()
  const items = thread?.runs || []
  const selected = items.find((x) => x.ticket.id === id)
  const input = useExecutionInput(
    selected?.stage === 'waiting' ? selected.ticket.proposal.code : '',
    busy,
  )
  const resultInfo = useResult(selected)
  if (!id) {
    const list = [...items]
      .reverse()
      .sort((a, b) => Number(active(b.stage)) - Number(active(a.stage)))
    return (
      <>
        <Header title="设备进度" previous={previous} />
        <div className="panel-scroll stack">
          {list.map((item) => (
            <RunCard item={item} key={item.ticket.id} list />
          ))}
        </div>
      </>
    )
  }
  if (!selected)
    return (
      <>
        <Header title="执行详情" previous={previous} />
        <p className="panel-scroll">请重新打开这条回答。</p>
      </>
    )
  const { ticket, stage, output, note } = selected
  const related = thread?.messages.find((m) => m.id === ticket.message)?.details
  const continuing =
    related?.progress?.state === 'waiting' || related?.progress?.state === 'working'
  const {
    proposal: { target, code, title },
  } = ticket
  const decide = (decision: 'allow' | 'skip' | 'stop') =>
    run(async () => {
      const result = await api<DeviceRun>({
        op: 'decide',
        id,
        fingerprint: selected.fingerprint,
        decision,
        ...(decision === 'allow' ? input.selection : {}),
        ...(continuing && decision === 'allow' ? { recipient: related?.choice.service } : {}),
      })
      await refresh()
      notice(stages[result.stage])
      if (decision !== 'stop') close()
    })
  return (
    <>
      <Header title={stage === 'waiting' ? '运行前确认' : '执行详情'} previous={previous} />
      <div className="panel-scroll stack run-view">
        <div>
          <h3>{title}</h3>
          <p className="hint">
            {target.name} · {system(target)} · {target.runtime}
          </p>
        </div>
        {stage === 'waiting' ? (
          <>
            <p className="hint">
              {confirmText(target, continuing ? related?.service_name : undefined)}
              <br />
              {date(ticket.expires)} 前有效。
            </p>
            {input.selector}
            <Script code={code} />
          </>
        ) : (
          <>
            <div className="run-status" role="status">
              <Status stage={stage} />
              <strong>{stages[stage]}</strong>
            </div>
            {note && <p>{note}</p>}
            {ticket.input && (
              <p className="run-data-source">
                {ticket.input.name} · 第 {ticket.input.version} 版
              </p>
            )}
            {stage === 'stopping' && <p>正在等设备确认。已经完成的结果会保留。</p>}
            {stage === 'completed' && selected.stop_requested && (
              <p>设备已完成计算，停止请求未能中断它。</p>
            )}
            {stage === 'completed' && !output && <p>程序正常退出，没有打印文字。</p>}
            {output && (
              <Output table={resultInfo.view?.table}>
                <div>
                  <div className="section-top">
                    <h4>文字输出</h4>
                    <button
                      className="quiet"
                      onClick={() =>
                        run(async () => {
                          await navigator.clipboard.writeText(output)
                          notice('已复制')
                        })
                      }
                    >
                      复制输出
                    </button>
                  </div>
                  <pre className="review-code" tabIndex={0}>
                    {output}
                  </pre>
                </div>
              </Output>
            )}
            {resultInfo.error && (
              <>
                <Problem text={resultInfo.error} />
                <button className="quiet" onClick={resultInfo.refresh}>
                  重新读取结果
                </button>
              </>
            )}
            <details>
              <summary>查看代码和时间</summary>
              <Script code={code} />
              <p className="hint">
                申请于 {date(selected.created)}
                <br />
                {selected.approved && (
                  <>
                    已允许 {date(selected.approved)}
                    <br />
                  </>
                )}
                {selected.received && (
                  <>
                    设备接收 {date(selected.received)}
                    <br />
                  </>
                )}
                最近回报 {date(selected.updated)}
              </p>
            </details>
          </>
        )}
        {offline && <p className="hint">暂时离线，以上是最后确认的状态。</p>}
      </div>
      {error && (
        <div className="run-alert">
          <Problem text={error} />
        </div>
      )}
      {stage === 'waiting' ? (
        <footer className="panel-foot run-actions">
          <button className="subtle" disabled={busy || offline} onClick={() => decide('skip')}>
            跳过
          </button>
          <button
            className="primary"
            disabled={busy || offline || !input.ready}
            onClick={() => decide('allow')}
          >
            {busy ? <Busy /> : '仅允许这次'}
          </button>
        </footer>
      ) : canStop(stage) ? (
        <footer className="panel-foot">
          <button className="subtle" disabled={busy || offline} onClick={() => decide('stop')}>
            <Square />
            停止本次运行
          </button>
        </footer>
      ) : resultInfo.view ? (
        <SaveResult key={id} item={selected} view={resultInfo.view} load={resultInfo.refresh} />
      ) : null}
    </>
  )
}

export function CodeAction({ message, code }: { message: string; code: string }) {
  const { panel, info } = useSession()
  if (!code.trim() || info.attention === undefined) return null
  return (
    <div className="code-action">
      <span>Python</span>
      <button className="quiet" onClick={() => panel({ view: 'runCode', message, code })}>
        <Play />
        在设备上运行
      </button>
    </div>
  )
}

export function ManualRun({ message, code }: { message: string; code: string }) {
  const { close, refresh, notice, offline } = useSession()
  const [target, select] = useState<RunTarget>()
  const [request, renew] = useState(newRequest)
  const { run, busy, error } = useAction()
  const input = useExecutionInput(code, busy)
  const approve = () =>
    run(async () => {
      if (!target) return
      const pending = await api<DeviceRun>({
        op: 'propose_run',
        message,
        code,
        target: target.id,
        request,
      })
      const offered = pending.ticket.proposal
      if (
        offered.code !== code ||
        (Object.keys(target) as (keyof RunTarget)[]).some(
          (key) => offered.target[key] !== target[key],
        )
      ) {
        await refresh()
        throw new Error('运行环境已变化，请重新打开确认。')
      }
      const result = await api<DeviceRun>({
        op: 'decide',
        id: pending.ticket.id,
        fingerprint: pending.fingerprint,
        decision: 'allow',
        ...input.selection,
      })
      await refresh()
      notice(stages[result.stage])
      close()
    })
  return (
    <>
      <Header title="在设备上运行" />
      <div className="panel-scroll stack run-view">
        <Targets
          chosen={target}
          pick={(t) => {
            if (!busy && target?.id !== t.id) {
              select(t)
              renew(newRequest())
            }
          }}
        />
        {target && <p className="hint">{confirmText(target)}</p>}
        {input.selector}
        <Script code={code} />
      </div>
      {error && (
        <div className="run-alert">
          <Problem text={error} />
        </div>
      )}
      {target && (
        <footer className="panel-foot">
          <button className="primary" disabled={busy || offline || !input.ready} onClick={approve}>
            {busy ? <Busy /> : '仅允许这次'}
          </button>
        </footer>
      )}
    </>
  )
}
