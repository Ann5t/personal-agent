import { useEffect, useRef, useState } from 'react'
import { api } from './api'
import { date } from './schema'
import { searchable } from './web-sources'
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
  const discovery = !!p.discovery_source
  const web = p.web || discovery
  const enabled = p.local || web
  const sources = info.services.filter(searchable)
  const advanced = p.discovery_source !== undefined
  const models = info.services.flatMap((s) =>
    s.models.map((m) => ({ service: s.id, model: m.id, title: s.name + ' · ' + (m.name || m.id) })),
  )
  const selected = models.findIndex(
    (m) => m.service === p.topic_model?.service && m.model === p.topic_model?.model,
  )
  const zone = -new Date().getTimezoneOffset()
  const change = (fields: Partial<Policy>) =>
    set((prev) => {
      const next = { ...prev, ...fields, offset_minutes: zone }
      if (advanced && !next.discovery_source) {
        next.discovery_history = false
        next.topic_model = undefined
      }
      if (advanced && !next.web && !next.discovery_source) next.offline_pdf = false
      if (!next.offline_pdf) next.offline_extra = false
      if (!next.web && !next.local) next.history = false
      return next
    })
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
        {advanced && (
          <div className="inbox-pref">
            <label>
              <input
                type="checkbox"
                disabled={!sources.length}
                checked={discovery}
                onChange={(e) =>
                  change({ discovery_source: e.target.checked ? sources[0].id : '' })
                }
              />
              留意聊天里提过的事
            </label>
            <p className="hint">例如，随口提过一场比赛，开始报名时提醒你。</p>
            {!sources.length && (
              <button className="subtle" onClick={() => panel({ view: 'webSource' })}>
                接入搜索来源
              </button>
            )}
            {discovery && (
              <>
                <label className="discovery-destination">
                  查新用
                  <select
                    aria-label="查新用的搜索来源"
                    value={p.discovery_source}
                    onChange={(e) => change({ discovery_source: e.target.value })}
                  >
                    {sources.map((s) => (
                      <option key={s.id} value={s.id}>
                        {s.name}
                      </option>
                    ))}
                  </select>
                </label>
                <p className="hint">
                  在{info.linked?.name || '本机'}
                  从你的消息中提取活动、招聘单位或商品名，向所选来源发送简短检索词。可能产生费用。
                </p>
                <label>
                  <input
                    type="checkbox"
                    checked={!!p.discovery_history}
                    onChange={(e) => change({ discovery_history: e.target.checked })}
                  />
                  也看看过去 180 天的聊天
                </label>
                {!!models.length && (
                  <label className="discovery-destination">
                    识别话题
                    <select
                      aria-label="识别话题"
                      value={String(selected)}
                      onChange={(e) => {
                        const choice = models[Number(e.target.value)]
                        change({
                          topic_model: choice
                            ? { service: choice.service, model: choice.model }
                            : undefined,
                          model_daily: p.model_daily || 2,
                        })
                      }}
                    >
                      <option value="-1">只在本地识别</option>
                      {models.map((m, i) => (
                        <option key={m.service + ':' + m.model} value={i}>
                          {m.title}
                        </option>
                      ))}
                    </select>
                  </label>
                )}
                {p.topic_model && (
                  <>
                    <p className="hint">
                      也请这个模型发现研究、学习或产品更新。每次只重读同一对话中已发给这家服务的最多
                      12 条短消息，跳过附件、引用和已记住的内容。服务可能计费。
                    </p>
                    <label className="discovery-destination">
                      每日上限
                      <select
                        value={p.model_daily || 2}
                        aria-label="每天识别话题最多调用模型"
                        onChange={(e) => change({ model_daily: Number(e.target.value) })}
                      >
                        {[1, 2, 3, 4, 6, 8, 12].map((n) => (
                          <option key={n} value={n}>
                            {n} 次
                          </option>
                        ))}
                      </select>
                    </label>
                    <p className="hint">
                      过去 24 小时已用 {data.model_calls || 0} 次。
                      {data.model_failed
                        ? '有 ' + data.model_failed + ' 次没有成功，未采用对应的话题。'
                        : ''}
                    </p>
                  </>
                )}
              </>
            )}
          </div>
        )}
        <div className="inbox-pref">
          <label>
            <input
              type="checkbox"
              checked={p.local}
              onChange={(e) => change({ local: e.target.checked })}
            />
            发现相关讨论
          </label>
          <p className="hint">两段对话提到同一个问题时，帮你找回另一段。无需联网。</p>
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
          <p className="hint">定期复查多源搜索用过的检索词，有新网页时提醒你。可能产生费用。</p>
        </div>
        {enabled && (
          <>
            {(p.local || p.web) && (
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
            )}
            {web && advanced && (
              <div className="inbox-pref">
                <label>
                  <input
                    type="checkbox"
                    checked={!!p.offline_pdf}
                    onChange={(e) =>
                      change({ offline_pdf: e.target.checked, offline_extra: e.target.checked })
                    }
                  />
                  提前下载通知里的附件
                </label>
                {p.offline_pdf && (
                  <>
                    <label>
                      文件类型
                      <select
                        value={p.offline_extra ? 'all' : 'pdf'}
                        onChange={(e) => change({ offline_extra: e.target.value === 'all' })}
                      >
                        <option value="all">PDF、文档、表格、演示、图片和 ZIP</option>
                        <option value="pdf">只下载 PDF</option>
                      </select>
                    </label>
                    <label>
                      缓存空间
                      <input
                        aria-label="缓存空间"
                        className="inbox-size"
                        inputMode="numeric"
                        type="number"
                        min="1"
                        value={p.cache_mib || ''}
                        onChange={(e) =>
                          change({
                            cache_mib: Math.min(
                              4294967295,
                              Math.max(0, Math.floor(Number(e.target.value) || 0)),
                            ),
                          })
                        }
                      />{' '}
                      MB
                    </label>
                    <p className="hint">
                      主设备会访问原文，缓存同站的公开附件。空间不足时清理较早的附件，关闭后清空缓存。已存入项目的文件不受影响。
                    </p>
                  </>
                )}
              </div>
            )}
            {web && (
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
        {web && !dirty && (
          <section className="follow-now">
            {data.upcoming?.length ? (
              <details className="inbox-schedule">
                <summary>
                  跟进中的话题<span>{data.topics} 个</span>
                </summary>
                {data.upcoming.map((topic) => (
                  <Row
                    key={topic}
                    disabled={busy}
                    tail={<span>停止</span>}
                    onClick={() =>
                      run(async () => {
                        await api({ op: 'mute_topic', topic })
                        await refresh()
                        notice('已停止跟进，可在下方恢复')
                      })
                    }
                  >
                    {topic}
                  </Row>
                ))}
              </details>
            ) : null}
            <p>
              已用 {data.calls}/{p.daily} 次
            </p>
            {!!data.failed && (
              <p className="hint">最近 24 小时有 {data.failed} 次未成功。请核对原搜索来源。</p>
            )}
            {!!data.last && <p className="hint">上次查询 {date(data.last)}</p>}
            {!data.topics && !(p.topic_model && (data.model_calls || 0) < (p.model_daily || 2)) ? (
              <p className="hint">
                {discovery
                  ? '还没有发现合适的话题。归档或已排除的对话不会参与。'
                  : '用一次多源搜索后，助手就能跟进。'}
              </p>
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
          <p className="hint">发现设置保存在{info.linked.name}，主设备运行时才会检查。</p>
        )}
        {!advanced && !info.linked && p.web && !info.services.some(searchable) && (
          <Row onClick={() => panel({ view: 'webSource' })}>接入搜索来源</Row>
        )}
        <Row onClick={() => panel({ view: 'reminders' })}>提醒与简报</Row>
        <Row onClick={() => panel({ view: 'skills' })}>管理技能</Row>
        <Row onClick={() => panel({ view: 'memories' })}>管理记忆</Row>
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
