import { useEffect, useRef, useState } from 'react'
import { api } from './api'
import { date } from './schema'
import { useSession } from './workspace'
import { Busy, Header, Problem, Row, useAction } from './primitives'
import type { Mailbox, Policy } from './inbox'

function Clock({
  label,
  value,
  change,
}: {
  label: string
  value: number
  change: (hour: number) => void
}) {
  return (
    <label>
      {label}
      <select aria-label={label} value={value} onChange={(e) => change(Number(e.target.value))}>
        {Array.from({ length: 24 }, (_, h) => (
          <option value={h} key={h}>
            {String(h).padStart(2, '0')}:00
          </option>
        ))}
      </select>
    </label>
  )
}

function Notifications() {
  const android = window.PersonalAgent
  const [on, set] = useState(() => !!android?.watching?.())
  const requested = useRef(false)
  const [error, report] = useState('')
  useEffect(() => {
    window.notificationStatus = (enabled) => {
      set(enabled)
      report(enabled || !requested.current ? '' : '通知未开启。仍可在助手里查看。')
    }
    const sync = () => set(!!android?.watching?.())
    document.addEventListener('visibilitychange', sync)
    return () => {
      delete window.notificationStatus
      document.removeEventListener('visibilitychange', sync)
    }
  }, [android])
  if (!android?.watch) return null
  return (
    <div className="inbox-pref">
      <label>
        <input
          type="checkbox"
          checked={on}
          onChange={(e) => {
            const allow = e.target.checked
            requested.current = allow
            android.watch(allow)
            if (!allow) {
              set(false)
              report('')
            }
          }}
        />
        在这部手机上通知
      </label>
      <p className="hint">系统定期检查，只显示有新消息。省电设置可能延迟送达。</p>
      <Problem text={error} />
    </div>
  )
}

export function Preferences({ data, previous }: { data: Mailbox; previous: boolean }) {
  const { info, back, refresh, notice, panel } = useSession()
  const [p, set] = useState<Policy>(data.policy)
  const { run, error, busy } = useAction()
  const [report, update] = useState('')
  const dirty = JSON.stringify(p) !== JSON.stringify(data.policy)
  const enabled = p.local || p.web
  const zone = -new Date().getTimezoneOffset()
  const change = (fields: Partial<Policy>) =>
    set((prev) => ({ ...prev, ...fields, offset_minutes: zone }))
  const save = () =>
    run(async () => {
      await api({ op: 'set_inbox', policy: p, generation: data.generation })
      await refresh()
      back()
      notice(enabled ? '助手设置已保存' : '已停止主动发现')
    })
  const check = () =>
    run(async () => {
      const calls = await api<number>({ op: 'check_inbox' })
      await refresh()
      update(
        calls
          ? '已查询 ' + calls + ' 次。新线索会出现在助手中。'
          : '没有待查项目。每个话题和来源每天最多查一次。',
      )
    })
  return (
    <>
      <Header title="助手设置" previous={previous} />
      <div className="panel-scroll stack inbox-prefs">
        <div className="inbox-pref">
          <label>
            <input
              type="checkbox"
              checked={p.local}
              onChange={(e) => change({ local: e.target.checked })}
            />
            发现相关讨论
          </label>
          <p className="hint">只在{info.linked?.name || '本机'}比较不同对话里重复出现的话题。</p>
        </div>
        <div className="inbox-pref">
          <label>
            <input
              type="checkbox"
              checked={p.web}
              onChange={(e) => change({ web: e.target.checked })}
            />
            跟进公开搜索
          </label>
          <p className="hint">用多源搜索时核对过的检索词，向原来的来源查新。可能产生搜索费用。</p>
        </div>
        {enabled && (
          <>
            <div className="inbox-pref">
              <label>
                <input
                  type="checkbox"
                  checked={p.history}
                  onChange={(e) => change({ history: e.target.checked })}
                />
                包括开启前 30 天的讨论
              </label>
              <p className="hint">默认从开启后开始。归档或排除的项目和对话不参与。</p>
            </div>
            {p.web && (
              <div className="inbox-limit">
                <label>
                  每 24 小时最多查询
                  <select
                    aria-label="每 24 小时最多查询"
                    value={p.daily}
                    onChange={(e) => change({ daily: Number(e.target.value) })}
                  >
                    {[1, 3, 6, 12, 24].map((n) => (
                      <option key={n} value={n}>
                        {n} 次
                      </option>
                    ))}
                  </select>
                </label>
                <p className="hint">每家来源各计一次，从第二天起自动跟进。</p>
              </div>
            )}
            <details className="inbox-schedule">
              <summary>
                免打扰时间
                <span>
                  {p.quiet_start === p.quiet_end
                    ? '关闭'
                    : p.quiet_start + ' 时至 ' + p.quiet_end + ' 时'}
                </span>
              </summary>
              <div className="hours">
                <Clock
                  label="开始"
                  value={p.quiet_start}
                  change={(quiet_start) => change({ quiet_start })}
                />
                <Clock
                  label="结束"
                  value={p.quiet_end}
                  change={(quiet_end) => change({ quiet_end })}
                />
              </div>
              <p className="hint">按保存时的时区暂停自动查询与提醒。起止相同表示关闭。</p>
            </details>
          </>
        )}
        {p.web && !dirty && (
          <section className="follow-now">
            <p>
              可跟进 {data.topics} 个话题 · 已用 {data.calls}/{p.daily} 次
            </p>
            {!!data.failed && (
              <p className="hint">最近 24 小时有 {data.failed} 次未成功。请核对原搜索来源。</p>
            )}
            {!!data.last && <p className="hint">上次查询 {date(data.last)}</p>}
            {!data.topics ? (
              <p className="hint">用多源搜索核对一次公开检索词后，助手才能跟进。</p>
            ) : (
              data.calls < p.daily && (
                <button className="subtle" disabled={busy} onClick={check}>
                  {busy ? <Busy /> : '现在查一次'}
                </button>
              )
            )}
            {report && (
              <p className="hint" role="status">
                {report}
              </p>
            )}
          </section>
        )}
        {!!data.muted.length && !dirty && (
          <details className="inbox-schedule">
            <summary>
              不再跟进的话题<span>{data.muted.length}</span>
            </summary>
            {data.muted.map((topic) => (
              <Row
                key={topic}
                tail={<span>恢复</span>}
                onClick={() =>
                  run(async () => {
                    await api({ op: 'resume_topic', topic })
                    await refresh()
                  })
                }
              >
                {topic}
              </Row>
            ))}
          </details>
        )}
        {!!info.inbox?.excluded.length && (
          <details className="inbox-schedule">
            <summary>
              已排除<span>{info.inbox.excluded.length}</span>
            </summary>
            {info.spaces
              .filter((s) => info.inbox?.excluded.includes(s.id))
              .map((s) => (
                <Row
                  key={s.id}
                  disabled={busy || dirty}
                  tail={<span>重新允许</span>}
                  onClick={() =>
                    run(async () => {
                      await api({ op: 'allow_inbox', space: s.id, allow: true })
                      await refresh()
                    })
                  }
                >
                  {s.title}
                </Row>
              ))}
          </details>
        )}
        <Notifications />
        {info.linked && (
          <p className="hint">发现设置保存在{info.linked.name}，主服务运行时才会检查。</p>
        )}
        {!info.linked &&
          p.web &&
          !info.services.some((s) => !s.models.length || s.api === 'deepseek') && (
            <Row onClick={() => panel({ view: 'webSource' })}>接入搜索来源</Row>
          )}
        <Problem text={error} />
      </div>
      {dirty && (
        <footer className="panel-foot">
          <button className="primary" disabled={busy} onClick={save}>
            {busy ? <Busy /> : '保存'}
          </button>
        </footer>
      )}
    </>
  )
}
