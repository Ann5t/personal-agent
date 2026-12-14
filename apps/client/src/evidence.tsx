import { useEffect, useState } from 'react'
import { ExternalLink, X } from 'lucide-react'
import { api } from './api'
import { Icon, Problem, useAction } from './primitives'
import { active, date, type Choice, type Sharing, type Message, type SearchCheck } from './schema'
import { useSession } from './workspace'
import type { WorkerModel } from './goal-state'
import { isWeb } from './markup'

export function Permission({
  choice,
  worker,
  proceed,
}: {
  worker?: WorkerModel
  choice: Choice
  proceed: (value: Sharing) => void
}) {
  const { info, back, base, space } = useSession()
  const [scope, setScope] = useState<Sharing>('once')
  const choices: [Sharing, string][] = [
    ['once', '本次可参考上下文'],
    ['single', '只发本条、引用和所选附件'],
  ]
  if (!worker && space && space.defaults.service)
    choices.push(['remember', '以后在本对话中允许参考上下文'])
  const to = info.services.find((s) => s.id === choice.service)
  const from = info.services.find((s) => s.id === base.service)
  const destination = info.services.find((s) => s.id === worker?.service)
  const helper = destination?.models.find((m) => m.id === worker?.model)
  return (
    <>
      <header className="panel-head">
        <h2>确认这次发送</h2>
        <Icon label="取消" onClick={back}>
          <X />
        </Icon>
      </header>
      <div className="panel-scroll stack">
        {worker ? (
          <>
            <h3>对话 · {to?.name}</h3>
            <span className="hint">{to?.endpoint}</span>
            <h3>
              分工 · {destination?.name} · {helper?.name || helper?.id}
            </h3>
            <span className="hint">{destination?.endpoint}</span>
            <p className="hint">
              只有需要分工时才会发给第二家，包括本次要求、分工内容和后续补充。以下范围同时适用于两家服务，只对这项工作有效。可在对话中停止后续调用。
            </p>
          </>
        ) : (
          <>
            <h3>
              {from?.name} → {to?.name}
            </h3>
            <span className="hint">{to?.endpoint}</span>
          </>
        )}
        <section className="sharing-options" role="radiogroup" aria-label="发送范围">
          {choices.map(([value, name]) => (
            <label className="check" key={value}>
              <input
                type="radio"
                name="sharing"
                value={value}
                checked={scope === value}
                onChange={() => setScope(value)}
              />
              {name}
            </label>
          ))}
        </section>
        <p className="hint">
          {scope === 'single'
            ? '不提供历史消息、技能、其他资料和设备列表。'
            : '上下文包括近期对话、对话要求、当前对话的记忆、已启用的技能，以及可按需查阅的旧消息和资料。'}
          {scope === 'remember' ? '可在本对话的「服务授权」中撤销。' : '默认模型不变。'}
        </p>
      </div>
      <footer className="panel-foot">
        <button className="subtle" onClick={back}>
          取消
        </button>
        <button
          className="primary"
          disabled={!!worker && !helper}
          onClick={() => {
            back()
            proceed(scope)
          }}
        >
          {scope === 'remember' ? '允许并记住' : '允许这一次'}
        </button>
      </footer>
    </>
  )
}

function CheckResult({ item, message }: { item: SearchCheck; message: Message }) {
  const { refresh } = useSession()
  const { run, error, busy } = useAction()
  const [time, now] = useState(Date.now)
  const pending = busy || item.retry_until > time
  useEffect(() => {
    if (item.retry_until > Date.now()) {
      const id = setTimeout(
        () => now(item.retry_until),
        Math.min(13_000, Math.max(0, item.retry_until - Date.now() + 50)),
      )
      return () => clearTimeout(id)
    }
    now(Date.now())
  }, [item.retry_until])
  const retry = () =>
    run(async () => {
      try {
        await api({
          op: 'retry_search',
          message: message.id,
          source: item.source,
          attempt: item.attempt,
        })
      } finally {
        await refresh()
      }
    })
  const failed = !!item.error
  return (
    <div className="source-row">
      <div>
        <span>
          {item.name}
          {item.native ? ' · 模型联网' : ''}
        </span>
        <small>
          {pending
            ? '正在补查…'
            : failed
              ? item.error
              : (item.attempt > 0 ? '已补查 · ' : '') + item.count + ' 条结果'}
        </small>
        <Problem text={error} />
      </div>
      {failed && !item.native && !active(message) && message.phase !== 'stopped' ? (
        <button
          className="quiet"
          aria-label={'补查 ' + item.name}
          disabled={pending}
          onClick={retry}
        >
          补查
        </button>
      ) : (
        <small>{date(item.checked)}</small>
      )}
    </div>
  )
}

function sourceDate(value?: string, offset?: number) {
  if (!value || value.length === 10 || offset === undefined) return value?.slice(0, 10)
  const time = Date.parse(value)
  if (!Number.isFinite(time)) return value.slice(0, 10)
  return new Date(time + offset * 60_000).toISOString().slice(0, 10)
}

export function Supplement({ message }: { message: Message }) {
  const checks = message.details.checks?.filter(
    (c) => !c.native && c.attempt > 0 && !c.error && c.count > 0,
  )
  if (!checks?.length || active(message)) return null
  const hits = message.details.citations.filter(
    (c) => isWeb(c.url) && checks.some((check) => c.via.includes(check.source)),
  )
  if (!hits.length) return null
  const day = message.details.search_day
  return (
    <details className="supplement">
      <summary>补查结果 · {hits.length} 篇</summary>
      {hits.map((c) => {
        const when = sourceDate(c.page_date, day?.offset_minutes)
        return (
          <div key={c.url}>
            <a href={c.url} target="_blank" rel="noopener noreferrer">
              {c.title}
              <ExternalLink size={14} />
            </a>
            {day && when !== day.date && (
              <small>
                {when ? '发布日期为 ' + when + '，与所查日期不同。' : '发布日期待核对。'}
              </small>
            )}
            {c.excerpt && <p>{c.excerpt}</p>}
          </div>
        )
      })}
    </details>
  )
}

export function Evidence({ message }: { message: Message }) {
  const checks = message.details.checks || []
  const links = message.details.citations.filter((c) => isWeb(c.url))
  const complete = checks.filter((c) => !c.error).length
  const missingNative = message.details.native_search && !checks.some((c) => c.native)
  if (!checks.length && !links.length && !missingNative) return null
  const supplemented = checks.some((c) => c.attempt > 0 && !c.error)
  const query = message.details.public_query
  const day = message.details.search_day?.date
  return (
    <section className="proof">
      <h3>
        {complete > 0 && '已查 ' + complete + ' 家 · '}
        {links.length
          ? links.length + ' 篇原文'
          : active(message)
            ? '正在检索'
            : '未获得可核对的网页'}
      </h3>
      {(query || day) && <p className="hint">{[query, day].filter(Boolean).join(' · ')}</p>}
      {checks.map((item) => (
        <CheckResult key={item.source} item={item} message={message} />
      ))}
      {missingNative && (
        <div className="source-row">
          <div>
            <span>{message.details.service_name} · 模型联网</span>
            <small>{active(message) ? '等待模型返回联网记录' : '未收到模型的联网调用记录'}</small>
          </div>
        </div>
      )}
      {supplemented && <p className="hint">补查结果已附在原回答下方。</p>}
      <div className="source-links">
        {links.map((c) => {
          const via = checks.filter((s) => c.via.includes(s.source)).map((s) => s.name)
          const domain = new URL(c.url).hostname
          return (
            <a key={c.url} href={c.url} target="_blank" rel="noopener noreferrer">
              <span>
                {c.title}
                <ExternalLink size={14} />
              </span>
              {c.excerpt && <span className="web-abstract">{c.excerpt}</span>}
              <small>
                {[
                  domain,
                  ...via,
                  c.opened_at ? '已读取原文' : via.length ? '检索结果' : '模型给出的链接',
                  sourceDate(c.page_date, message.details.search_day?.offset_minutes),
                ]
                  .filter(Boolean)
                  .join(' · ')}
              </small>
            </a>
          )
        })}
      </div>
    </section>
  )
}
