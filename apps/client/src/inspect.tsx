import { FindInDocument } from './find-in-document'
import { useEffect, useRef, useState } from 'react'
import { ChevronRight, File, FolderOpen, ChevronLeft, Search } from 'lucide-react'
import { api, describe } from './api'
import { type Doc, bytes } from './schema'
import { BackStep, Busy, Row, Problem } from './primitives'
import { PreviewButton } from './preview'
import './inspect.css'

type Entry = { id: number; name: string; size: number }
type Piece = {
  text: string
  offset?: number
  next?: number
  more?: boolean
  image?: string
  entries?: Entry[]
}
function usePiece(doc: Doc, input: object): { data?: Piece; problem?: string } {
  const key = JSON.stringify({ op: 'inspect', id: doc.id, version: doc.version, input })
  const [got, show] = useState<{ key: string; data?: Piece; problem?: string }>()
  useEffect(() => {
    const stop = new AbortController()
    void api<Piece>(JSON.parse(key), stop.signal)
      .then((data) => {
        if (!stop.signal.aborted) show({ data, key })
      })
      .catch((error) => {
        if (!stop.signal.aborted) show({ problem: describe(error), key })
      })
    return () => stop.abort()
  }, [key])
  return got?.key === key ? got : {}
}

type FoundText = { window: number; offset: number; matched: string }
type Result = FoundText & { entry: Entry; sample: string }
type Page = { hits: Result[]; next: number | null; skipped: number }
function fragment(data: Piece, hit?: FoundText) {
  if (!hit || hit.window !== data.offset) return data.text
  // Convert just the short leading context from the wire's UTF-8 offsets.
  let before = 0,
    at = 0
  const wanted = hit.offset - hit.window
  const encoder = new TextEncoder()
  for (const c of data.text) {
    if (before >= wanted) break
    before += encoder.encode(c).length
    at += c.length
  }
  if (before !== wanted || !data.text.startsWith(hit.matched, at)) return data.text
  return (
    <>
      {data.text.slice(0, at)}
      <mark>{hit.matched}</mark>
      {data.text.slice(at + hit.matched.length)}
    </>
  )
}
export function LongText({
  doc,
  entry,
  initial,
}: {
  doc: Doc
  entry?: Entry
  initial?: FoundText
}) {
  const image =
    entry && /\.(jpe?g|webp|png|gif|bmp|tiff?|ico|tga|pnm|hdr|qoi|dds)$/i.test(entry.name)
  const [format, choose] = useState<'text' | 'image' | 'hex'>(image ? 'image' : 'text')
  const [history, move] = useState([initial?.window ?? 0])
  const [find, openFind] = useState(false)
  const [match, highlight] = useState<FoundText | undefined>(initial)
  const [position, edit] = useState(String(initial?.window ?? 0))
  const top = useRef<HTMLDivElement>(null)
  const start = history[history.length - 1]
  const { data, problem } = usePiece(
    doc,
    entry ? { mode: 'member', entry: entry.id, start, format } : { mode: 'text', start },
  )
  useEffect(() => {
    if (data && match && match.window === data.offset)
      top.current?.querySelector('mark')?.scrollIntoView({ block: 'nearest' })
  }, [match, data])
  function change(next: number[]) {
    edit(String(next[next.length - 1]))
    move(next)
    top.current?.scrollIntoView({ block: 'start' })
  }
  const pageButtons = () => (
    <div className="inspect-paging">
      <button
        type="button"
        className="quiet"
        disabled={history.length < 2}
        onClick={() => change(history.slice(0, -1))}
      >
        上一段
      </button>
      <span>{data ? bytes(data.offset ?? start) : bytes(start)}</span>
      <button
        type="button"
        className="quiet"
        disabled={!data?.more || !data.next}
        onClick={() => change([...history, data!.next!])}
      >
        下一段
      </button>
    </div>
  )
  return (
    <div className="inspected" ref={top}>
      {entry && <strong dir="auto">{entry.name}</strong>}
      {format !== 'image' && (
        <>
          {format !== 'hex' && pageButtons()}
          {!entry &&
            format === 'text' &&
            (find ? (
              <FindInDocument<FoundText>
                label="查找正文"
                read={(query, start, signal) =>
                  api(
                    {
                      op: 'inspect',
                      id: doc.id,
                      version: doc.version,
                      input: { mode: 'find', start, query },
                    },
                    signal,
                  )
                }
                select={(item) => {
                  highlight(item)
                  if (item && item.window !== start) {
                    edit(String(item.window))
                    move((old) => [...old, item.window])
                  }
                }}
                close={() => {
                  openFind(false)
                  highlight(undefined)
                }}
              />
            ) : (
              <button type="button" className="quiet" onClick={() => openFind(true)}>
                <Search />
                查找正文
              </button>
            ))}
          <details>
            <summary>按字节定位</summary>
            <form
              className="hex-go"
              onSubmit={(e) => {
                e.preventDefault()
                if (Number(position) !== start) change([...history, Number(position)])
              }}
            >
              <input
                type="number"
                aria-label="正文位置"
                min={0}
                max={Number.MAX_SAFE_INTEGER}
                required
                inputMode="numeric"
                value={position}
                onChange={(e) => edit(e.target.value)}
              />
              <button className="quiet">跳转</button>
            </form>
            {format === 'text' && <p className="hint">从 0 开始，按解码后的 UTF-8 字节计。</p>}
          </details>
        </>
      )}
      {!data && !problem && <Busy />}
      <Problem text={problem || ''} />
      {problem && entry && format !== 'hex' && (
        <button
          className="quiet"
          onClick={() => {
            choose('hex')
            change([0])
          }}
        >
          查看原始字节
        </button>
      )}
      {data?.image ? (
        <img className="preview" alt={entry?.name} src={'data:image/jpeg;base64,' + data.image} />
      ) : (
        data && (
          <pre className="preview-text" dir="auto">
            {fragment(data, match)}
          </pre>
        )
      )}
      {data?.text && data.text.length > 1500 && format === 'text' && pageButtons()}
    </div>
  )
}
function useFolderSearch(doc: Doc, query: string, rows: number) {
  const [state, set] = useState<{ matches: Entry[]; loading: boolean; error: string }>({
    matches: [],
    loading: false,
    error: '',
  })
  useEffect(() => {
    if (!query) return
    const ctrl = new AbortController()
    set({ matches: [], loading: true, error: '' })
    const load = async () => {
      const matches: Entry[] = []
      let start = 0
      for (;;) {
        const r = await api<Piece>(
          { op: 'inspect', id: doc.id, version: doc.version, input: { mode: 'index', start } },
          ctrl.signal,
        )
        if (ctrl.signal.aborted) return
        for (const e of r.entries || []) {
          if (e.name.toLowerCase().includes(query)) matches.push(e)
          if (matches.length > rows) break
        }
        if (!r.next || r.next <= start || matches.length > rows) break
        start = r.next
      }
      if (!ctrl.signal.aborted) set({ matches, loading: false, error: '' })
    }
    const timer = window.setTimeout(() => {
      void load().catch((e) => {
        if (!ctrl.signal.aborted) set({ matches: [], loading: false, error: describe(e) })
      })
    }, 190)
    return () => {
      ctrl.abort()
      clearTimeout(timer)
    }
  }, [query, rows, doc.id, doc.version])
  return state
}

function shortMatch(hit: Result) {
  const sample = hit.sample
  const word = hit.matched.replace(/\s+/g, ' ')
  const at = sample.indexOf(word)
  if (at < 0) return <mark>{hit.matched}</mark>
  const before = Array.from(sample.slice(0, at))
  return (
    <>
      {before.length > 14 ? '…' : ''}
      {before.slice(-14).join('')}
      <mark>{word}</mark>
      {sample.slice(at + word.length)}
    </>
  )
}

function useContents(doc: Doc, query: string) {
  const [page, set] = useState<Page>()
  const [busy, searching] = useState(false)
  const [error, fail] = useState('')
  const request = useRef<AbortController>(undefined)
  const reset = () => {
    request.current?.abort()
    set(undefined)
    searching(false)
    fail('')
  }
  useEffect(() => {
    reset()
    if (!query) return
    searching(true)
    const timer = window.setTimeout(() => void read(), 300)
    return () => {
      window.clearTimeout(timer)
      request.current?.abort()
    }
  }, [doc.id, doc.version, query])
  const read = async (start = 0) => {
    if (!query.trim() || (busy && start)) return
    const ctl = new AbortController()
    request.current = ctl
    searching(true)
    fail('')
    try {
      const data = await api<Page>(
        { op: 'inspect', id: doc.id, version: doc.version, input: { mode: 'find', start, query } },
        ctl.signal,
      )
      if (!ctl.signal.aborted)
        set((old) =>
          start && old
            ? { ...data, hits: [...old.hits, ...data.hits], skipped: old.skipped + data.skipped }
            : data,
        )
    } catch (e) {
      if (!ctl.signal.aborted) fail(describe(e))
    } finally {
      if (!ctl.signal.aborted) searching(false)
    }
  }
  return { page, busy, error, read }
}

function Catalog({ doc, allowPreview = false }: { doc: Doc; allowPreview?: boolean }) {
  const top = useRef<HTMLDivElement>(null)
  const [history, move] = useState([0])
  const [selected, view] = useState<Entry & { hit?: Result }>()
  const start = history[history.length - 1]
  const { data, problem } = usePiece(doc, { mode: 'entries', start })
  const [query, type] = useState('')
  const all = data?.entries || []
  const [rows, show] = useState(60)
  const term = query.trim().toLowerCase()
  const [reading, setReading] = useState(false)
  const results = useFolderSearch(doc, reading ? '' : term, rows)
  const body = useContents(doc, reading ? query.trim() : '')
  const canPreview = (name: string) =>
    allowPreview && /\.zip$/i.test(doc.name) && /\.html?$/i.test(name)
  const entrypoints = all.filter(
    (row) => canPreview(row.name) && /(^|\/)index\.html?$/i.test(row.name),
  )
  const launch = (e: Entry) => (
    <PreviewButton source={{ type: 'bundle', entry: e.name, id: doc.id, version: doc.version }} />
  )
  const matches = term ? results.matches.slice(0, rows) : all
  function page(next: number[]) {
    type('')
    move(next)
    top.current?.scrollIntoView({ block: 'start' })
  }
  return (
    <div className="inspected" ref={top}>
      {selected ? (
        <>
          <BackStep onBack={() => view(undefined)} />
          <button className="quiet" onClick={() => view(undefined)}>
            <ChevronLeft />
            {selected.hit ? '返回搜索结果' : '返回目录'}
          </button>
          {canPreview(selected.name) && launch(selected)}
          <LongText doc={doc} entry={selected} initial={selected.hit} />
        </>
      ) : (
        <>
          {!data && !problem && <Busy />}
          <Problem text={problem || ''} />
          {!term && !start && entrypoints.length === 1 && launch(entrypoints[0])}
          {all.length || data?.next || start || !!query ? (
            <form
              className="inside-folders"
              onSubmit={(e) => {
                e.preventDefault()
                if (term) setReading(true)
              }}
            >
              <input
                type="search"
                maxLength={256}
                aria-label="搜索目录内的文件"
                placeholder="搜索文件名或内容"
                value={query}
                onChange={(e) => {
                  type(e.target.value)
                  if (!e.target.value.trim()) setReading(false)
                  show(60)
                }}
              />
              {!!term && (
                <div className="segments" role="group" aria-label="查找范围">
                  <button type="button" aria-pressed={!reading} onClick={() => setReading(false)}>
                    文件名
                  </button>
                  <button type="submit" aria-pressed={reading}>
                    正文
                  </button>
                </div>
              )}
            </form>
          ) : null}
          {reading ? (
            <>
              <BackStep onBack={() => setReading(false)} />
              {body.page?.hits.map((hit) => (
                <Row
                  key={hit.entry.id + '-' + hit.offset}
                  icon={<File />}
                  onClick={() => {
                    view({ ...hit.entry, hit })
                    top.current?.scrollIntoView({ block: 'start' })
                  }}
                >
                  <span className="entry-name" dir="auto">
                    {hit.entry.name}
                  </span>
                  <small className="entry-sample" dir="auto">
                    {shortMatch(hit)}
                  </small>
                </Row>
              ))}
              {body.busy && <Busy />}
              {!!body.page && !body.page.hits.length && !body.busy && (
                <p className="hint">
                  {body.page.next ? '已读部分没有匹配内容。' : '可读的文字里没有匹配内容。'}
                </p>
              )}
              {!!body.page?.skipped && (
                <p className="hint">{body.page.skipped} 项没有可读文字或需要单独查看。</p>
              )}
              <Problem text={body.error} />
              {!body.busy && (!!body.page?.next || body.error) && (
                <button className="quiet" onClick={() => void body.read(body.page?.next || 0)}>
                  {body.error ? '重试' : '继续查找'}
                </button>
              )}
            </>
          ) : (
            <>
              {!!term && results.loading && <Busy />}
              {!!term && <Problem text={results.error} />}
              {!matches.length && data && (!term || (!results.error && !results.loading)) && (
                <p className="hint">{query ? '没有匹配的文件名。' : '没有可预览的条目。'}</p>
              )}
              {matches.map((item) => (
                <Row
                  key={item.id}
                  disabled={!item.size}
                  icon={<File />}
                  tail={<ChevronRight />}
                  onClick={() => {
                    view(item)
                    top.current?.scrollIntoView({ block: 'start' })
                  }}
                >
                  <span className="entry-name" dir="auto">
                    {item.name}
                  </span>
                  <small>{bytes(item.size)}</small>
                </Row>
              ))}
              {!!term && results.matches.length > rows && (
                <button className="quiet" onClick={() => show(rows + 60)}>
                  显示更多
                </button>
              )}
              {!term && (history.length > 1 || data?.next) && (
                <div className="inspect-paging">
                  <button
                    className="quiet"
                    disabled={history.length === 1}
                    onClick={() => page(history.slice(0, -1))}
                  >
                    上一批
                  </button>
                  <button
                    className="quiet"
                    disabled={!data?.next}
                    onClick={() => page([...history, data!.next!])}
                  >
                    下一批
                  </button>
                </div>
              )}
            </>
          )}
        </>
      )}
    </div>
  )
}

export const archive = (doc: Doc) =>
  doc.mime === 'application/zip' || /\.(zip|tar|tgz|tar\.gz)$/i.test(doc.name)
export function Container({ doc, allowPreview = false }: { doc: Doc; allowPreview?: boolean }) {
  const [visible, set] = useState(false)
  if (archive(doc)) return <Catalog doc={doc} allowPreview={allowPreview} />
  if (!/\.(docx|xlsx|pptx|docm|xlsm|pptm|epub|od[ptsg]|pages|key|numbers)$/i.test(doc.name))
    return null
  return (
    <details onToggle={(e) => set(e.currentTarget.open)}>
      <summary>
        <FolderOpen size={16} /> 查看内嵌文件
      </summary>
      {visible && <Catalog doc={doc} />}
    </details>
  )
}
