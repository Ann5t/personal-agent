import { useEffect, useState } from 'react'
import { answering, ongoing, workMessages, liveRun } from './goal-state'
import {
  Check,
  ChevronRight,
  CircleAlert,
  CircleCheck,
  Clock3,
  FileDown,
  MonitorPlay,
  Play,
  Square,
  Terminal,
} from 'lucide-react'
import { api, describe } from './api'
import { platformName as system } from './device-role'
import { Busy, Header, Icon, Problem, Row, useAction } from './primitives'
import { useSession } from './workspace'
import { ModelUse } from './cost'
import { Markup } from './markup'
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
const active = liveRun
// Action signatures bind the exact JSON. Keep the original if parsing would
// round a 64-bit value, reorder duplicate keys or change the representation.
function ToolArguments({ raw, schema }: { raw: string; schema: Record<string, unknown> }) {
  let params: Record<string, unknown> | undefined
  try {
    const parsed = JSON.parse(raw)
    if (
      parsed &&
      typeof parsed === 'object' &&
      !Array.isArray(parsed) &&
      JSON.stringify(parsed) === raw
    )
      params = parsed
  } catch {
    /* show the original below */
  }
  const visible = (s: string) =>
    s.replace(
      /[\u061c\u200b-\u200f\u202a-\u202e\u2066-\u2069\ufeff]/g,
      (c) => '\\u' + c.charCodeAt(0).toString(16).padStart(4, '0'),
    )
  if (!params)
    return (
      <pre className="mcp-args" dir="ltr">
        {visible(raw)}
      </pre>
    )
  if (!Object.keys(params).length) return <p className="hint">不附带参数</p>
  const fields = schema.properties as Record<string, { title?: unknown } | undefined> | undefined
  return (
    <dl className="mcp-args">
      {Object.entries(params).map(([k, v]) => {
        const label = fields?.[k]?.title
        return (
          <div key={k}>
            <dt>
              {typeof label === 'string' && label !== k && label.trim() && (
                <bdi>{visible(label)} </bdi>
              )}
              <bdi>
                {visible(k.trim() === k && k && !/[\x00-\x1f]/.test(k) ? k : JSON.stringify(k))}
              </bdi>
            </dt>
            <dd dir="ltr">{visible(JSON.stringify(v, null, 2))}</dd>
          </div>
        )
      })}
    </dl>
  )
}

function Targets({ pick, chosen }: { pick: (t: RunTarget) => void; chosen?: RunTarget }) {
  const [devices, set] = useState<RunTarget[]>()
  const [issue, report] = useState('')
  useEffect(() => {
    let live = true
    const load = async () => {
      try {
        const list = await api<RunTarget[]>({ op: 'targets' })
        if (live) {
          set(list.filter((t) => t.runtime !== 'Local tools'))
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
    return <p>没有可用的执行端。请在目标设备打开“设置 → 我的设备”，点本机，开启“作为执行端”。</p>
  return (
    <div className="stack">
      {devices.map((t) => (
        <Row
          key={t.id}
          icon={<Terminal />}
          aria-pressed={chosen?.id === t.id}
          onClick={() => pick(t)}
          tail={chosen?.id === t.id ? <Check /> : undefined}
        >
          {t.name}
          <small>
            {system(t)} · {t.platform === 'android' ? 'Python 子集' : t.runtime}
          </small>
        </Row>
      ))}
    </div>
  )
}

export function ProgressButton() {
  const { thread, panel } = useSession()
  const entries = thread?.runs || []
  const goals = ongoing(thread)
  const replies = answering(thread)
  if (!entries.length && !goals.length && !replies.length) return null
  const pending =
    entries.some((x) => x.stage === 'waiting') ||
    goals.some((g) => g.details.progress?.state === 'paused')
  return (
    <Icon
      className={pending ? 'attention' : ''}
      label={goals.length || replies.length ? '当前进度' : '设备进度'}
      onClick={() => {
        if (replies.length) panel({ view: 'ongoing' })
        else if (!goals.length)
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

function Generated({ item }: { item: DeviceRun }) {
  const { panel, thread } = useSession()
  return item.files?.map((f) => (
    <Row
      key={f.id}
      disabled={!thread?.files.some((d) => d.id === f.id)}
      onClick={() => panel({ view: 'file', id: f.id, version: f.version })}
      icon={<FileDown />}
      tail={<ChevronRight />}
    >
      {f.title}
      {!thread?.files.some((d) => d.id === f.id) && <small>原件不可用</small>}
    </Row>
  ))
}
function RunReadout({ item, detail = false }: { item: DeviceRun; detail?: boolean }) {
  const r = item.readout
  if (!r) return null
  if (r.phase === 'running' || r.phase === 'pending')
    return (
      <p role="status" className="hint reading-result">
        {active(item.stage) ? '结束后解读文字输出' : '正在解读结果…'}
      </p>
    )
  if (r.phase !== 'complete') return <p className="hint reading-result">{r.body}</p>
  return (
    <section className="reading-result">
      <small>结果解读</small>
      <Markup text={r.body} links={[]} />
      {detail && <ModelUse record={{ usage: r.usage, model_calls: 1 }} />}
    </section>
  )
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
      {!list && <Generated item={item} />}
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
      {!list && <RunReadout item={item} />}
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
      : '结果回到本对话，追问时可能发给模型。')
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
  const { thread, refresh, notice, close, offline, interrupt, pendingStop } = useSession()
  const { busy, run, error } = useAction()
  const [allowed, setAllowed] = useState<string>()
  const items = thread?.runs || []
  const selected = items.find((x) => x.ticket.id === id)
  const proposal = selected?.ticket.proposal
  const tool = proposal?.target.tools?.find((t) => t.key === proposal.tool)
  const valid = !proposal?.tool || !!tool
  const input = useExecutionInput(
    selected?.stage === 'waiting' && !proposal?.tool ? selected.ticket.proposal.code : '',
    busy,
    selected?.ticket.proposal.target.platform,
    selected?.stage === 'waiting' && tool?.input,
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
  const related = workMessages(thread).find((m) => m.id === ticket.message)?.details
  const continuing =
    related?.progress?.state === 'waiting' || related?.progress?.state === 'working'
  const interpreting =
    selected.readout?.phase === 'pending' || selected.readout?.phase === 'running'
  const {
    proposal: { target, code, title },
  } = ticket
  const decide = (decision: 'allow' | 'skip' | 'stop') =>
    run(async () => {
      const send = () =>
        api<DeviceRun>({
          op: 'decide',
          id,
          fingerprint: selected.fingerprint,
          decision,
          ...(decision === 'allow' ? input.selection : {}),
          ...((continuing || allowed === id) && decision === 'allow'
            ? {
                recipient: related?.choice.service,
                access: allowed === id ? (continuing ? 'read_files' : 'explain') : undefined,
              }
            : {}),
        })
      const result =
        decision === 'allow'
          ? await send()
          : await interrupt(
              {
                id,
                label: target.name + ' · ' + title,
                action: { kind: decision, fingerprint: selected.fingerprint },
              },
              send,
            )
      if (!result) return
      await refresh()
      if (decision !== 'allow')
        notice(
          result.readout?.phase === 'stopped' && !active(stage)
            ? '已停止解读'
            : stages[result.stage],
        )
      if (decision !== 'stop') close()
    })
  return (
    <>
      <Header title={stage === 'waiting' ? '运行前确认' : '执行详情'} previous={previous} />
      <div className="panel-scroll stack run-view">
        <div>
          <h3>{title}</h3>
          <p className="hint">
            {target.name} · {system(target)} ·{' '}
            {tool?.mcp
              ? 'MCP'
              : proposal?.tool
                ? '本机工具'
                : target.platform === 'android'
                  ? 'Python 子集'
                  : target.runtime}
          </p>
        </div>
        {!valid && <Problem text="找不到这次请求对应的工具。请跳过并重新发起。" />}
        {tool && (
          <div className="device-role">
            <h4>实际影响</h4>
            <p>{tool.impact}</p>
            {tool.mcp && (
              <>
                <h4>
                  {tool.mcp.name} · {tool.mcp.origin === 'stdio' ? '本机程序' : tool.mcp.origin}
                </h4>
                <ToolArguments raw={code} schema={tool.mcp.schema} />
              </>
            )}
            <p className="hint">
              {tool.mcp && tool.mcp.origin !== 'stdio'
                ? '使用目标服务的权限'
                : '使用这台设备的系统账号权限'}
              ，最长 {tool.seconds} 秒。停止后，已发生的操作无法自动撤销。
            </p>
          </div>
        )}
        {stage === 'waiting' ? (
          <>
            <p className="hint">
              {proposal?.tool
                ? continuing && related?.service_name
                  ? '结果和文件会回到对话，状态和输出节选会自动交给' + related.service_name + '。'
                  : '结果和文件会回到对话，追问时相关内容可能发给模型。'
                : confirmText(target, continuing ? related?.service_name : undefined)}
              <br />
              {date(ticket.expires)} 前有效。
            </p>
            {!proposal?.tool && /\bemit\b/.test(code) && (
              <p className="hint">程序可将新文件传回对话，原件保持不变。</p>
            )}
            {related?.service_name &&
              (continuing ? !!proposal?.tool || /\bemit\b/.test(code) : !!related.reply_to) && (
                <label className="return-access">
                  <input
                    type="checkbox"
                    checked={allowed === id}
                    onChange={(e) => setAllowed(e.target.checked ? id : undefined)}
                  />
                  <span>
                    {continuing
                      ? '允许「' + related.service_name + '」在这项工作中读取回传文件'
                      : '将原问题和本次文字输出交给「' + related.service_name + '」解读一次'}
                  </span>
                </label>
              )}
            {input.selector}
            {!proposal?.tool && <Script code={code} />}
          </>
        ) : (
          <>
            {selected.access === 'read_files' && (
              <p className="hint">已允许{related?.service_name}在这项工作中读取回传文件。</p>
            )}
            <div className="run-status" role="status">
              <Status stage={stage} />
              <strong>{stages[stage]}</strong>
            </div>
            {note && <p>{note}</p>}
            {ticket.input && (
              <p className="run-data-source">
                {ticket.input.name} · 第 {ticket.input.version} 版
                {selected.input_removed && ' · 原件已删除'}
                {ticket.input.window &&
                  ' · 从偏移 ' +
                    ticket.input.window.offset +
                    ' 起的 ' +
                    ticket.input.window.length +
                    ' 字节'}
              </p>
            )}
            {stage === 'stopping' && <p>正在等设备确认。已经完成的结果会保留。</p>}
            {stage === 'completed' && selected.stop_requested && (
              <p>设备已完成计算，停止请求未能中断它。</p>
            )}
            <Generated item={selected} />
            <RunReadout item={selected} detail />
            {stage === 'completed' && !output && !selected.files?.length && (
              <p>程序正常退出，没有打印文字。</p>
            )}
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
              <summary>{proposal?.tool ? '查看授权时间' : '查看代码和时间'}</summary>
              {!proposal?.tool && <Script code={code} />}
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
          <button
            className="subtle"
            disabled={busy || pendingStop(id)}
            onClick={() => decide('skip')}
          >
            {pendingStop(id) ? '跳过待确认' : '跳过'}
          </button>
          <button
            className="primary"
            disabled={busy || offline || pendingStop(id) || !valid || !input.ready}
            onClick={() => decide('allow')}
          >
            {busy ? <Busy /> : '仅允许这次'}
          </button>
        </footer>
      ) : canStop(stage) || interpreting ? (
        <footer className="panel-foot">
          <button
            className="subtle"
            disabled={busy || pendingStop(id)}
            onClick={() => decide('stop')}
          >
            <Square />
            {pendingStop(id) ? '停止待确认' : active(stage) ? '停止本次运行' : '停止解读'}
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
    <button className="quiet" onClick={() => panel({ view: 'runCode', message, code })}>
      <Play />
      在设备上运行
    </button>
  )
}

export function ManualRun({ message, code }: { message: string; code: string }) {
  const { close, refresh, notice, offline } = useSession()
  const [target, select] = useState<RunTarget>()
  const [request, renew] = useState(newRequest)
  const { run, busy, error } = useAction()
  const input = useExecutionInput(code, busy, target?.platform)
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
        offered.tool ||
        offered.code !== code ||
        (Object.keys(target) as (keyof RunTarget)[]).some(
          (key) => key !== 'name' && key !== 'tools' && offered.target[key] !== target[key],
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
        {/\bemit\b/.test(code) && <p className="hint">程序可将新文件传回对话，原件保持不变。</p>}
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
