import { bytes } from './schema'
import { useEffect, useState } from 'react'
import type { Change, Content, Doc } from './schema'
import { api, describe } from './api'
import { Busy, Header, Problem, useAction } from './primitives'
import { useSession } from './workspace'
import './review.css'

// Extracted text from a binary or a truncated preview is not a file diff.
export function completeText(c: Content) {
  return (
    c.text.length < 400000 &&
    !c.chunked &&
    new TextEncoder().encode(c.text).length === c.document.size
  )
}
export type DiffRow = { type: 'old' | 'new' | 'same' | 'gap'; body: string }
export async function compare(before: string, after: string) {
  const { diffLines } = await import('diff')
  const parts = diffLines(before, after, { timeout: 250, maxEditLength: 2500 })
  if (!parts) return null
  const output: DiffRow[] = []
  for (const [i, part] of parts.entries()) {
    const type = part.added ? 'new' : part.removed ? 'old' : 'same'
    const lines = part.value.replace(/\n$/, '').split('\n')
    if (type === 'same' && lines.length > 7) {
      if (i > 0) output.push({ type, body: lines.slice(0, 3).join('\n') })
      output.push({
        type: 'gap',
        body: '未变化的 ' + (lines.length - (i ? 3 : 0) - (i + 1 < parts.length ? 3 : 0)) + ' 行',
      })
      if (i + 1 < parts.length) output.push({ type, body: lines.slice(-3).join('\n') })
    } else output.push({ type, body: part.value.replace(/\n$/, '') })
  }
  return output
}
export function Diff({ rows }: { rows: DiffRow[] }) {
  return (
    <div className="revision-diff" aria-label="修改前后">
      {rows.map(({ type, body }, i) => (
        <div key={i} className={type}>
          <span>{type === 'new' ? '+' : type === 'old' ? '−' : type === 'gap' ? '…' : ' '}</span>
          <pre>{body}</pre>
        </div>
      ))}
    </div>
  )
}

type Member = {
  name: string
  id: number
  size: number
  digest: string
  directory: boolean
  executable: boolean
}
type Delta = { path: string; before?: Member; after?: Member }
async function changes(change: Change, signal: AbortSignal): Promise<Delta[]> {
  const [left, right] = await Promise.all(
    [change.original, change.candidate].map(async (c) => {
      const entries = await api<Member[]>(
        { op: 'inspect', id: c.id, version: c.version, input: { mode: 'folder' } },
        signal,
      )
      return new Map(entries.map((m) => [m.name, m]))
    }),
  )
  const rows: Delta[] = []
  for (const path of new Set([...left.keys(), ...right.keys()])) {
    const before = left.get(path),
      after = right.get(path)
    if (
      before?.digest !== after?.digest ||
      before?.directory !== after?.directory ||
      before?.executable !== after?.executable
    )
      rows.push({ before, after, path })
  }
  return rows
}
function FolderChange({ row, change }: { row: Delta; change: Change }) {
  const [inspect, expand] = useState(false)
  const [diff, show] = useState<DiffRow[] | null>()
  const { before, after } = row
  useEffect(() => {
    if (!inspect || diff !== undefined) return
    const stop = new AbortController()
    const read = async (entry: Member | undefined, c: Change['original']) => {
      if (!entry || entry.directory || !entry.size) return ''
      if (entry.size > 20000) throw new Error()
      const r = await api<{ text: string; more?: boolean }>(
        {
          op: 'inspect',
          id: c.id,
          version: c.version,
          input: { mode: 'member', format: 'text', start: 0, entry: entry.id },
        },
        stop.signal,
      )
      if (r.more || !r.text || r.text.includes('\0')) throw new Error()
      return r.text
    }
    void Promise.all([read(before, change.original), read(after, change.candidate)])
      .then(([a, b]) => (a === b ? null : compare(a, b)))
      .then((res) => {
        if (!stop.signal.aborted) show(res)
      })
      .catch(() => {
        if (!stop.signal.aborted) show(null)
      })
    return () => stop.abort()
  }, [inspect, diff, before, after, change])
  const state = !before ? '新增' : !after ? '移除' : '更新'
  return (
    <details className="folder-delta" onToggle={(e) => expand(e.currentTarget.open)}>
      <summary>
        <b>{state}</b> <span dir="auto">{row.path}</span>
      </summary>
      <p className="hint">
        {before ? bytes(before.size) : '无'} → {after ? bytes(after.size) : '无'}
        {before &&
          after &&
          before.executable !== after.executable &&
          (after.executable ? ' · 增加执行权限' : ' · 取消执行权限')}
      </p>
      {diff === undefined ? (
        <Busy />
      ) : diff ? (
        <Diff rows={diff} />
      ) : (
        <p className="hint">请在上方分别打开目录核对这项变化。</p>
      )}
    </details>
  )
}

export function Review({
  message,
  change,
  basedOn,
  previous,
}: {
  message: string
  change: Change
  basedOn?: number
  previous: boolean
}) {
  const { panel, back, thread, refresh, notice, info, offline } = useSession()
  const { run, error, busy } = useAction()
  const [problem, report] = useState('')
  const [rows, show] = useState<DiffRow[] | null>()
  const { original, candidate } = change
  const folder = /\.zip$/i.test(original.title)
  const [deltas, files] = useState<Delta[]>()
  const latest = thread?.files.find((d) => d.id === original.id)
  const live = thread?.messages
    .find((m) => m.id === message)
    ?.details.changes?.find((c) => c.candidate.id === candidate.id)
  const accepted = live?.accepted ?? change.accepted
  const parent = info.spaces.find((s) => s.id === latest?.space && s.id === thread?.space.parent)
  const stale = !latest || latest.version !== original.version
  useEffect(() => {
    const abort = new AbortController()
    if (folder) {
      void changes(change, abort.signal)
        .then((items) => {
          if (!abort.signal.aborted) {
            files(items)
            show([])
          }
        })
        .catch((e) => {
          if (!abort.signal.aborted) report(describe(e))
        })
      return () => abort.abort()
    }
    void Promise.all(
      [original, candidate].map((c) =>
        api<Content>({ op: 'content', id: c.id, version: c.version }, abort.signal),
      ),
    )
      .then(async ([a, b]) => {
        if (!completeText(a) || !completeText(b)) return null
        return await compare(a.text, b.text)
      })
      .then((result) => {
        if (!abort.signal.aborted) show(result)
      })
      .catch((e) => {
        if (!abort.signal.aborted) report(describe(e))
      })
    return () => abort.abort()
  }, [original.id, original.version, candidate.id, candidate.version])
  return (
    <>
      <Header title="核对修改" previous={previous} />
      <div className="panel-scroll stack">
        <section className="change-heading">
          <h3>{original.title}</h3>
          <p>{change.reason}</p>
          {basedOn && (
            <p role="status">
              副本基于第 {basedOn} 版。下方与第 {original.version} 版比较，采用后会保存整份副本。
            </p>
          )}
          <div>
            <button
              className="quiet"
              onClick={() => panel({ view: 'file', id: original.id, version: original.version })}
            >
              第 {original.version} 版
            </button>
            <button
              className="quiet"
              onClick={() => panel({ view: 'file', id: candidate.id, version: candidate.version })}
            >
              查看副本
            </button>
          </div>
        </section>
        {rows === undefined && !problem && <Busy />}
        {rows === null && <p className="hint">无法完整显示差异，请分别打开原件和副本核对。</p>}
        {folder && deltas?.map((d) => <FolderChange key={d.path} row={d} change={change} />)}
        {folder && deltas?.length === 0 && <p>没有文件内容变化。</p>}
        {rows && !folder && <Diff rows={rows} />}
        <Problem text={problem || error} />
        {accepted ? (
          <p>已采用为第 {accepted} 版。</p>
        ) : stale ? (
          <p role="status">
            {latest
              ? '原件已更新到第 ' + latest.version + ' 版。采用前请重新核对。'
              : '原件已移出，副本仍可单独查看。'}
          </p>
        ) : (
          <p className="hint">
            {parent
              ? '将更新「' + parent.title + '」中的共享资料，原来的版本仍可恢复。'
              : '采用后保存为新版本，原来的版本仍可恢复。'}
          </p>
        )}
      </div>
      {!accepted && stale && latest && (
        <footer className="panel-foot">
          <button className="subtle" onClick={back}>
            保留副本
          </button>
          <button
            className="primary"
            disabled={offline}
            onClick={() => {
              panel({
                view: 'review',
                message,
                basedOn: basedOn || original.version,
                change: {
                  ...change,
                  original: { ...original, version: latest.version, title: latest.name },
                },
              })
            }}
          >
            与第 {latest.version} 版比较
          </button>
        </footer>
      )}
      {!accepted && !stale && (
        <footer className="panel-foot">
          <button className="subtle" onClick={back}>
            保留副本
          </button>
          <button
            className="primary"
            disabled={
              busy || offline || !!problem || rows === undefined || (folder && !deltas?.length)
            }
            onClick={() =>
              run(async () => {
                const file = await api<Doc>({
                  op: 'accept_change',
                  message,
                  candidate: candidate.id,
                  base: original.version,
                })
                await refresh()
                back()
                notice('已保存为第 ' + file.version + ' 版')
              })
            }
          >
            {basedOn ? '采用整份副本' : '采用修改'}
          </button>
        </footer>
      )}
    </>
  )
}
