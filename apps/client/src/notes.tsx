import { useState, useRef } from 'react'
import { ArrowUpRight, CornerUpLeft, NotebookPen, NotebookText } from 'lucide-react'
import type { Doc, Message, Panel, QuoteOrigin } from './schema'
import { Busy, Header, Problem, Row, useAction } from './primitives'
import { useSession } from './workspace'
import { api } from './api'
import { titleFrom } from './note-title'
import './notes.css'

// Slice Unicode code points, matching SQLite and Rust even across emoji.
export function excerpt(body: string) {
  return Array.from(body).slice(0, 2000).join('')
}
export function NoteActions({ message }: { message: Message }) {
  const { info, space, thread, quoteTo, panel } = useSession()
  if (
    !info.project_notes ||
    !space ||
    space.archived ||
    space.id !== message.space ||
    message.role !== 'assistant'
  )
    return null
  if (space.kind === 'chat') {
    const parent = info.spaces.find((s) => s.id === space.parent && !s.archived)
    if (!parent) return null
    return (
      <Row
        className="to-project"
        icon={<CornerUpLeft />}
        onClick={() => quoteTo(parent.id, message)}
      >
        引用到项目「{parent.title}」
      </Row>
    )
  }
  const note = thread?.files.find((f) => f.note_from === message.id)
  return note ? (
    <Row icon={<NotebookText />} onClick={() => panel({ view: 'file', id: note.id })}>
      查看项目笔记
    </Row>
  ) : (
    <Row
      icon={<NotebookPen />}
      onClick={() =>
        panel({ view: 'note', space: space.id, message: message.id, text: message.body })
      }
    >
      存为项目笔记
    </Row>
  )
}
function useOrigin(from?: QuoteOrigin) {
  const { info, space } = useSession()
  return from && space?.kind === 'project'
    ? info.spaces.find((s) => s.id === from.space && s.parent === space.id && !s.archived)
    : undefined
}
export function QuoteSnippet({
  text,
  from,
  draft = false,
}: {
  text: string
  from?: QuoteOrigin
  draft?: boolean
}) {
  const { panel } = useSession()
  const source = useOrigin(from)
  const title = source?.title || (from ? '原对话已移出或归档' : '')
  const preview = text
    .replace(/(\*\*|~~|\x60)([^\n]{1,120}?)\1/g, '$2')
    .replace(/\[([^\]]+)\]\(https?:\/\/[^)]+\)/g, '$1')
  return (
    <button
      type="button"
      className="quote-snippet"
      aria-label="查看引用内容"
      onClick={() => panel({ view: 'quote', text, from, draft })}
    >
      <span>
        {title && <strong>{title} · </strong>}
        {preview}
      </span>
    </button>
  )
}
type Page<K extends Panel['view']> = Extract<Panel, { view: K }> & { previous: boolean }
export function Excerpt({ text, from, previous, draft }: Page<'quote'>) {
  const { go } = useSession()
  const source = useOrigin(from)
  return (
    <>
      <Header title="引用内容" previous={previous} />
      <div className="panel-scroll stack">
        {source && from && (
          <button className="quiet" onClick={() => go(source.id, from.message)}>
            {source.title}
            <ArrowUpRight />
          </button>
        )}
        {from && !source && (
          <p className="hint">
            {draft
              ? '原对话已移出或归档，发送前请取消引用。'
              : '原对话已移出或归档。这里只保留当时发出的文字。'}
          </p>
        )}
        <p className="quote-full" dir="auto">
          {text}
        </p>
        {draft && from && source && (
          <p className="hint">只引用这段文字。发出后即使原对话移出项目，这段引用也会保留。</p>
        )}
      </div>
    </>
  )
}
export function NoteEditor({ message, space, original, text, previous }: Page<'note'>) {
  const { info, close, back, refresh, notice } = useSession()
  const [title, name] = useState(
    () => original?.name || titleFrom(text, info.spaces.find((s) => s.id === space)?.title),
  )
  const [body, update] = useState(text)
  const [newer, compare] = useState<{ document: Doc; text: string }>()
  const other = useRef<HTMLDivElement>(null)
  const { busy, run, error, setError } = useAction()
  const form = useRef<HTMLFormElement>(null)
  const project = info.spaces.find((s) => s.id === space)
  const unchanged = newer ? newer.text === body : !!original && body === text
  const save = () =>
    run(async () => {
      const result = await api<{ saved: Doc } | { newer: { document: Doc; text: string } }>({
        op: 'write_note',
        message,
        space,
        title,
        text: body,
        base: newer?.document.version ?? original?.version ?? null,
      })
      if ('newer' in result) {
        compare(result.newer)
        requestAnimationFrame(() => {
          other.current?.focus()
          other.current?.scrollIntoView({ block: 'start' })
        })
        return
      }
      const doc = result.saved
      if (form.current) {
        if (original) back()
        else close()
      }
      notice(original ? '已保存为第 ' + doc.version + ' 版' : '已存入项目资料')
      await refresh().catch(() => notice('笔记已保存，重新连接后可查看。'))
    })
  return (
    <>
      <Header title={original ? '修改笔记' : '存为项目笔记'} previous={previous} />
      <form
        ref={form}
        className="project-note"
        onSubmit={(e) => {
          e.preventDefault()
          if (!busy && !unchanged) void save()
        }}
      >
        <div className="panel-scroll stack">
          {newer ? (
            <div
              className="newer-note"
              ref={other}
              role="region"
              aria-label="笔记有了新版"
              tabIndex={-1}
            >
              <small>最新 · 第 {newer.document.version} 版</small>
              <div className="note-comparison" key={newer.document.version} tabIndex={0} dir="auto">
                {newer.text}
              </div>
            </div>
          ) : original ? (
            <div className="note-title">{title}</div>
          ) : (
            <label>
              名称
              <input
                disabled={busy}
                value={title}
                onChange={(e) => {
                  name(e.target.value)
                  setError('')
                }}
              />
            </label>
          )}
          <label>
            {newer ? '我的内容' : '内容'}
            <textarea
              dir="auto"
              rows={7}
              disabled={busy}
              value={body}
              onChange={(e) => update(e.target.value)}
            />
          </label>
          <p className="hint">
            {original || newer
              ? '这会新增一个版本。旧版本仍可查看和恢复。'
              : '保存在「' +
                (project?.title || '当前项目') +
                '」。以后聊到相关内容时，助手可以参考这份笔记。'}
          </p>
        </div>
        <footer className="panel-foot note-save">
          <Problem text={error} />
          <button className="primary" disabled={busy || !title.trim() || !body.trim() || unchanged}>
            {busy ? (
              <Busy />
            ) : newer ? (
              '存为第 ' + (newer.document.version + 1) + ' 版'
            ) : original ? (
              '保存新版'
            ) : (
              '存入项目'
            )}
          </button>
        </footer>
      </form>
    </>
  )
}
