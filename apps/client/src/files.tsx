import { lazy, Suspense, useEffect, useState } from 'react'
import {
  Bookmark,
  ChevronRight,
  Download,
  Trash2,
  FileText,
  FolderOpen,
  History,
  NotebookPen,
  Image as Picture,
  CornerUpLeft,
  FileSpreadsheet,
  File,
  ExternalLink,
} from 'lucide-react'
import { useSession } from './workspace'
import { PreviewButton } from './preview'
import { Photo } from './photos'
import { api, describe, download, uploads } from './api'
import { Measurements } from './measurements'
import {
  BackStep,
  Busy,
  Empty,
  Header,
  Icon,
  Problem,
  Row,
  SearchField,
  useAction,
} from './primitives'
import { bytes, date, type Content, type Doc, type Hit, type Revision } from './schema'
import { Markup } from './markup'
import { FileSelect } from './file-select'

const Pdf = lazy(() => import('./pdf'))

function DocIcon({ doc }: { doc: Doc }) {
  const { info } = useSession()
  if (info.thumbnails && doc.mime.startsWith('image/'))
    return <Photo id={doc.id} version={doc.version} />
  if (doc.mime.startsWith('image/')) return <Picture />
  if (/\.(csv|tsv)$/i.test(doc.name)) return <FileSpreadsheet />
  return doc.mime.startsWith('text') || doc.mime === 'application/pdf' ? <FileText /> : <File />
}

export function Files({ global, previous }: { global: boolean; previous: boolean }) {
  const { space, info, thread, panel, refresh, notice } = useSession()
  const [query, search] = useState('')
  const [owned, filter] = useState('')
  const [docs, setDocs] = useState<Doc[]>([])
  const [hits, found] = useState<Hit[]>([])
  const [status, report] = useState('')
  const [loading, setLoading] = useState(false)
  const { error, run, busy } = useAction()
  const id = global ? undefined : space?.id
  const project = !global && space?.kind === 'project'
  const writable = project && !space.archived
  const removed = id
    ? info.trash?.[id]
    : global
      ? Object.values(info.trash ?? {}).reduce((a, b) => a + b, 0)
      : 0
  const title = global ? '全部资料' : project ? '项目资料' : '对话附件'
  useEffect(() => {
    if (!global) return
    let valid = true
    setLoading(true)
    api<Doc[]>({ op: 'files' })
      .then((files) => {
        if (valid) {
          setDocs(files)
          report('')
        }
      })
      .catch((e) => {
        if (valid) report(describe(e))
      })
      .finally(() => {
        if (valid) setLoading(false)
      })
    return () => {
      valid = false
    }
  }, [global, info.revision])
  useEffect(() => {
    if (!query.trim()) return
    let valid = true
    const t = setTimeout(
      () =>
        api<Hit[]>({ op: 'search', query, space: id || null })
          .then((rows) => {
            if (valid) found(rows.filter((r) => r.kind === 'file'))
          })
          .catch((e) => {
            if (valid) report(describe(e))
          }),
      150,
    )
    return () => {
      valid = false
      clearTimeout(t)
    }
  }, [query, id, info.revision])
  const all = global ? docs : (thread?.files || []).filter((item) => !project || item.shared)
  const list = all.filter(
    (doc) =>
      (!owned || doc.space === owned) &&
      (!query.trim() ||
        hits.some((h) => h.target === doc.id) ||
        doc.name.toLowerCase().includes(query.trim().toLowerCase())),
  )
  const linked = thread?.messages
    .slice()
    .reverse()
    .flatMap((m) => m.details.citations.map((c) => c.id))
    .find((id) => list.some((doc) => doc.id === id))
  const featured =
    !global && !query.trim()
      ? list.find((d) => d.id === linked && d.summary) || list.find((d) => d.summary)
      : undefined
  const open = (doc: Doc) =>
    panel({
      view: 'file',
      id: doc.id,
      page: query.trim() ? hits.find((h) => h.target === doc.id)?.page : undefined,
    })
  const upload = (files: File[]) =>
    run(async () => {
      const saved = await api<Doc[]>({
        op: 'upload',
        space: id,
        files: await uploads(files.map((file) => ({ file, shared: true }))),
      })
      await refresh()
      search('')
      notice(saved.length > 1 ? '已存到项目资料' : '已保存 ' + saved[0].name)
    })
  const actions = writable && !!all.length && (
    <FileSelect label="上传" kind="upload" onFiles={upload} />
  )
  return (
    <>
      <Header title={title} previous={previous} actions={actions} />
      <div className="panel-scroll stack">
        {all.length > 0 && (
          <SearchField
            value={query}
            onChange={(s) => {
              search(s)
              found([])
            }}
            label="搜索资料名或正文"
          />
        )}
        {global && new Set(all.map((d) => d.space)).size > 1 && (
          <select
            aria-label="按所属项目或对话筛选"
            value={owned}
            onChange={(e) => filter(e.target.value)}
          >
            <option value="">全部项目和对话</option>
            {info.spaces
              .filter((s) => all.some((f) => f.space === s.id))
              .map((s) => (
                <option key={s.id} value={s.id}>
                  {s.title}
                </option>
              ))}
          </select>
        )}
        <Problem text={error || status} />
        {busy && <Busy />}
        {!loading && !all.length && (
          <Empty
            icon={<FolderOpen />}
            title={project ? '把要长期参考的资料放在这里' : '还没有资料'}
          >
            {writable ? (
              <>
                <p className="hint">上传后，提问时会自动参考有关内容。</p>
                <FileSelect label="上传资料" onFiles={upload} kind="upload" />
              </>
            ) : (
              <p className="hint">发送过的附件会显示在这里。</p>
            )}
          </Empty>
        )}
        {featured && (
          <button className="feature" onClick={() => open(featured)}>
            <small>{featured.id === linked ? '最近引用' : '最近的内容'}</small>
            <strong>{featured.name}</strong>
            {info.thumbnails && featured.mime.startsWith('image/') && (
              <Photo id={featured.id} version={featured.version} />
            )}
            <span>{featured.summary}</span>
          </button>
        )}
        {!!list.length && (
          <section>
            {!!featured && list.length > 1 && <h4>其他资料</h4>}
            {list
              .filter((d) => d !== featured)
              .map((doc) => (
                <Row
                  key={doc.id}
                  icon={<DocIcon doc={doc} />}
                  onClick={() => open(doc)}
                  tail={<ChevronRight />}
                >
                  {doc.name}
                  {global && <small>{info.spaces.find((s) => s.id === doc.space)?.title}</small>}
                  {query && (
                    <small>{hits.find((h) => h.target === doc.id)?.excerpt || doc.summary}</small>
                  )}
                </Row>
              ))}
          </section>
        )}
        {!!all.length && !list.length && <p className="hint">没有找到匹配的资料。</p>}
        {!!removed && (
          <Row
            icon={<Trash2 />}
            tail={<ChevronRight />}
            onClick={() => panel({ view: 'trash', space: id })}
          >
            最近删除（{removed}）
          </Row>
        )}
      </div>
    </>
  )
}

function Preview({ value }: { value: Content }) {
  const { document: doc, data, text } = value
  if (data && doc.mime.startsWith('image/'))
    return <img className="preview" src={'data:' + doc.mime + ';base64,' + data} alt={doc.name} />
  if (doc.mime === 'text/markdown' && text) return <Markup text={text} />
  if (text && /\.(csv|tsv)$/i.test(doc.name)) {
    const lines = text.trimEnd().split(/\r?\n/)
    const delimiter = doc.name.toLowerCase().endsWith('tsv') ? '\t' : ','
    if (
      lines.length < 500 &&
      !text.includes('"') &&
      lines.every((s) => s.length < 3000 && s.split(delimiter).length <= 35)
    )
      return (
        <div className="table-scroll">
          <table>
            <tbody>
              {lines.map((line, i) => (
                <tr key={i}>
                  {line
                    .split(delimiter)
                    .map((cell, j) => (i ? <td key={j}>{cell}</td> : <th key={j}>{cell}</th>))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )
  }
  if (text)
    return (
      <pre className="preview-text">
        {text}
        {text.length >= 400000 && '\n…完整内容请下载原件。'}
      </pre>
    )
  if (!doc.size) return <p className="hint">这是一份空文件。</p>
  return <p className="hint">已保存原件。可下载后用本机应用打开。</p>
}

export function FileView({
  visible,
  id,
  version,
  previous,
  initial,
}: {
  id: string
  version?: number
  previous: boolean
  initial: number
  visible: boolean
}) {
  const { space, thread, info, panel, go, update, close, focus, refresh, notice, popPanel, draft } =
    useSession()
  const [value, setValue] = useState<Content>()
  const [page, setPage] = useState(initial)
  const [latest, setLatest] = useState<Doc>()
  const [status, report] = useState('')
  const { busy, error, run, setError } = useAction()
  const [expanded, show] = useState(false)
  const [deleting, remove] = useState<Doc>()
  const [confirm, ask] = useState(false)
  const currentVersion = thread?.files.find((file) => file.id === id)?.version
  const trashed = Object.values(info.trash ?? {}).reduce((n, total) => n + total, 0)
  useEffect(() => {
    if (!visible) return
    let valid = true
    const load = async () => {
      const file = await api<Content>({ op: 'content', id, version })
      const current = !version
        ? file.document
        : thread?.files.find((f) => f.id === id) ||
          (await api<Doc[]>({ op: 'files', space: file.document.space })).find((f) => f.id === id)
      if (valid) {
        report('')
        setValue(file)
        setLatest(current)
      }
    }
    load().catch((e) => {
      if (valid) {
        setValue(undefined)
        setLatest(undefined)
        report(describe(e))
      }
    })
    return () => {
      valid = false
    }
  }, [id, version, visible, currentVersion, trashed])
  const doc = value?.document
  const scope = info.spaces.find((s) => s.id === doc?.space)
  const same = !!scope && scope.id === space?.id
  const writable = scope?.kind === 'project' && !scope.archived
  const old = doc && latest && doc.version !== latest.version
  function save(shared: boolean) {
    if (!doc) return
    void run(async () => {
      const updated = await api<Doc>({ op: 'share', id, shared })
      setValue(
        (prev) => prev && { ...prev, document: { ...prev.document, shared: updated.shared } },
      )
      await refresh()
      notice(shared ? '已存入项目资料' : '已移回对话附件')
    })
  }
  const restore = () =>
    run(async () => {
      if (!latest || !doc) return
      await api({ op: 'restore', id, version: doc.version, base: latest.version })
      await refresh()
      notice('已恢复为新版本，原有版本仍可查看')
      popPanel()
    })
  const revise = (items: File[]) =>
    run(async () => {
      if (!doc) return
      const [file] = await uploads([{ file: items[0], shared: doc.shared }])
      if (file.name !== doc.name) throw new Error('为避免错替，请选择同名文件。')
      const updated = await api<Doc>({ op: 'revise', id, base: doc.version, file })
      setValue(await api<Content>({ op: 'content', id }))
      setLatest(updated)
      await refresh()
      notice('已保存为第 ' + updated.version + ' 版')
    })
  if (deleting) {
    const cancel = () => {
      if (!busy) {
        remove(undefined)
        setError('')
      }
    }
    return (
      <>
        <Header title="删除项目资料" previous />
        <BackStep onBack={cancel} />
        <div className="panel-scroll stack">
          <p className="file-warning">
            将“{deleting.name}”{deleting.version > 1 ? '的全部版本' : ''}移到最近删除？
          </p>
          <p className="hint">
            所有设备同步移除。之后搜索和新回答不再使用这份资料，原始文件和已发送的消息不变。
          </p>
          <Problem text={error} />
          <div className="actions">
            <button className="subtle" disabled={busy} onClick={cancel}>
              取消
            </button>
            <button
              className="danger"
              disabled={busy}
              onClick={() =>
                run(async () => {
                  await api({
                    op: 'delete_file',
                    space: deleting.space,
                    id,
                    base: deleting.version,
                  })
                  if (draft.reference?.id === id) update({ reference: null })
                  await refresh()
                  notice('已移到最近删除')
                  popPanel()
                })
              }
            >
              确认删除
            </button>
          </div>
        </div>
      </>
    )
  }
  return (
    <>
      {confirm && <BackStep onBack={() => ask(false)} />}
      {expanded && <BackStep onBack={() => show(false)} />}
      <Header
        title={doc?.name || '资料'}
        previous={previous}
        actions={
          value && (
            <>
              <Icon label="下载原件" disabled={busy} onClick={() => run(() => download(value))}>
                <Download />
              </Icon>
              {writable && !old && doc?.shared && info.trash && (
                <Icon
                  label="删除资料"
                  disabled={busy}
                  onClick={() => {
                    setError('')
                    remove(doc)
                  }}
                >
                  <Trash2 />
                </Icon>
              )}
            </>
          )
        }
      />
      <div className="panel-scroll stack">
        <Problem text={status || error} />
        {!doc && !status && <Busy />}
        {doc && value && (
          <>
            <div className="meta">
              {scope && !same ? (
                <button className="quiet" onClick={() => go(doc.space)}>
                  {scope.title}
                  <ExternalLink />
                </button>
              ) : (
                <span>{doc.source}</span>
              )}
              <span>{bytes(doc.size)}</span>
              {old && <span>第 {doc.version} 版</span>}
            </div>
            {!old && latest && !scope?.archived && /\.html?$/i.test(doc.name) && (
              <PreviewButton source={{ type: 'document', id, version: doc.version }} />
            )}
            {value.origin && (
              <button className="quiet" onClick={() => go(doc.space, value.origin![0])}>
                回到计算所在的回答
                <ExternalLink />
              </button>
            )}
            {doc.note_from && (
              <button className="quiet" onClick={() => go(doc.space, doc.note_from)}>
                回到原回答 <ExternalLink />
              </button>
            )}
            {value.readable ? (
              <>
                {value.readable[0] && <h3>{value.readable[0]}</h3>}
                {value.readable[1] ? (
                  <p className="page-excerpt">{value.readable[1]}</p>
                ) : (
                  <p className="hint">这份网页没有可直接阅读的正文。</p>
                )}
                <details key={doc.digest}>
                  <summary>查看源代码</summary>
                  <Preview value={value} />
                </details>
              </>
            ) : value.table && value.table.rows.length >= 2 ? (
              <>
                <Measurements key={doc.digest} table={value.table} />
                <details>
                  <summary>查看原表</summary>
                  <Preview value={value} />
                </details>
              </>
            ) : doc.mime === 'application/pdf' ? (
              <Suspense fallback={<Busy />}>
                <Pdf key={doc.digest} value={value} initial={initial} onPage={setPage} />
              </Suspense>
            ) : (
              <Preview value={value} />
            )}
            {writable && !doc.shared && !old && (
              <button className="quiet" disabled={busy} onClick={() => save(true)}>
                <Bookmark />
                存入项目资料
              </button>
            )}
            {old &&
              writable &&
              (confirm ? (
                <div className="stack">
                  <p>将第 {doc.version} 版作为新版本保留。其他资料不受影响。</p>
                  <div className="actions">
                    <button className="subtle" onClick={() => ask(false)}>
                      取消
                    </button>
                    <button className="primary" disabled={busy} onClick={restore}>
                      确认恢复
                    </button>
                  </div>
                </div>
              ) : (
                <button className="quiet" onClick={() => ask(true)}>
                  恢复这个版本
                </button>
              ))}
            {!old && (
              <div className="revision-controls">
                {writable && doc.note_from && (
                  <Row
                    icon={<NotebookPen />}
                    onClick={() =>
                      panel({
                        view: 'note',
                        message: doc.note_from!,
                        space: doc.space,
                        text: value.text,
                        original: doc,
                      })
                    }
                  >
                    修改笔记
                  </Row>
                )}
                <Row
                  icon={<History />}
                  onClick={() => panel({ view: 'history', doc })}
                  tail={<ChevronRight />}
                >
                  来源与历史版本
                </Row>
                {writable && !doc.note_from && (
                  <button className="quiet" onClick={() => show(!expanded)}>
                    {expanded ? '收起' : '管理资料'}
                  </button>
                )}
                {expanded && (
                  <div className="stack">
                    <FileSelect kind="replace" label="上传同名新版本" onFiles={revise} />
                    {doc.shared && doc.source === '对话附件' && (
                      <button className="quiet" onClick={() => save(false)}>
                        仅保留在对话中
                      </button>
                    )}
                  </div>
                )}
              </div>
            )}
          </>
        )}
      </div>
      {same && scope && !scope.archived && doc && (
        <footer className="panel-foot">
          <button
            className="subtle"
            onClick={() => {
              update({
                reference: {
                  id: doc.id,
                  title: doc.name,
                  version: doc.version,
                  url: '',
                  via: [],
                  page: page || null,
                },
              })
              close()
              focus()
            }}
          >
            <CornerUpLeft />
            引用到消息
          </button>
        </footer>
      )}
    </>
  )
}

export function HistoryView({ doc }: { doc: Doc }) {
  const { panel, info } = useSession()
  const [list, setList] = useState<Revision[]>([])
  const [error, report] = useState('')
  useEffect(() => {
    api<Revision[]>({ op: 'versions', id: doc.id })
      .then(setList)
      .catch((e) => report(describe(e)))
  }, [doc.id, info.revision])
  return (
    <>
      <Header title="来源与历史版本" previous />
      <div className="panel-scroll stack">
        <h3>{doc.name}</h3>
        <Problem text={error} />
        {list.map((r, i) => (
          <Row
            key={r.version}
            tail={<ChevronRight />}
            onClick={() => panel({ view: 'file', id: doc.id, version: r.version })}
          >
            第 {r.version} 版{i === 0 ? ' · 当前' : ''}
            <small>
              {r.source} · {date(r.created)}
            </small>
          </Row>
        ))}
      </div>
    </>
  )
}
