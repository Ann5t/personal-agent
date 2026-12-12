import { useEffect, useState } from 'react'
import { ExternalLink, X } from 'lucide-react'
import { api } from './api'
import { Icon, Problem, useAction } from './primitives'
import { active, date, lookup, type Choice, type Message, type SearchCheck } from './schema'
import { useSession } from './workspace'
import { isWeb } from './markup'

// A short local hint only. Never infer a term from earlier messages or files.
// Confirmation is mandatory even when this conservative filter detects nothing.
function suggestedTerms(text: string) {
  if (
    text.length > 80 ||
    /[\/\\@#=:：\n]|sk-|密码|密钥|私人|隐私|地址|姓名|学号|身份证|电话|联系人|账号|[\d\s-]{7,}/i.test(
      text,
    )
  )
    return ''
  return text
    .trim()
    .replace(
      /^(请|请你|能否|麻烦|帮我|可以|上网|多查几家|看看|查一下|查询|查查|搜索|搜一下|联网|[，,\s])+/,
      '',
    )
    .replace(/[吗呢吧。？?！!]+$/, '')
    .trim()
}
export function Permission({
  choice,
  proceed,
}: {
  choice: Choice
  proceed: (terms: string) => void
}) {
  const { info, back, base, draft } = useSession()
  const to = info.services.find((s) => s.id === choice.service)
  const from = info.services.find((s) => s.id === base.service)
  const switching = !!from && from.id !== choice.service
  const review = choice.web === 'multiple'
  const native = !!lookup(info, choice).model?.native_search
  const recipients = info.services.filter((s) => choice.sources.includes(s.id))
  const missing = recipients.length !== choice.sources.length || !recipients.length
  const [query, edit] = useState(() => (review ? suggestedTerms(draft.text) : ''))
  return (
    <>
      <header className="panel-head">
        <h2>{review && !switching ? '核对检索词' : '确认这次发送'}</h2>
        <Icon label="取消" onClick={back}>
          <X />
        </Icon>
      </header>
      <div className="panel-scroll stack">
        {switching && (
          <>
            <h3>
              {from.name} → {to?.name}
            </h3>
            <p>
              这条消息、近期对话、所附内容和相关资料的节选会发送给 {to?.name}
              。只允许本次，默认选择不变。
            </p>
            <span className="hint">{to?.endpoint}</span>
          </>
        )}
        {review &&
          (missing ? (
            <p role="alert">有搜索服务已移除。请返回后重新选择联网范围。</p>
          ) : (
            <>
              <label className="terms">
                发给 {recipients.map((s) => s.name).join('、')}
                <input
                  aria-label="公开检索词"
                  value={query}
                  autoComplete="off"
                  maxLength={120}
                  placeholder="只输入适合公开搜索的关键词"
                  onChange={(e) => edit(e.target.value)}
                />
              </label>
              <p className="hint">
                独立搜索只会收到这里的文字。{!switching && '模型仍会收到原问题和相关上下文。'}
                {native && '模型也可能自行联网。'}
              </p>
            </>
          ))}
      </div>
      <footer className="panel-foot">
        <button className="subtle" onClick={back}>
          {review ? '返回修改' : '取消'}
        </button>
        <button
          className="primary"
          disabled={review && (missing || !query.trim())}
          onClick={() => {
            back()
            proceed(query.trim())
          }}
        >
          {review ? '搜索并发送' : '允许这一次'}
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

export function Evidence({ message }: { message: Message }) {
  const checks = message.details.checks || []
  const links = message.details.citations.filter((c) => isWeb(c.url))
  const complete = checks.filter((c) => !c.error).length
  if (!checks.length && !links.length) return null
  const supplemented = checks.some((c) => c.attempt > 0 && !c.error)
  return (
    <section className="proof">
      <h3>
        {!!checks.length && '已查 ' + complete + ' 家 · '}
        {links.length} 篇原文
      </h3>
      {message.details.public_query && <p className="hint">{message.details.public_query}</p>}
      {checks.map((item) => (
        <CheckResult key={item.source} item={item} message={message} />
      ))}
      {supplemented && <p className="hint">补查只更新出处，原回答未重写。</p>}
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
              <small>{[domain, ...via].join(' · ')}</small>
            </a>
          )
        })}
      </div>
    </section>
  )
}
