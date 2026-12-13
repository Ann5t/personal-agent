import { useReading } from './reading'
import {
  ArrowDown,
  BookOpen,
  Check,
  CheckCheck,
  Copy,
  CornerDownLeft,
  Ellipsis,
  FileText,
  Folder,
  Plus,
  Square,
} from 'lucide-react'
import { active, date, intensity, modeLabels, type Message } from './schema'
import { api, describe } from './api'
import { useSession } from './workspace'
import { Busy, Empty, Header, Icon, Problem, Row, useAction } from './primitives'
import { Evidence } from './evidence'
import { Markup } from './markup'
import { RunCard } from './runs'
import { GoalLine } from './goals'
import { excerpt, NoteActions, QuoteSnippet } from './notes'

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
          {info.inbox && info.inbox.unread > 0 && connected && (
            <button className="subtle inbox-welcome" onClick={() => panel({ view: 'inbox' })}>
              助手有 {info.inbox.unread} 条新消息
            </button>
          )}
          {!connected && info.linked && (
            <p>请在{info.linked.name}上接入模型。这里可以先整理资料。</p>
          )}
          {!connected && !info.linked && (
            <>
              <p>接入自己的模型，或先在本机整理资料。</p>
              <button className="primary" onClick={() => panel({ view: 'connect' })}>
                <Plus />
                接入模型
              </button>
              <button className="quiet" onClick={() => panel({ view: 'create' })}>
                先创建项目
              </button>
              <button className="quiet" onClick={() => panel({ view: 'devices' })}>
                连接我的电脑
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
      {!connected && project && !info.linked && (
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
  const progress = m.details.progress
  const hasProof = m.details.citations.length > 0 || !!m.details.checks?.length
  const partial = m.details.checks?.some((c) => !!c.error)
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
      quote_from: source.details.quote_from,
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
        {m.details.quote && (
          <blockquote>
            <QuoteSnippet text={m.details.quote} from={m.details.quote_from} />
          </blockquote>
        )}
        {progress?.latest_guidance && (
          <button
            className="quiet latest-guidance"
            onClick={() => panel({ view: 'goal', id: m.id })}
          >
            <span>补充要求</span>
            <span dir="auto">{progress.latest_guidance}</span>
          </button>
        )}
        {m.body &&
          (user ? (
            <div className="literal">{m.body}</div>
          ) : (
            <Markup
              text={m.body}
              links={m.details.citations}
              message={m.phase === 'complete' ? m.id : undefined}
            />
          ))}
        {!user &&
          thread?.runs
            ?.filter((r) => r.ticket.message === m.id)
            .map((r) => <RunCard key={r.ticket.id} item={r} />)}
        {progress && progress.state !== 'done' && <GoalLine message={m} />}
        {!progress && waiting && !m.body && (
          <span className="working">
            <Busy />
            {m.details.choice.web === 'multiple' && !m.details.checks?.length
              ? '正在搜索'
              : '正在回答'}
          </span>
        )}
        {m.details.files.map((c) => (
          <button
            key={c.id}
            className="file-link"
            onClick={() => panel({ view: 'file', id: c.id, version: c.version, page: c.page })}
          >
            <FileText />
            <span>{c.title}</span>
            {c.page && <small>第 {c.page} 页</small>}
          </button>
        ))}
        {m.details.note && <p className="hint">{m.details.note}</p>}
        {!progress &&
          (m.phase === 'failed' || m.phase === 'interrupted' || m.phase === 'stopped') && (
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
        {!user &&
          (!progress || progress.state === 'done' || hasProof) &&
          (waiting || m.body || hasProof || m.phase !== 'complete') && (
            <div className="message-tools">
              {hasProof && (
                <button className="quiet" onClick={detail}>
                  <BookOpen />
                  {partial ? '查看依据 · 有来源未查到' : '查看依据'}
                </button>
              )}
              {m.details.known && <CheckCheck aria-label="已理解" />}
              {waiting && progress ? null : waiting ? (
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

export function Discussion({ scope }: { scope: string }) {
  const { thread, space, ready } = useSession()
  const { scroll, read, away, more, incoming, latest } = useReading(scope)
  const items = thread?.messages || []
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
        <Icon label="回到最新消息" className={incoming ? 'jump incoming' : 'jump'} onClick={latest}>
          <ArrowDown />
          {incoming && <span>新消息</span>}
        </Icon>
      )}
    </div>
  )
}

export function Detail({ message, previous }: { message: Message; previous: boolean }) {
  const { panel, update, close, focus, refresh, thread, notice } = useSession()
  const m = thread?.messages.find((t) => t.id === message.id) || message
  const { known, choice } = m.details
  const citations = m.details.citations.filter((c) => c.id && !c.url)
  const { run, busy, error } = useAction()
  return (
    <>
      <Header
        title={m.details.citations.length || m.details.checks?.length ? '回答依据' : '回答选项'}
        previous={previous}
      />
      <div className="panel-scroll stack">
        <Evidence message={m} />
        {citations.length > 0 && (
          <section>
            {citations.map((c, i) =>
              c.id ? (
                <Row
                  key={i}
                  icon={<FileText />}
                  onClick={() =>
                    panel({ view: 'file', id: c.id, version: c.version, page: c.page })
                  }
                >
                  {c.title}
                  <small>
                    第 {c.version} 版{c.page ? ' · 第 ' + c.page + ' 页' : ''}
                    {c.excerpt ? ' · 资料节选' : ''}
                  </small>
                  {c.excerpt && <span className="source-excerpt">{c.excerpt}</span>}
                </Row>
              ) : null,
            )}
          </section>
        )}
        {m.details.progress && (
          <Row onClick={() => panel({ view: 'goal', id: m.id })}>查看推进过程</Row>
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
                const quote = excerpt(m.body)
                update({ quote, quote_from: undefined })
                if (quote !== m.body) notice('已引用前 2000 字，点引用可核对。')
                close()
                focus()
              }}
            >
              引用回答
            </Row>
            {m.phase === 'complete' && <NoteActions message={m} />}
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
