import { canRead } from './speech'
import { useState } from 'react'
import { ReminderAction } from './reminders'
import { MemoryAction } from './memory'
import { OriginalLink, QuestionActions } from './revisit'
import { useReading } from './reading'
import { MessageFiles } from './photos'
import {
  ArrowDown,
  BookOpen,
  BookPlus,
  Check,
  CheckCheck,
  Copy,
  CornerDownLeft,
  Ellipsis,
  FileText,
  Info,
  Folder,
  Plus,
  Square,
  Volume2,
} from 'lucide-react'
import { active, type Message } from './schema'
import { api, describe } from './api'
import { useSession } from './workspace'
import { Busy, Empty, Header, Icon, Problem, Row, useAction } from './primitives'
import { hasEvidence } from './answer-detail'
import './choices.css'
import { Supplement } from './evidence'
import { Markup } from './markup'
import { LiteralMath } from './math'
import { RunCard } from './runs'
import { GoalLine } from './goals'
import { excerpt, NoteActions, QuoteSnippet } from './notes'

function Welcome() {
  const { space, info, panel, go, thread } = useSession()
  const materials = thread?.files.filter((d) => d.shared) || []
  const hasModels = info.services.some((s) => s.models.length)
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
          <h2>{hasModels ? '今天想做什么？' : '从一个问题开始'}</h2>
          {info.inbox && info.inbox.unread > 0 && hasModels && (
            <button className="subtle inbox-welcome" onClick={() => panel({ view: 'inbox' })}>
              助手有 {info.inbox.unread} 条新消息
            </button>
          )}
          {!hasModels && (
            <>
              <p>
                {info.linked
                  ? '已连接到“' + info.linked.name + '”，可以为它接入模型。'
                  : '接入自己的模型，或先在本机整理资料。'}
              </p>
              <button className="primary" onClick={() => panel({ view: 'connect' })}>
                <Plus />
                接入模型
              </button>
              <button className="quiet" onClick={() => panel({ view: 'create' })}>
                先创建项目
              </button>
              {!info.linked && (
                <button className="quiet" onClick={() => panel({ view: 'devices' })}>
                  连接电脑或服务器
                </button>
              )}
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
      {!hasModels && project && (
        <button className="quiet" onClick={() => panel({ view: 'connect' })}>
          接入模型
        </button>
      )}
    </section>
  )
}

function Passage({ message }: { message: Message }) {
  const { thread, panel } = useSession()
  const candidates = message.details.citations.filter((c) => c.show_passage && c.id && !c.url)
  if (candidates.length !== 1) return null
  const c = candidates[0]
  if (!c.excerpt || !thread?.files.some((d) => d.id === c.id)) return null
  const compact = (s: string) => s.replace(/[\s*_\x60]/g, '')
  if (compact(message.body).includes(compact(c.excerpt))) return null
  return (
    <blockquote className="passage">
      <span dir="auto">{c.excerpt}</span>
      <button
        className="file-link"
        onClick={() => panel({ view: 'file', id: c.id, version: c.version, page: c.page })}
      >
        <FileText />
        <span>{c.title}</span>
        {c.page ? <small>第 {c.page} 页</small> : null}
      </button>
    </blockquote>
  )
}

function MessageBody({ message: m }: { message: Message }) {
  const { panel, thread, draft, update, focus, refresh, notice, earlier, interrupt, pendingStop } =
    useSession()
  const user = m.role === 'user'
  const used = user ? m.body.match(/^\/skill:(\S+)(?:\s|$)/) : null
  const waiting = active(m)
  const progress = m.details.progress
  const hasProof = hasEvidence(m)
  const partial = m.details.checks?.some((c) => !!c.error)
  const detail = () =>
    m.details.local_note ? panel({ view: 'reminders' }) : panel({ view: 'message', message: m })
  const stop = async () => {
    try {
      const done = await interrupt(
        {
          id: m.id,
          label: thread?.messages.find((q) => q.id === m.details.reply_to)?.body || '回答',
          action: { kind: 'answer' },
        },
        () => api<boolean>({ op: 'stop', id: m.id, ordinary: true }),
      )
      if (done === undefined) return
      await refresh()
      if (!done) notice('本次回答已经结束。')
    } catch (e) {
      notice(describe(e))
    }
  }
  const retry = () => {
    const source = thread?.messages.find((r) => r.id === m.details.reply_to)
    if (!source) {
      void earlier()
      notice('正在载入原问题，请稍后重试。')
      return
    }
    if (
      draft.text ||
      draft.quote ||
      draft.references.length ||
      draft.attachments.length ||
      draft.goal ||
      draft.revises ||
      draft.choice
    ) {
      panel({ view: 'revise', source, answer: m })
      return
    }
    update({
      text: source.body,
      quote: source.details.quote,
      quote_from: source.details.quote_from,
      references: source.details.files,
      revises: source.id,
      choice: m.details.choice,
    })
    focus()
  }
  return (
    <article
      data-message={m.id}
      className={user ? 'message user' : 'message assistant'}
      aria-label={user ? '我的消息' : '助手回复'}
    >
      {user && (
        <Icon label="问题选项" className="question-menu" onClick={detail}>
          <Ellipsis />
        </Icon>
      )}
      <div
        className="message-contents"
        onContextMenu={(e) => {
          if (
            !user ||
            window.getSelection()?.toString() ||
            (e.target as HTMLElement).closest('button,a')
          )
            return
          e.preventDefault()
          detail()
        }}
      >
        {user && m.details.revises && <OriginalLink id={m.details.revises} />}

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
            <>
              {used && <span className="skill-used">技能 · {used[1]}</span>}
              <LiteralMath text={m.body.slice(used?.[0].length || 0)} />
            </>
          ) : (
            <Markup
              text={m.body}
              links={m.details.citations}
              message={m.phase === 'complete' ? m.id : undefined}
            />
          ))}
        {!user && m.phase === 'complete' && <Passage message={m} />}
        {!user &&
          thread?.runs
            ?.filter((r) => r.ticket.message === m.id)
            .map((r) => <RunCard key={r.ticket.id} item={r} />)}
        {progress && progress.state !== 'done' && <GoalLine message={m} />}
        {!progress && waiting && !m.body && (
          <span className="working">
            <Busy />
            {m.details.activity?.length
              ? m.details.activity.at(-1)?.label || m.details.activity.at(-1)?.action
              : m.details.search_day ||
                  (m.details.choice.web === 'multiple' && !m.details.checks?.length)
                ? '正在搜索'
                : '正在回答'}
          </span>
        )}
        {!user && <Supplement message={m} />}
        {!!m.details.files.length && <MessageFiles links={m.details.files} />}
        {m.details.changes?.map((change) => (
          <button
            key={change.candidate.id}
            className="quiet change-link"
            onClick={() => panel({ view: 'review', message: m.id, change })}
          >
            {change.accepted ? '已采用 · 第 ' + change.accepted + ' 版' : '核对修改'}
            {(m.details.changes?.length || 0) > 1 ? ' · ' + change.original.title : ''}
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
                <button className="quiet" onClick={() => panel({ view: 'evidence', message: m })}>
                  <BookOpen />
                  {partial ? '查看依据 · 有来源未查到' : '查看依据'}
                </button>
              )}
              {m.details.known && <CheckCheck aria-label="已理解" />}
              {waiting && progress ? null : waiting ? (
                <button className="quiet" disabled={pendingStop(m.id)} onClick={stop}>
                  <Square />
                  {pendingStop(m.id) ? '停止待确认' : '停止'}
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
  const { panel, update, close, focus, refresh, thread, notice, speech, draft, space } =
    useSession()
  const [reader] = useState(canRead)
  const m = thread?.messages.find((t) => t.id === message.id) || message
  const { known } = m.details
  const available = (id: string) => thread?.files.some((f) => f.id === id)
  const { run, busy, error } = useAction()
  if (m.role === 'user') {
    const files = m.details.files.filter((f) => available(f.id))
    const quote = excerpt(m.body)
    function quoteQuestion() {
      const references = [...draft.references]
      for (const file of files) {
        if (!references.some((r) => r.id === file.id && r.version === file.version))
          references.push(file)
      }
      if (references.length + draft.attachments.length > 24) {
        notice('当前草稿中的附件较多，请先移除部分附件。')
        return
      }
      update({ ...(quote ? { quote, quote_from: undefined } : {}), references })
      close()
      if (files.length < m.details.files.length) notice('部分附件已不可用，只带入了其余内容。')
      else if (quote !== m.body) notice('问题已引用前 2000 字。')
      focus()
    }
    return (
      <>
        <Header title="问题选项" previous={previous} />
        <div className="panel-scroll choice-groups">
          <div>
            {m.body && (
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
                复制问题
              </Row>
            )}
            {space?.id === m.space && !space.archived && (!!m.body || !!files.length) && (
              <Row icon={<CornerDownLeft />} onClick={quoteQuestion}>
                {files.length ? (m.body ? '引用问题和附件' : '引用附件') : '引用问题'}
              </Row>
            )}
            <QuestionActions message={m} />
          </div>
          <div>
            <ReminderAction message={m} />
            <MemoryAction message={m} />
          </div>
          <Problem text={error} />
        </div>
      </>
    )
  }
  return (
    <>
      <Header
        title="回答选项"
        previous={previous}
        actions={
          <Icon label="回答详情" onClick={() => panel({ view: 'evidence', message: m })}>
            <Info />
          </Icon>
        }
      />
      <div className="panel-scroll choice-groups">
        {m.body && (
          <div className="quick-actions">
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
            {m.phase === 'complete' && reader && (
              <Row
                icon={<Volume2 />}
                onClick={() => {
                  close()
                  speech.read(m)
                }}
              >
                {speech.speaking === m.id ? '停止朗读' : '朗读回答'}
              </Row>
            )}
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
          </div>
        )}
        {!active(m) && (
          <div>
            <QuestionActions message={m} />
          </div>
        )}
        {m.details.progress && (
          <Row onClick={() => panel({ view: 'goal', id: m.id })}>查看推进过程</Row>
        )}
        {m.body && !active(m) && (
          <div>
            {m.phase === 'complete' && <NoteActions message={m} />}
            <ReminderAction message={m} />
            <details className="extra-actions">
              <summary>记忆与技能</summary>
              <MemoryAction message={m} />
              <Row
                icon={<BookPlus />}
                onClick={() => panel({ view: 'skills', space: m.space, from: m.body })}
              >
                保存为技能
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
            </details>
          </div>
        )}
        <Problem text={error} />
      </div>
    </>
  )
}
