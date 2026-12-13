import { useEffect, useRef, useState } from 'react'
import { ChevronRight, CirclePause, Clock3, Pause } from 'lucide-react'
import { api, describe } from './api'
import { ongoing, type Action, type Goal, type Step } from './goal-state'
import { date, type Message } from './schema'
import { Busy, Empty, Header, Icon, Problem, Row, useAction } from './primitives'
import { useSession } from './workspace'
import { RunCard } from './runs'

function useChange(id: string) {
  const { notice, refresh } = useSession()
  const { run, busy, error } = useAction()
  const act = (revision: number, change: Action, after?: () => void) =>
    run(async () => {
      const result = await api<{ running: boolean }>({
        op: 'adjust_goal',
        message: id,
        revision,
        change,
      })
      after?.()
      if (change.action === 'guide')
        notice(result.running ? '已按新要求调整' : '已保存要求，继续后生效')
      await refresh()
    })
  return { act, busy, error }
}

export function GoalLine({ message }: { message: Message }) {
  const { panel, offline } = useSession()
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
            disabled={busy || offline}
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

export function Ongoing({
  purpose,
  previous,
}: {
  purpose?: 'status' | 'pause'
  previous: boolean
}) {
  const { thread, panel } = useSession()
  const goals = ongoing(thread)
  const items = thread?.runs?.filter((x) => !goals.some((g) => g.id === x.ticket.message)) || []
  const pause = purpose === 'pause'
  return (
    <>
      <Header title={pause ? '要暂停哪一项？' : '当前进度'} previous={previous} />
      <div className="panel-scroll">
        {pause && <p className="hint">选择要处理的一项，核对后再暂停。其他工作照常进行。</p>}
        {goals.map((g) => {
          const title = thread?.messages.find((m) => m.id === g.details.reply_to)?.body
          const p = g.details.progress!
          return (
            <Row
              key={g.id}
              className="work-row"
              tail={<ChevronRight />}
              onClick={() => panel({ view: 'goal', id: g.id })}
            >
              {title?.slice(0, 72) || '处理随附资料'}
              <small>{p.state === 'paused' ? '已暂停' : p.label}</small>
            </Row>
          )
        })}
        {items.map((run) => (
          <RunCard item={run} list key={run.ticket.id} />
        ))}
        {!goals.length && !items.length && <Empty title="目前没有进行中的工作" />}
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
        {label} · {date(step.ended || step.started)}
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
export function GoalView({ id, previous }: { id: string; previous: boolean }) {
  const { info, thread, offline, space } = useSession()
  const [goal, set] = useState<Goal>()
  const [problem, report] = useState('')
  const [mode, show] = useState<'guide' | 'stop' | 'resume' | null>(null)
  const [editing, lock] = useState(0)
  const [text, type] = useState('')
  const [extra, add] = useState(0)
  const box = useRef<HTMLTextAreaElement>(null)
  const { act, busy, error } = useChange(id)
  const msg = thread?.messages.find((m) => m.id === id)
  const version = msg?.details.progress?.changed
  const newest = msg?.details.progress?.revision
  useEffect(() => {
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
  }, [id, version, newest, info.linked?.id])
  useEffect(() => {
    if (mode !== 'guide') return
    const el = box.current
    el?.focus()
    const fit = () => el?.closest('form')?.scrollIntoView({ block: 'nearest' })
    fit()
    window.addEventListener('resize', fit)
    return () => window.removeEventListener('resize', fit)
  }, [mode])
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
  const workerLabel =
    delegated &&
    (info.services
      .find((s) => s.id === delegated.service)
      ?.models.find((m) => m.id === delegated.model)?.name ||
      delegated.model)
  const closed = p.state === 'done' || p.state === 'stopped'
  const live = p.state === 'working' || p.state === 'waiting'
  const pending = thread?.runs?.filter((r) => r.ticket.message === id) || []
  const results = goal.steps.filter((s) => s.role === 'contributor')
  const history = goal.steps.filter((s) => s.role === 'coordinator')
  const stale = mode !== null && editing !== p.revision
  const disabled = busy || offline || !!problem
  const recent = history.at(-1)
  const begin = (action: typeof mode) => {
    lock(p.revision)
    show(action)
    add(p.used >= p.limits.calls ? 3 : 0)
  }
  const submit = (action: Action) =>
    void act(mode ? editing : p.revision, action, () => {
      show(null)
      type('')
    })
  const cancel = (
    <button className="quiet" type="button" disabled={busy} onClick={() => show(null)}>
      取消
    </button>
  )
  const times = [0, 3, 6, 10].filter((x) => x + p.limits.calls <= 40 && p.limits.calls + x > p.used)
  return (
    <>
      {header}
      <div className="panel-scroll goal-view">
        <h3>{goal.title}</h3>
        <div className="goal-summary">{p.state === 'paused' ? '已暂停' : p.label}</div>
        {p.state === 'paused' && <p>{p.label}</p>}
        <div className="hint">
          {msg?.details.service_name} · 模型调用 {p.used}/{p.limits.calls} 次
          {p.sources > 0 ? ' · 独立搜索 ' + p.sources + ' 家' : ''}
          {live && <> · {date(p.deadline)} 前结束本轮</>}
        </div>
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
                disabled={disabled}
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
                <p className="hint">
                  用原模型和原资料继续，还可调用 {p.limits.calls + extra - p.used} 次，限时{' '}
                  {p.limits.minutes} 分钟。实际费用未知。
                </p>
              </>
            ) : (
              <p>暂时不能增加更多调用，请在对话中另行提问。</p>
            )}
            <div className="actions">
              {cancel}
              {times.length > 0 && (
                <button
                  disabled={disabled}
                  className="primary"
                  onClick={() => submit({ action: 'resume', extra })}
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
                disabled={disabled}
                onClick={() => begin('stop')}
              >
                结束
              </button>
              {live && (
                <button
                  className="quiet"
                  disabled={disabled}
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
