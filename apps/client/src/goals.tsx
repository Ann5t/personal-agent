import { affordable, money, estimated, formatted, ModelUse } from './cost'
import { useEffect, useRef, useState } from 'react'
import { ChevronRight, CirclePause, Clock3, Pause } from 'lucide-react'
import { api, describe } from './api'
import {
  workMessages,
  answering,
  liveRun,
  ongoing,
  type Control,
  type Action,
  type Goal,
  type Step,
} from './goal-state'
import { date, type DeviceRun, type Message } from './schema'
import { Busy, Empty, Header, Icon, Problem, Row, useAction } from './primitives'
import { useSession } from './workspace'
import { RunCard } from './runs'

function useChange(id: string) {
  const { notice, refresh, interrupt, thread } = useSession()
  const { run, busy, error } = useAction()
  const act = (revision: number, change: Action, after?: () => void) =>
    run(async () => {
      const send = () =>
        api<{ running: boolean }>({
          op: 'adjust_goal',
          message: id,
          revision,
          change,
        })
      const messages = workMessages(thread)
      const parent = messages.find((a) => a.id === id)?.details.reply_to
      const result =
        change.action === 'stop' || change.action === 'pause'
          ? await interrupt(
              {
                id,
                label: messages.find((q) => q.id === parent)?.body || '持续工作',
                action: { kind: change.action === 'stop' ? 'end' : 'pause', revision },
              },
              send,
            )
          : await send()
      after?.()
      if (!result) return
      if (change.action === 'guide')
        notice(result.running ? '已按新要求调整' : '已保存要求，继续后生效')
      await refresh()
    })
  return { act, busy, error }
}

export function GoalLine({ message }: { message: Message }) {
  const { panel, pendingStop } = useSession()
  const { act, busy, error } = useChange(message.id)
  const progress = message.details.progress!
  const live = progress.state === 'working' || progress.state === 'waiting'
  const paused = progress.state === 'paused'
  return (
    <>
      <div className="goal-line">
        <button
          className="quiet"
          aria-label="查看进度"
          onClick={() => panel({ view: 'goal', id: message.id })}
        >
          {paused ? (
            <CirclePause />
          ) : progress.state === 'waiting' ? (
            <Clock3 />
          ) : live ? (
            <Busy />
          ) : null}
          <span>{paused ? '已暂停' : progress.label}</span>
          <ChevronRight />
        </button>
        {live && (
          <Icon
            label="暂停这项工作"
            disabled={busy || pendingStop(message.id)}
            onClick={() => act(progress.revision, { action: 'pause' })}
          >
            <Pause />
          </Icon>
        )}
      </div>
      {paused && <div className="pause-reason">{progress.label}</div>}
      <Problem text={error} />
    </>
  )
}

// Prefer matches from the clause naming what to pause. Ranking never
// authorizes an action and all other current work stays visible.
function mentions(text: string, title: string) {
  const clause =
    text.split(/[，。;；,]/).find((x) => /(暂停|先不|别|先停|停止|跳过|取消)/.test(x)) || text
  const key = clause
    .replace(/(暂停|先不|先别|先停|停止|跳过|取消|一下|请把|先|继续)/g, '')
    .trim()
    .toLowerCase()
  const content = title.toLowerCase()
  if (key.length < 2) return 0
  if (content.includes(key)) return 2
  for (let i = 0; i + 1 < key.length; i++) if (content.includes(key.slice(i, i + 2))) return 1
  return 0
}

export function Ongoing({
  purpose,
  previous,
  control,
  instead,
}: {
  purpose?: 'status' | 'pause' | 'guide' | 'resume'
  control?: Control
  instead?: () => void
  previous: boolean
}) {
  const { thread, panel, go, offline, notice, consume, refresh, interrupt, pendingStop } =
    useSession()
  const { busy, run, error } = useAction()
  const pause = purpose === 'pause'
  const guide = purpose === 'guide'
  const resume = purpose === 'resume'
  const messages = workMessages(thread)
  const source = (m: Message) => messages.find((q) => q.id === m.details.reply_to)
  const title = (m: Message) =>
    source(m)?.body?.trim().slice(0, 80) || source(m)?.details.files[0]?.title || '处理随附资料'
  const score = (name: string) => (control ? mentions(control.text, name) : 0)
  const goals = ongoing(thread).filter((g) => !resume || g.details.progress?.state === 'paused')
  const replies = resume ? [] : answering(thread)
  const items = resume || guide ? [] : (thread?.runs || []).filter((it) => liveRun(it.stage))
  const clear = () => {
    if (control) consume(control)
  }
  const stopAnswer = (m: Message) =>
    run(async () => {
      const done = await interrupt({ id: m.id, action: { kind: 'answer' }, label: title(m) }, () =>
        api<boolean>({ op: 'stop', id: m.id, ordinary: true }),
      )
      clear()
      if (done === undefined) return
      notice(done ? '已停止这条回答，其他工作继续。' : '收到请求前已结束，内容已保留。')
      await refresh()
    })
  const stopRun = (item: DeviceRun) =>
    run(async () => {
      const {
        ticket: { id, proposal },
        stage,
        fingerprint,
      } = item
      const kind = stage === 'waiting' ? 'skip' : 'stop'
      const result = await interrupt(
        { id, label: proposal.target.name + ' · ' + proposal.title, action: { kind, fingerprint } },
        () => api<DeviceRun>({ op: 'decide', id, fingerprint, decision: kind }),
      )
      clear()
      if (!result) return
      notice(
        result.stage === 'rejected'
          ? '已跳过这次运行，其他工作继续。'
          : result.stage === 'stopping'
            ? '停止请求已发出，等待设备确认。'
            : result.stage === 'stopped'
              ? '已停止，其他工作继续。'
              : result.stage === 'completed'
                ? '收到请求前已完成，结果已保留。'
                : '状态已变化，请查看最新进度。',
      )
      await refresh()
    })
  const rows = [
    ...items.map((item) => {
      const {
        ticket: { proposal, id },
      } = item
      const name = proposal.target.name + ' ' + proposal.title
      return {
        score: score(name),
        row: (
          <div className="work-action" key={id}>
            <RunCard item={item} list />
            {pause && item.stage !== 'stopping' && (
              <button
                className="quiet"
                disabled={busy || pendingStop(id)}
                onClick={() => stopRun(item)}
              >
                {pendingStop(id)
                  ? '待确认'
                  : item.stage === 'waiting'
                    ? /测/.test(name)
                      ? '跳过复测'
                      : '跳过运行'
                    : '请求停止'}
              </button>
            )}
          </div>
        ),
      }
    }),
    ...goals.map((g) => {
      const p = g.details.progress!
      const name = title(g)
      return {
        score: score(name),
        row: (
          <Row
            key={g.id}
            className="work-row"
            tail={<ChevronRight />}
            onClick={() =>
              panel({
                view: 'goal',
                id: g.id,
                revision: p.revision,
                guide: guide ? control : undefined,
                resume,
                pause: pause ? control : undefined,
              })
            }
          >
            {name}
            <small>
              {p.state === 'paused' ? '已暂停' : p.label} · {date(p.changed)}
            </small>
          </Row>
        ),
      }
    }),
    ...replies.map((m) => {
      const q = source(m)
      const name = title(m)
      const latest = m.details.activity?.at(-1)
      return {
        score: score(name),
        row: (
          <div className="work-action" key={m.id}>
            <Row
              className="work-row"
              tail={<ChevronRight />}
              onClick={() => {
                if (guide && q) panel({ view: 'revise', source: q, answer: m, redirect: control })
                else go(m.space, m.id)
              }}
            >
              {name}
              <small>
                {m.phase === 'pending' ? '等待回答' : latest?.label || '正在回答'} ·{' '}
                {date(latest?.at || m.created)}
              </small>
            </Row>
            {pause && (
              <button
                className="quiet"
                disabled={busy || pendingStop(m.id)}
                onClick={() => stopAnswer(m)}
              >
                {pendingStop(m.id) ? '待确认' : '停止回答'}
              </button>
            )}
          </div>
        ),
      }
    }),
  ].sort((a, b) => b.score - a.score)
  return (
    <>
      <Header
        title={
          pause ? '要暂停哪一项？' : guide ? '要调整哪一项？' : resume ? '继续哪一项？' : '当前进度'
        }
        previous={previous}
      />
      <div className="panel-scroll work-screen">
        {(pause || guide) && (
          <p className="hint">
            {pause ? '只处理你选中的一项，其他工作继续。' : '选择要修改的工作，再核对新要求。'}
          </p>
        )}
        {offline && <p className="hint">这里是上次同步的进度。暂停或停止需要等重连确认。</p>}
        {rows.map((r) => r.row)}
        {!rows.length && <Empty title="目前没有进行中的工作" />}
        <Problem text={error} />
        {instead && (
          <button className="quiet" onClick={instead}>
            作为新问题发送
          </button>
        )}
      </div>
    </>
  )
}

function Activity({ step }: { step: Step }) {
  const label = { active: '进行中', returned: '已收到', failed: '未完成', interrupted: '已中断' }[
    step.state
  ]
  const detail = step.result
  return (
    <li>
      <div>{step.title}</div>
      <small>
        {step.model && step.model + ' · '}
        {label}
        {step.calls > 1 ? ' · 调用 ' + step.calls + ' 次' : ''} · {date(step.ended || step.started)}
      </small>
      {detail &&
        (detail.length > 86 ? (
          <details>
            <summary>查看这一步的结果</summary>
            <p dir="auto">{detail}</p>
          </details>
        ) : (
          <p dir="auto">{detail}</p>
        ))}
    </li>
  )
}
export function GoalView({
  id,
  previous,
  guide,
  pause,
  resume,
  revision,
}: {
  id: string
  previous: boolean
  guide?: Control
  pause?: Control
  resume?: boolean
  revision?: number
}) {
  const { info, thread, offline, space, pendingStop, consume } = useSession()
  const [received, set] = useState<Goal>()
  const [problem, report] = useState('')
  const [mode, show] = useState<'guide' | 'stop' | 'resume' | null>(
    guide ? 'guide' : resume ? 'resume' : null,
  )
  const [editing, lock] = useState(revision ?? 0)
  const [text, type] = useState(guide?.text || '')
  const [extra, add] = useState(0)
  const [topup, credit] = useState('')
  const box = useRef<HTMLTextAreaElement>(null)
  const { act, busy, error } = useChange(id)
  const msg = workMessages(thread).find((m) => m.id === id)
  const version = msg?.details.progress?.changed
  const newest = msg?.details.progress?.revision
  const goal =
    received ||
    (offline && msg?.details.progress
      ? {
          progress: msg.details.progress,
          title:
            workMessages(thread).find((m) => m.id === msg.details.reply_to)?.body || '持续工作',
          guidance: [],
          steps: [],
        }
      : undefined)
  useEffect(() => {
    if (offline) return
    const request = new AbortController()
    api<Goal>({ op: 'goal', message: id }, request.signal)
      .then((value) => {
        if (!request.signal.aborted) {
          set(value)
          report('')
        }
      })
      .catch((e) => {
        if (!request.signal.aborted) report(describe(e))
      })
    return () => request.abort()
  }, [id, version, newest, info.linked?.id, offline])
  useEffect(() => {
    if (!goal || mode !== 'guide') return
    const el = box.current
    el?.focus()
    const fit = () => el?.closest('form')?.scrollIntoView({ block: 'nearest' })
    fit()
    window.addEventListener('resize', fit)
    return () => window.removeEventListener('resize', fit)
  }, [mode, !!goal])
  const header = <Header title="进度" previous={previous} />
  if (!goal)
    return (
      <>
        {header}
        <div className="panel-scroll">{problem ? <Problem text={problem} /> : <Busy />}</div>
      </>
    )
  const p = goal.progress
  const delegated = p.worker
  const delegatedSource = info.services.find((s) => s.id === delegated?.service)
  const workerLabel =
    delegated &&
    [
      delegatedSource?.models.find((m) => m.id === delegated.model)?.name || delegated.model,
      delegatedSource?.name,
    ]
      .filter(Boolean)
      .join(' · ')
  const closed = p.state === 'done' || p.state === 'stopped'
  const live = p.state === 'working' || p.state === 'waiting'
  const pending = thread?.runs?.filter((r) => r.ticket.message === id) || []
  const results = goal.steps.filter((s) => s.role === 'contributor')
  const history = goal.steps.filter((s) => s.role === 'coordinator')
  const stale = mode !== null && editing !== p.revision
  const disabled = busy || offline || !!problem || pendingStop(id)
  const blockStop = busy || (!offline && !!problem) || pendingStop(id) || closed
  const recent = history.at(-1)
  const begin = (action: typeof mode) => {
    lock(p.revision)
    show(action)
    credit('')
    add(p.used >= p.limits.calls ? (p.limits.calls > 197 ? 1 : 3) : 0)
  }
  const submit = (action: Action) =>
    void act(mode ? editing : p.revision, action, () => {
      if (guide && action.action === 'guide') consume(guide)
      if (pause && (action.action === 'stop' || action.action === 'pause')) consume(pause)
      show(null)
      type('')
    })
  const cancel = (
    <button className="quiet" type="button" disabled={busy} onClick={() => show(null)}>
      取消
    </button>
  )
  const budget = p.limits.budget
  const addition = topup ? money(topup) : 0
  const left = affordable(p, extra, addition)
  const times = [0, ...(p.limits.calls > 197 ? [1] : []), 3, 6, 10, 20, 40].filter(
    (x) => x + p.limits.calls <= 200 && p.limits.calls + x > p.used,
  )
  return (
    <>
      {header}
      <div className="panel-scroll goal-view">
        <h3>{goal.title}</h3>
        {offline && <p className="hint">正在离线查看上次同步的进度。</p>}
        <div className="goal-summary">{p.state === 'paused' ? '已暂停' : p.label}</div>
        {p.state === 'paused' && <p>{p.label}</p>}
        <div className="hint">
          {msg?.details.service_name} · 模型调用 {p.used}/{p.limits.calls} 次
          {p.sources > 0 ? ' · 独立搜索 ' + p.sources + ' 次' : ''}
          {live && <> · {date(p.deadline)} 前结束本轮</>}
        </div>
        {budget && (
          <p className="hint">
            按预估已预留 {formatted(estimated(p), budget)} / {formatted(budget.total, budget)}
            ，实际费用请核对服务商账单。
          </p>
        )}
        <p className="hint">
          {p.engine
            ? {
                requesting:
                  live && !offline
                    ? '已请求原生持续推理，等待服务确认'
                    : '本轮未收到原生持续推理的确认',
                confirmed: '原生持续推理 · 已收到服务端时限',
                unconfirmed: '服务未确认原生持续推理，步骤由应用管理',
                fallback: '服务不支持原生持续推理，后续按额度分步推进',
              }[p.engine]
            : '分步推进'}
        </p>
        <ModelUse message={msg} />
        {workerLabel && goal.steps.some((s) => s.role === 'contributor') && (
          <p className="hint">分工模型 · {workerLabel}</p>
        )}
        {goal.guidance.length > 0 && (
          <div className="updates">
            {goal.guidance.map((n) => (
              <p key={n.revision}>
                <small>补充要求 · {date(n.at)}</small>
                {n.text}
              </p>
            ))}
          </div>
        )}
        {pending.map((item) => (
          <RunCard item={item} list key={item.ticket.id} />
        ))}
        {pendingStop(id) && (
          <p className="hint" role="status">
            已保存在本机，等待主设备确认。
          </p>
        )}
        <Problem text={problem || error} />
        {stale ? (
          <div className="update-form">
            <p>进度已变化，已保留输入。请先核对新状态。</p>
            <button className="subtle" onClick={() => show(null)}>
              查看最新进度
            </button>
          </div>
        ) : mode === 'guide' ? (
          <form
            className="update-form"
            onSubmit={(e) => {
              e.preventDefault()
              if (text.trim()) submit({ action: 'guide', text })
            }}
          >
            <label>
              补充要求
              <textarea
                aria-label="补充要求"
                ref={box}
                value={text}
                rows={3}
                maxLength={1800}
                readOnly={busy}
                onChange={(e) => type(e.target.value)}
                placeholder="这件事接下来要怎样做？"
              />
            </label>
            <p className="hint">
              {live
                ? '这项工作将按新要求调整。旧的设备请求会被撤回或请求停止。'
                : '保存后仍暂停。点继续才会发送新要求。'}
              其他工作不变。
            </p>
            <div className="actions">
              {cancel}
              <button type="submit" className="primary" disabled={disabled || !text.trim()}>
                {live ? '应用要求' : '保存要求'}
              </button>
            </div>
          </form>
        ) : mode === 'stop' ? (
          <div className="update-form">
            <p>结束这项工作？已有结果会保留，不能再从这里继续。</p>
            <div className="actions">
              {cancel}
              <button
                className="primary"
                disabled={blockStop}
                onClick={() => submit({ action: 'stop' })}
              >
                确认结束
              </button>
            </div>
          </div>
        ) : mode === 'resume' ? (
          <div className="update-form">
            {times.length ? (
              <>
                <label>
                  增加模型调用
                  <select value={extra} onChange={(e) => add(Number(e.target.value))}>
                    {times.map((n) => (
                      <option key={n} value={n}>
                        {n ? n + ' 次' : '不增加'}
                      </option>
                    ))}
                  </select>
                </label>
                {budget && (
                  <label>
                    追加预算（{budget.currency === 'CNY' ? '元' : '美元'}）
                    <input
                      placeholder="0"
                      inputMode="decimal"
                      value={topup}
                      onChange={(e) => credit(e.target.value)}
                    />
                  </label>
                )}
                <p className="hint">
                  {left > 0
                    ? '用原模型和原资料继续，还可调用 ' +
                      left +
                      ' 次，限时 ' +
                      p.limits.minutes +
                      ' 分钟。实际费用未知。'
                    : '请检查追加预算，至少需要预留一次调用。'}
                </p>
              </>
            ) : (
              <p>暂时不能增加更多调用，请在对话中另行提问。</p>
            )}
            <div className="actions">
              {cancel}
              {times.length > 0 && (
                <button
                  disabled={disabled || left < 1}
                  className="primary"
                  onClick={() => submit({ action: 'resume', extra, add_budget: addition })}
                >
                  确认继续
                </button>
              )}
            </div>
          </div>
        ) : (
          !closed &&
          !space?.archived && (
            <div className="goal-controls">
              <button
                className="quiet finish-goal"
                aria-label="结束这项工作"
                disabled={blockStop}
                onClick={() => begin('stop')}
              >
                结束
              </button>
              {live && (
                <button
                  className="quiet"
                  disabled={blockStop}
                  onClick={() => submit({ action: 'pause' })}
                >
                  暂停
                </button>
              )}
              <button
                disabled={disabled}
                className={live ? 'subtle' : 'quiet'}
                onClick={() => begin('guide')}
              >
                补充要求
              </button>
              {!live && (
                <button className="primary" disabled={disabled} onClick={() => begin('resume')}>
                  继续
                </button>
              )}
            </div>
          )
        )}
        {p.state === 'paused' && recent?.state === 'failed' && recent.result !== p.label && (
          <p className="hint">{recent.result}</p>
        )}
        {results.length > 0 && (
          <ul>
            {results.map((s, i) => (
              <Activity key={i} step={s} />
            ))}
          </ul>
        )}
        {history.length > 0 && (
          <details className="goal-history">
            <summary>调用记录</summary>
            <p className="hint">
              协调和分工都计入次数。在途及中断的请求可能产生费用，实际金额请核对服务商账单。
            </p>
            <ul>
              {history.map((s, i) => (
                <Activity key={i} step={s} />
              ))}
            </ul>
          </details>
        )}
      </div>
    </>
  )
}
