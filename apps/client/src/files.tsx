import { useProjectUploads } from './project-uploads'
import { FolderInput } from './folder-input'
import { useEffect, useState } from 'react'
import {
  Bookmark,
  ChevronRight,
  Download,
  Trash2,
  FileText,
  FolderOpen,
  History,
  NotebookPen,
  Headphones,
  Film,
  CornerUpLeft,
  FileSpreadsheet,
  File,
  ExternalLink,
} from 'lucide-react'
import { useSession } from './workspace'
import { PreviewButton } from './preview'
import { archive, Container, LongText } from './inspect'
import { Media, RawFile } from './media'
import { Photo } from './photos'
import { api, describe, download, uploads, original } from './api'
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
import { LiteralMath } from './math'
import { Markup } from './markup'
import { FileSelect } from './file-select'
import { Pdf } from './pdf-view'

const originLabels: Record<Doc['origin'], string> = {
  attachment: '对话附件',
  upload: '直接上传',
  note: '项目笔记',
  answer: '助手生成',
  device: '设备结果',
  notice: '助手消息',
  saved: '另存的副本',
}

function DocIcon({ doc }: { doc: Doc }) {
  if (archive(doc)) return <FolderOpen />
  if (doc.mime.startsWith('image/')) return <Photo id={doc.id} version={doc.version} />
  if (doc.mime.startsWith('audio/')) return <Headphones />
  if (doc.mime.startsWith('video/')) return <Film />
  if (/\.(csv|tsv)$/i.test(doc.name)) return <FileSpreadsheet />
  return doc.mime.startsWith('text') || doc.mime === 'application/pdf' ? <FileText /> : <File />
}

export function Files({ global, previous }: { global: boolean; previous: boolean }) {
  const { space, info, thread, panel } = useSession()
  const [query, search] = useState('')
  const [owned, filter] = useState('')
  const [origin, changeOrigin] = useState('')
  const [docs, setDocs] = useState<Doc[]>([])
  const [hits, found] = useState(new Map<string, Hit>())
  const [looking, look] = useState(false)
  const [limit, show] = useState(40)
  const [more, hasMore] = useState(false)
  const [status, report] = useState('')
  const [loading, setLoading] = useState(false)
  const id = global ? undefined : space?.id
  const project = !global && space?.kind === 'project'
  const writable = project && !space.archived
  const removed = id
    ? info.trash[id]
    : global
      ? Object.values(info.trash).reduce((a, b) => a + b, 0)
      : 0
  const parent = global ? undefined : info.spaces.find((s) => s.id === space?.parent && !s.archived)
  const title = global ? '全部资料' : project ? '项目资料' : parent ? '附件与项目资料' : '对话附件'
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
    if (!query.trim()) {
      hasMore(false)
      look(false)
      return
    }
    const controller = new AbortController()
    const { signal } = controller
    // General history search returns a short preview of each kind. In the
    // library, keep paging through just the file matches.
    const lookup = async (space: string | null) => {
      const results: Hit[] = []
      while (results.length <= limit) {
        const page = await api<Hit[]>(
          { op: 'search', category: 'file', query, space, offset: results.length },
          signal,
        )
        results.push(...page.slice(0, 30))
        if (signal.aborted || page.length <= 30) break
      }
      return results
    }
    look(true)
    const t = setTimeout(
      () =>
        Promise.all([id || null, ...(parent ? [parent.id] : [])].map(lookup))
          .then((rows) => {
            if (signal.aborted) return
            found(new Map(rows.flat().map((h) => [h.target, h])))
            hasMore(rows.some((group) => group.length > limit))
            report('')
          })
          .catch((e) => {
            if (!signal.aborted) report(describe(e))
          })
          .finally(() => {
            if (!signal.aborted) look(false)
          }),
      150,
    )
    return () => {
      controller.abort()
      clearTimeout(t)
    }
  }, [query, id, info.revision, parent?.id, limit])
  const available = global ? docs : thread?.files || []
  const inProject = available.filter((item) => !project || item.shared)
  const attachments = project && available.length > inProject.length
  const origins = new Set(inProject.map((d) => d.origin))
  const bySource = origins.size > 1 || attachments
  const byOwner = (global || !!parent) && new Set(available.map((d) => d.space)).size > 1
  const scope = byOwner && available.some((d) => d.space === owned) ? owned : ''
  const selectedOrigin =
    origin === 'private' && attachments
      ? origin
      : origins.size > 1 && origins.has(origin as Doc['origin'])
        ? origin
        : ''
  const all = selectedOrigin === 'private' ? available.filter((d) => !d.shared) : inProject
  const list = all.filter(
    (doc) =>
      (!scope || doc.space === scope) &&
      (!selectedOrigin || selectedOrigin === 'private' || doc.origin === selectedOrigin) &&
      (!query.trim() ||
        hits.get(doc.id)?.version === doc.version ||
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
      page:
        query.trim() && hits.get(doc.id)?.version === doc.version
          ? hits.get(doc.id)?.page
          : undefined,
    })
  const queue = useProjectUploads(project ? id : undefined)
  const upload = (files: File[]) => {
    search('')
    changeOrigin('')
    queue.start(files)
  }
  const actions = writable && !queue.status && (
    <>
      <FolderInput space={space} />
      {!!all.length && <FileSelect label="上传" kind="upload" onFiles={upload} />}
    </>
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
              show(40)
              hasMore(false)
              found(new Map())
            }}
            label="搜索资料名或正文"
          />
        )}
        {(byOwner || bySource) && (
          <div className="material-filters">
            {byOwner && (
              <select
                aria-label="按所属项目或对话筛选"
                value={scope}
                onChange={(e) => filter(e.target.value)}
              >
                <option value="">{global ? '全部项目和对话' : '全部附件和资料'}</option>
                {info.spaces
                  .filter((s) => all.some((f) => f.space === s.id))
                  .map((s) => (
                    <option key={s.id} value={s.id}>
                      {s.title}
                    </option>
                  ))}
              </select>
            )}
            {bySource && (
              <select
                aria-label="按资料来源筛选"
                value={selectedOrigin}
                onChange={(e) => changeOrigin(e.target.value)}
              >
                <option value="">{project ? '全部项目资料' : '全部来源'}</option>
                {origins.size > 1 &&
                  Object.entries(originLabels)
                    .filter(([key]) => origins.has(key as Doc['origin']))
                    .map(([key, label]) => (
                      <option key={key} value={key}>
                        {label}
                      </option>
                    ))}
                {attachments && <option value="private">仅在对话中的附件</option>}
              </select>
            )}
          </div>
        )}
        <Problem text={status} />
        {queue.status}
        {!loading && !queue.status && !all.length && (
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
            <small>
              {parent && featured.space === parent.id
                ? '项目资料 · ' + parent.title
                : featured.id === linked
                  ? '最近引用'
                  : '最近的内容'}
            </small>
            <strong>{featured.name}</strong>
            {featured.mime.startsWith('image/') && (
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
              .slice(0, limit)
              .map((doc) => (
                <Row
                  key={doc.id}
                  icon={<DocIcon doc={doc} />}
                  onClick={() => open(doc)}
                  tail={<ChevronRight />}
                >
                  {doc.name}
                  {(global || (parent && doc.space === parent.id)) && (
                    <small>{info.spaces.find((s) => s.id === doc.space)?.title}</small>
                  )}
                  {query && (
                    <small>
                      {hits.get(doc.id)?.version === doc.version
                        ? hits.get(doc.id)?.excerpt
                        : doc.summary}
                    </small>
                  )}
                </Row>
              ))}
          </section>
        )}
        {looking ? (
          <Busy />
        ) : list.length - (featured ? 1 : 0) > limit || more ? (
          <button className="quiet" onClick={() => show((n) => n + 40)}>
            查看更多资料
          </button>
        ) : (
          !!all.length && !list.length && !status && <p className="hint">没有找到匹配的资料。</p>
        )}
        {project && !query && !!inProject.length && (
          <Row
            icon={<Download />}
            tail={<ChevronRight />}
            onClick={() => panel({ view: 'exportConversation', item: space })}
          >
            资料位置与导出
          </Row>
        )}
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

export function OriginalImage({ doc }: { doc: Doc }) {
  const [url, show] = useState<string>()
  useEffect(() => {
    const stop = new AbortController()
    let address: string | undefined
    void original(doc, undefined, stop.signal)
      .then((r) => r.blob())
      .then((data) => {
        if (!stop.signal.aborted) {
          address = URL.createObjectURL(data.slice(0, data.size, doc.mime))
          show(address)
        }
      })
      .catch(() => {
        if (!stop.signal.aborted) show('')
      })
    return () => {
      stop.abort()
      if (address) URL.revokeObjectURL(address)
    }
  }, [doc])
  if (url === undefined) return <Busy />
  return url ? (
    <img className="preview" src={url} alt={doc.name} onError={() => show('')} />
  ) : (
    <p className="hint">预览不可用，仍可下载原件。</p>
  )
}

function Preview({ value, second }: { value: Content; second?: number }) {
  const { document: doc, data, text } = value
  if (/^(video|audio)\//.test(doc.mime)) return <Media key={doc.digest} doc={doc} second={second} />
  if (value.chunked && doc.mime.startsWith('image/'))
    return <OriginalImage key={doc.digest} doc={doc} />
  if (archive(doc)) return null
  if (text && text.length >= 90000) return <LongText key={doc.digest} doc={doc} />
  if (text && /\.tex$/i.test(doc.name)) return <LiteralMath text={text} />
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
  if (text) return <pre className="preview-text">{text}</pre>
  if (!doc.size) return <p className="hint">这是一份空文件。</p>
  return <RawFile key={doc.digest} doc={doc} />
}

export function FileView({
  visible,
  id,
  version,
  previous,
  initial,
  second,
}: {
  id: string
  second?: number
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
  const [progress, setProgress] = useState('')
  const { busy, error, run, setError } = useAction()
  const [expanded, show] = useState(false)
  const [deleting, remove] = useState<Doc>()
  const [confirm, ask] = useState(false)
  const currentVersion = thread?.files.find((file) => file.id === id)?.version
  const trashed = Object.values(info.trash).reduce((n, total) => n + total, 0)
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
      if (items[0]?.name !== doc.name) throw new Error('为避免错替，请选择同名文件。')
      setProgress('')
      const [file] = await uploads(
        [{ file: items[0], shared: doc.shared }],
        true,
        setProgress,
      ).finally(() => setProgress(''))
      const updated = await api<Doc>({ op: 'revise', id, base: doc.version, file })
      setValue(await api<Content>({ op: 'content', id }))
      setLatest(updated)
      await refresh()
      notice('已保存为第 ' + updated.version + ' 版')
    })
  const copy = doc && (
    <button
      className="quiet"
      disabled={busy}
      onClick={() => panel({ view: 'copyFile', file: doc })}
    >
      <Bookmark />
      另存到项目
    </button>
  )
  if (deleting) {
    const cancel = () => {
      if (!busy) {
        remove(undefined)
        setError('')
      }
    }
    return (
      <>
        <Header title={deleting.shared ? '删除项目资料' : '删除附件'} previous />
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
                  update({ references: draft.references.filter((f) => f.id !== id) })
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
              {scope && !scope.archived && !old && doc && (
                <Icon
                  label={doc.shared ? '删除资料' : '删除附件'}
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
        {busy && progress && (
          <p className="hint" role="status">
            {progress}
          </p>
        )}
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
                  <Preview value={value} second={second} />
                </details>
              </>
            ) : value.table && value.table.rows.length >= 2 ? (
              <>
                <Measurements key={doc.digest} table={value.table} />
                <details>
                  <summary>查看原表</summary>
                  <Preview value={value} second={second} />
                </details>
              </>
            ) : doc.mime === 'application/pdf' ? (
              <Pdf
                key={'pages:' + doc.id + ':' + doc.version}
                value={value}
                initial={initial}
                onPage={setPage}
              />
            ) : (
              <Preview value={value} second={second} />
            )}
            <Container
              key={'members:' + doc.id + ':' + doc.version}
              doc={doc}
              allowPreview={!!(!old && latest && !scope?.archived)}
            />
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
            {(!writable || old || doc.note_from) && copy}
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
                    {copy}
                    {doc.shared && doc.origin === 'attachment' && (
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
      {(same || (doc?.shared && space?.parent === doc.space)) &&
        !space?.archived &&
        scope &&
        !scope.archived &&
        doc && (
          <footer className="panel-foot">
            <button
              className="subtle"
              onClick={() => {
                update({
                  references: [
                    ...draft.references.filter((r) => r.id !== id || r.version !== doc.version),
                    {
                      id: doc.id,
                      title: doc.name,
                      version: doc.version,
                      url: '',
                      via: [],
                      page: page || null,
                    },
                  ],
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
