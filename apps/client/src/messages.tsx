import { useLayoutEffect, useRef, useState } from 'react'
import {
  ArrowDown,
  BookOpen,
  Check,
  CheckCheck,
  Copy,
  CornerDownLeft,
  Ellipsis,
  ExternalLink,
  FileText,
  Folder,
  Plus,
  Square,
  X,
} from 'lucide-react'
import { active, date, intensity, modeLabels, type Choice, type Message } from './schema'
import { api, describe } from './api'
import { useSession } from './workspace'
import { Busy, Empty, Header, Icon, Problem, Row, useAction } from './primitives'
import { Markup, isWeb } from './markup'

function Welcome() {
  const { space, info, panel, go, thread } = useSession()
  const materials = thread?.files.filter((d) => d.shared) || []
  const connected = info.services.some((s) => s.models.length)
  const project = space?.kind === 'project'
  const descendants = info.spaces.filter((s) => s.parent === space?.id && !s.archived)
  return (
    <section className="welcome">
      {project ? (
        <>
          <Folder />
          <h2>{space.title}</h2>
          <p>
            {materials.length
              ? '已放入 ' + materials.length + ' 份资料，可以直接提问。'
              : '直接提问，或先放入要参考的资料。'}
          </p>
          <button className="subtle" onClick={() => panel({ view: 'files', global: false })}>
            打开项目资料
          </button>
        </>
      ) : (
        <>
          <img alt="" src="/mark.svg" />
          <h2>{connected ? '今天想做什么？' : '从一个问题开始'}</h2>
          {!connected && (
            <>
              <p>接入自己的模型，或先在本机整理资料。</p>
              <button className="primary" onClick={() => panel({ view: 'connect' })}>
                <Plus />
                接入模型
              </button>
              <button className="quiet" onClick={() => panel({ view: 'create' })}>
                先创建项目
              </button>
            </>
          )}
        </>
      )}
      {!!descendants.length && (
        <div className="linked">
          <h4>移入的对话</h4>
          {descendants.slice(0, 4).map((s) => (
            <Row key={s.id} onClick={() => go(s.id)}>
              {s.title}
            </Row>
          ))}
        </div>
      )}
      {!connected && project && (
        <button className="quiet" onClick={() => panel({ view: 'connect' })}>
          接入模型
        </button>
      )}
    </section>
  )
}

function MessageBody({ message: m }: { message: Message }) {
  const { panel, thread, update, focus, refresh, notice } = useSession()
  const user = m.role === 'user'
  const waiting = active(m)
  const hasProof = m.details.citations.length > 0
  const detail = () => panel({ view: 'message', message: m })
  const stop = async () => {
    try {
      const done = await api<boolean>({ op: 'stop', id: m.id })
      await refresh()
      if (!done) notice('本次回答已经结束。')
    } catch (e) {
      notice(describe(e))
    }
  }
  const retry = () => {
    const source = thread?.messages.find((r) => r.id === m.details.reply_to)
    if (!source) return
    update({
      text: source.body,
      quote: source.details.quote,
      reference: source.details.files[0] || null,
      choice: m.details.choice,
    })
    if (source.details.files.length > 1) notice('已引用首份附件，其他附件请重新选择。')
    focus()
  }
  return (
    <article
      data-message={m.id}
      className={user ? 'message user' : 'message assistant'}
      aria-label={user ? '我的消息' : '助手回复'}
    >
      <div className="message-contents">
        {m.details.quote && <blockquote>{m.details.quote}</blockquote>}
        {m.body && (user ? <div className="literal">{m.body}</div> : <Markup text={m.body} />)}
        {waiting && !m.body && (
          <span className="working">
            <Busy />
            正在回答
          </span>
        )}
        {m.details.files.map((c) => (
          <button
            key={c.id}
            className="file-link"
            onClick={() => panel({ view: 'file', id: c.id, version: c.version })}
          >
            <FileText />
            <span>{c.title}</span>
          </button>
        ))}
        {m.details.note && <p className="hint">{m.details.note}</p>}
        {(m.phase === 'failed' || m.phase === 'interrupted' || m.phase === 'stopped') && (
          <div className="state">
            <span>
              {m.phase === 'stopped'
                ? '已停止'
                : m.phase === 'interrupted'
                  ? '上次回答已中断'
                  : m.details.error || '本次回答没有完成。'}
            </span>
            <button className="quiet" onClick={retry}>
              重新编辑
            </button>
          </div>
        )}
        {!user && (
          <div className="message-tools">
            {hasProof && (
              <button className="quiet" onClick={detail}>
                <BookOpen />
                查看依据
              </button>
            )}
            {m.details.known && <CheckCheck aria-label="已理解" />}
            {waiting ? (
              <button className="quiet" onClick={stop}>
                <Square />
                停止
              </button>
            ) : (
              <Icon label="回答选项" onClick={detail}>
                <Ellipsis />
              </Icon>
            )}
          </div>
        )}
      </div>
    </article>
  )
}

const positions = new Map<string, { top: number; bottom: boolean }>()
export function Discussion({ scope }: { scope: string }) {
  const { thread, space, ready, target, reached, earlier, notice } = useSession()
  const scroll = useRef<HTMLDivElement>(null)
  const prev = useRef({ height: 0, top: 0, first: '', last: '', initial: true })
  const busy = useRef(false)
  const [away, setAway] = useState(false)
  const bottom = useRef(true)
  const items = thread?.messages || []
  const latest = items.at(-1)
  function read() {
    const el = scroll.current
    if (!el) return
    bottom.current = el.scrollHeight - el.scrollTop - el.clientHeight < 60
    setAway(!bottom.current)
    positions.set(scope, { top: el.scrollTop, bottom: bottom.current })
    prev.current.top = el.scrollTop
  }
  async function more() {
    if (busy.current) return
    busy.current = true
    try {
      await earlier()
    } catch (e) {
      notice(describe(e))
    } finally {
      busy.current = false
    }
  }
  useLayoutEffect(() => {
    const el = scroll.current
    if (!el || !ready) return
    const last = prev.current
    let moved = false
    if (target) {
      const node = Array.from(el.querySelectorAll<HTMLElement>('[data-message]')).find(
        (n) => n.dataset.message === target,
      )
      if (node) {
        node.scrollIntoView({ block: 'center' })
        node.classList.remove('found')
        void node.offsetWidth
        node.classList.add('found')
        reached()
        moved = true
      } else if (thread?.has_earlier) void more()
      else if (items.length) reached()
    }
    if (!moved) {
      const saved = positions.get(scope)
      if (last.initial) el.scrollTop = saved && !saved.bottom ? saved.top : el.scrollHeight
      else if (last.first && items[0]?.id !== last.first)
        el.scrollTop = last.top + el.scrollHeight - last.height
      else if (bottom.current || (latest?.id !== last.last && latest?.role === 'user'))
        el.scrollTop = el.scrollHeight
    }
    prev.current = {
      first: items[0]?.id || '',
      last: latest?.id || '',
      height: el.scrollHeight,
      top: el.scrollTop,
      initial: false,
    }
    read()
  }, [thread, ready, target])
  useLayoutEffect(() => {
    const el = scroll.current
    if (!el) return
    const observer = new ResizeObserver(() => {
      if (bottom.current) el.scrollTop = el.scrollHeight
    })
    observer.observe(el)
    return () => observer.disconnect()
  }, [])
  return (
    <div className="reader">
      <div
        ref={scroll}
        role="log"
        aria-label="对话内容"
        aria-live="off"
        tabIndex={0}
        className="discussion"
        onScroll={read}
      >
        <div className="thread">
          {!ready ? (
            <Empty title="">
              <Busy />
            </Empty>
          ) : !items.length ? (
            <Welcome />
          ) : (
            <>
              {thread?.has_earlier && (
                <button className="quiet earlier" onClick={more}>
                  查看更早的消息
                </button>
              )}
              {items.map((m, i) => {
                const prev = items[i - 1]
                const day = new Date(m.created).toLocaleDateString('zh-CN')
                const separate =
                  (i > 0
                    ? new Date(prev.created).toLocaleDateString('zh-CN')
                    : new Date().toLocaleDateString('zh-CN')) !== day
                return (
                  <div key={m.id} className="message-slot">
                    {separate && <div className="day">{day}</div>}
                    <MessageBody message={m} />
                  </div>
                )
              })}
            </>
          )}
        </div>
      </div>
      {away && !!space && (
        <Icon
          label="回到最新消息"
          className="jump"
          onClick={() => {
            const el = scroll.current
            if (el) el.scrollTop = el.scrollHeight
          }}
        >
          <ArrowDown />
        </Icon>
      )}
    </div>
  )
}

export function Detail({ message, previous }: { message: Message; previous: boolean }) {
  const { panel, update, close, focus, refresh, thread, notice } = useSession()
  const m = thread?.messages.find((t) => t.id === message.id) || message
  const { known, citations, choice } = m.details
  const { run, busy, error } = useAction()
  return (
    <>
      <Header title={citations.length ? '回答依据' : '回答选项'} previous={previous} />
      <div className="panel-scroll stack">
        {citations.length > 0 && (
          <section>
            {citations.map((c, i) =>
              isWeb(c.url) ? (
                <a className="row" key={i} href={c.url} target="_blank" rel="noopener noreferrer">
                  <ExternalLink />
                  <span className="row-label">
                    {c.title}
                    <small>{new URL(c.url).hostname}</small>
                  </span>
                </a>
              ) : c.id ? (
                <Row
                  key={i}
                  icon={<FileText />}
                  onClick={() => panel({ view: 'file', id: c.id, version: c.version })}
                >
                  {c.title}
                  <small>第 {c.version} 版</small>
                </Row>
              ) : null,
            )}
          </section>
        )}
        {m.body && (
          <div>
            <Row
              icon={<Copy />}
              onClick={() =>
                run(async () => {
                  await navigator.clipboard.writeText(m.body)
                  close()
                  notice('已复制')
                })
              }
            >
              复制回答
            </Row>
            <Row
              icon={<CornerDownLeft />}
              onClick={() => {
                update({ quote: m.body.slice(0, 2000) })
                close()
                focus()
              }}
            >
              引用回答
            </Row>
            {m.phase === 'complete' && (
              <Row
                icon={known ? <CheckCheck /> : <Check />}
                disabled={busy}
                onClick={() =>
                  run(async () => {
                    await api({ op: 'mark', id: m.id, known: !known })
                    await refresh()
                    close()
                  })
                }
              >
                {known ? '取消已理解标记' : '标为已理解'}
              </Row>
            )}
          </div>
        )}
        <Problem text={error} />
        <section className="hint">
          <p>
            {m.details.service_name} · {choice.model}
            {choice.effort ? ' · ' + intensity[choice.effort] : ''}
          </p>
          <p>
            {modeLabels[choice.web]} · {date(m.created)}
          </p>
        </section>
      </div>
    </>
  )
}

export function Permission({ choice, proceed }: { choice: Choice; proceed: () => void }) {
  const { info, back, base } = useSession()
  const to = info.services.find((s) => s.id === choice.service)
  const from = info.services.find((s) => s.id === base.service)
  return (
    <>
      <header className="panel-head">
        <h2>确认这次发送</h2>
        <Icon label="取消" onClick={back}>
          <X />
        </Icon>
      </header>
      <div className="panel-scroll stack">
        <h3>
          {from?.name || '原服务'} → {to?.name}
        </h3>
        <p>
          这条消息、近期对话、所附内容和相关资料的节选会发送给 {to?.name}
          。只允许本次，默认选择不变。
        </p>
        <span className="hint">{to?.endpoint}</span>
      </div>
      <footer className="panel-foot">
        <button className="subtle" onClick={back}>
          取消
        </button>
        <button
          className="primary"
          onClick={() => {
            back()
            proceed()
          }}
        >
          允许这一次
        </button>
      </footer>
    </>
  )
}
