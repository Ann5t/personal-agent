import type { Control } from './goal-state'
import { useRef, useState } from 'react'
import { ArrowUpLeft, RotateCcw, Check, FileText, Pencil, X } from 'lucide-react'
import { api } from './api'
import {
  lookup,
  modeLabels,
  newRequest,
  type Message,
  type Choice,
  type Sharing,
  type Sent,
  type Citation,
} from './schema'
import { Header, Row, Problem, useAction } from './primitives'
import { useSession } from './workspace'
import { planWeb } from './send-web'
import { searchable } from './web-sources'
import './revisit.css'

// A revision has its own request id, separate from the unsent draft. Neither
// previous goal limits nor an old approval are copied into the new request.
function useRevision(source: Message | undefined, redirect?: Control, answer?: Message) {
  const { info, space, base, close, panel, refresh, followSent, consume } = useSession()
  const { busy, error, run } = useAction()
  const key = useRef({ fingerprint: '', id: '' })
  function submit(
    text: string,
    references: Citation[],
    choice: Choice,
    allow = false,
    sharing: Sharing = 'once',
  ) {
    if (!source || source.space !== space?.id || space.archived) return
    if (
      !allow &&
      base.service &&
      base.service !== choice.service &&
      !space.access?.includes(choice.service)
    ) {
      panel({
        view: 'permission',
        choice,
        proceed: (value) => submit(text, references, choice, true, value),
      })
      return
    }
    void run(async () => {
      if (!lookup(info, choice).model)
        throw new Error('之前的模型已不可用，请在编辑问题时选择其他模型。')
      const input = {
        text,
        references,
        choice,
        space: source.space,
        revises: source.id,
        redirect: redirect ? answer?.id : undefined,
        quote: source.details.quote,
        quote_from: source.details.quote_from,
        allow_service: allow,
        message_only: sharing === 'single',
        ...(sharing === 'remember' ? { remember_service: space.revision } : {}),
        ...planWeb(text, choice, info, !!(references.length || source.details.quote), true),
      }
      const fingerprint = JSON.stringify(input)
      if (key.current.fingerprint !== fingerprint) key.current = { fingerprint, id: newRequest() }
      const sent = await api<Sent>({ op: 'send', input: { ...input, request: key.current.id } })
      if (redirect) consume(redirect)
      followSent.current = sent.answer
      close()
      await refresh()
    })
  }
  return { submit, busy, error }
}

export function QuestionActions({ message: m }: { message: Message }) {
  const { info, panel, thread, space, earlier } = useSession()
  const user = m.role === 'user'
  const source = user ? m : thread?.messages.find((q) => q.id === m.details.reply_to)
  const answer = user ? thread?.messages.find((a) => a.details.reply_to === m.id) : m
  const { submit, busy, error } = useRevision(source)
  if (space?.archived) return null
  if (!source)
    return m.details.reply_to && thread?.has_earlier ? (
      <Row onClick={() => void earlier()}>载入原问题</Row>
    ) : null
  const choice = answer?.details.choice
  const model = choice && lookup(info, choice).model
  return (
    <>
      {!user && choice && model && !m.details.progress && (
        <Row
          icon={<RotateCcw />}
          disabled={busy}
          onClick={() => submit(source.body, source.details.files, choice)}
        >
          重新回答
        </Row>
      )}
      <Row
        icon={<Pencil />}
        disabled={busy}
        onClick={() => panel({ view: 'revise', source, answer })}
      >
        编辑问题
      </Row>
      <Problem text={error} />
    </>
  )
}

export function EditQuestion({
  source,
  answer,
  redirect,
  previous,
}: {
  source: Message
  answer?: Message
  redirect?: Control
  previous: boolean
}) {
  const { info, choice: current, base, back, thread } = useSession()
  const original = answer?.details.choice
  const [choice, select] = useState<Choice>(
    original && lookup(info, original).model ? original : base,
  )
  const [text, edit] = useState(
    redirect ? [source.body, redirect.text].filter(Boolean).join('\n\n') : source.body,
  )
  const [files, include] = useState(source.details.files)
  const { submit, busy, error } = useRevision(source, redirect, answer)
  const { model } = lookup(info, choice)
  const selected = choice.service + '\n' + choice.model
  const sources = info.services.filter(searchable)
  return (
    <>
      <Header title={redirect ? '调整这条回答' : '编辑问题'} previous={previous} />
      <div className="panel-scroll stack revise">
        {source.details.quote && <blockquote>{source.details.quote}</blockquote>}
        <textarea
          autoFocus
          aria-label="问题内容"
          rows={6}
          value={text}
          onChange={(e) => edit(e.target.value)}
          disabled={busy}
        />
        {source.details.files.length > 0 && (
          <div>
            {source.details.files.map((f) => {
              const on = files.includes(f)
              const missing = !thread?.files.some((o) => o.id === f.id)
              return (
                <Row
                  key={f.id + ':' + f.version}
                  aria-pressed={on}
                  disabled={busy}
                  icon={<FileText />}
                  tail={on ? <Check /> : <X />}
                  onClick={() =>
                    include(source.details.files.filter((a) => (a === f ? !on : files.includes(a))))
                  }
                >
                  {f.title}
                  <small>
                    {missing
                      ? '已移除，请恢复或取消选择'
                      : '第 ' + f.version + ' 版' + (f.page ? ' · 第 ' + f.page + ' 页' : '')}
                  </small>
                </Row>
              )
            })}
          </div>
        )}
        <div className="revise-options">
          <select
            aria-label="重答模型"
            value={selected}
            disabled={busy}
            onChange={(e) => {
              const [service, id] = e.target.value.split('\n')
              const next = info.services
                .find((s) => s.id === service)
                ?.models.find((m) => m.id === id)
              if (!next) return
              select({
                ...choice,
                service: service!,
                model: next.id,
                effort: next.effort.includes(choice.effort) ? choice.effort : '',
                web: choice.web === 'model' && !next.native_search ? 'off' : choice.web,
              })
            }}
          >
            {info.services
              .filter((s) => s.models.length)
              .map((s) => (
                <optgroup label={s.name} key={s.id}>
                  {s.models.map((m) => (
                    <option key={m.id} value={s.id + '\n' + m.id}>
                      {m.name || m.id}
                    </option>
                  ))}
                </optgroup>
              ))}
          </select>
          <select
            aria-label="重答联网"
            disabled={busy}
            value={choice.web}
            onChange={(e) => {
              const web = e.target.value as Choice['web']
              select({
                ...choice,
                web,
                sources:
                  web === 'multiple'
                    ? current.sources.length
                      ? current.sources
                      : sources.slice(0, 6).map((s) => s.id)
                    : [],
              })
            }}
          >
            <option value="off">{modeLabels.off}</option>
            {model?.native_search && <option value="model">{modeLabels.model}</option>}
            {sources.length > 0 && <option value="multiple">{modeLabels.multiple}</option>}
          </select>
        </div>
        {choice.web === 'multiple' && (
          <div>
            {sources.map((s) => (
              <Row
                key={s.id}
                aria-pressed={choice.sources.includes(s.id)}
                tail={choice.sources.includes(s.id) ? <Check /> : null}
                onClick={() =>
                  select({
                    ...choice,
                    sources: choice.sources.includes(s.id)
                      ? choice.sources.filter((id) => id !== s.id)
                      : [...choice.sources, s.id],
                  })
                }
              >
                {s.name}
              </Row>
            ))}
          </div>
        )}
        <p className="hint">
          {redirect
            ? '发送后停止原回答，按这里的要求重新回答。已有内容和其他工作保留。'
            : '从原问题处重新回答。原对话和输入框里的草稿会保留。'}
        </p>
        <Problem text={error} />
      </div>
      <footer className="panel-foot">
        <button className="subtle" disabled={busy} onClick={back}>
          取消
        </button>
        <button
          className="primary"
          disabled={busy || !model || (!text.trim() && !files.length)}
          onClick={() => submit(text, files, choice)}
        >
          {redirect ? '按新要求回答' : '重新发送'}
        </button>
      </footer>
    </>
  )
}
export function OriginalLink({ id }: { id: string }) {
  const { go, space } = useSession()
  return (
    <button type="button" className="quiet revisit-origin" onClick={() => go(space?.id, id)}>
      <ArrowUpLeft />
      原问题
    </button>
  )
}
