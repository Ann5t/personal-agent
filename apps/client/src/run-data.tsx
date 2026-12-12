import { useEffect, useState, type ReactNode } from 'react'
import { api, describe } from './api'
import { bytes, type DeviceRun, type Doc, type InputFile, type NumericTable } from './schema'
import { Busy, Problem, useAction } from './primitives'
import { useSession } from './workspace'
import { Measurements } from './measurements'
import './run-data.css'

const supported = (f: Doc) =>
  /\.(csv|txt|tsv|md|json|log)$/i.test(f.name) &&
  f.mime.startsWith('text/') &&
  f.size > 0 &&
  f.size <= 1024 * 1024
export function useExecutionInput(code: string, busy: boolean) {
  const { thread, info } = useSession()
  const [file, choose] = useState<InputFile>()
  const [word, filter] = useState('')
  if (!/\binput_data\b/.test(code)) return { ready: true, selector: null, selection: {} }
  if (!info.data_runs)
    return {
      ready: false,
      selector: <Problem text="请先更新主服务，才能把一份资料交给电脑计算。" />,
      selection: {},
    }
  const all = thread?.files.filter(supported) ?? []
  const selected = all.find(
    (f) => f.id === file?.id && f.digest === file.digest && f.version === file.version,
  )
  const search = word.trim().toLowerCase()
  const files = all.filter((f) => f.id === selected?.id || f.name.toLowerCase().includes(search))
  const selector = (
    <div className="run-input">
      {all.length > 8 && (
        <input
          aria-label="查找数据文件"
          placeholder="按文件名查找"
          type="search"
          disabled={busy}
          value={word}
          onChange={(e) => filter(e.target.value)}
        />
      )}
      {all.length === 0 ? (
        <p>
          这次计算需要数据。请先在聊天里添加附件，或在项目资料里上传一份 1 MB 内的
          CSV、TSV、JSON、TXT、MD 或 LOG 文本。
        </p>
      ) : (
        <>
          <label>
            计算用的数据
            <select
              disabled={busy}
              value={selected?.id ?? ''}
              onChange={(e) => {
                const found = files.find((f) => f.id === e.target.value)
                if (!found) {
                  choose(undefined)
                  return
                }
                const { id, name, size, version, digest } = found
                choose({ id, name, size, version, digest })
              }}
            >
              <option value="">{files.length ? '选择一份资料' : '没有匹配的资料'}</option>
              {files.map((f) => (
                <option key={f.id} value={f.id}>
                  {f.name} · 第 {f.version} 版 · {bytes(f.size)}
                </option>
              ))}
            </select>
          </label>
          {file && !selected && <Problem text="这份资料已更新，请重新选择。" />}
          <p className="hint">
            {selected
              ? '只发送「' +
                selected.name +
                '」第 ' +
                selected.version +
                ' 版的副本和代码。输出可能包含文件内容。'
              : '可选择本对话或项目中 1 MB 内的表格和文本。'}
          </p>
        </>
      )}
    </div>
  )
  return { selector, ready: !!selected, selection: selected ? { input: file } : {} }
}

type Preview = { table: NumericTable | null; saved: Doc | null; may_revise: boolean }

export function useResult(item?: DeviceRun) {
  const { info } = useSession()
  const [data, set] = useState<{ id: string; view?: Preview; error?: string }>()
  const id =
    info.data_runs && item?.stage === 'completed' && item.output.trim() ? item.ticket.id : undefined
  const [token, reload] = useState(0)
  useEffect(() => {
    if (!id) return
    const abort = new AbortController()
    api<Preview>({ op: 'preview_result', id }, abort.signal)
      .then((view) => {
        if (!abort.signal.aborted) set({ id, view })
      })
      .catch((error) => {
        if (!abort.signal.aborted) set({ id, error: describe(error) })
      })
    return () => abort.abort()
  }, [id, token])
  const page = data && data.id === id ? data : undefined
  return { view: page?.view, error: page?.error, refresh: () => reload((c) => c + 1) }
}
export function Output({ table, children }: { table?: NumericTable | null; children: ReactNode }) {
  if (!table || table.rows.length < 2) return <>{children}</>
  return (
    <>
      <Measurements table={table} />
      <details>
        <summary>原始输出</summary>
        {children}
      </details>
    </>
  )
}
export function SaveResult({
  item,
  view,
  load,
}: {
  item: DeviceRun
  view: Preview
  load: () => void
}) {
  const { space, thread, panel, refresh, notice, offline } = useSession()
  const { run, busy, error, setError } = useAction()
  const [mode, select] = useState<'new' | 'revise' | null>(null)
  const [copy, save] = useState<Doc>()
  const doc = copy || view.saved
  const input = item.ticket.input
  const current = thread?.files.find((f) => f.id === input?.id)
  const same =
    !!input &&
    current?.version === input.version &&
    current?.digest === input.digest &&
    current.shared
  const canRevise = view.may_revise && same
  const store = (revise: boolean) =>
    run(async () => {
      try {
        const file = await api<Doc>({
          op: 'keep_result',
          id: item.ticket.id,
          fingerprint: item.fingerprint,
          revise,
        })
        save(file)
        select(null)
        notice(revise ? '已保存为第 ' + file.version + ' 版' : '已存入项目资料')
        await refresh()
      } catch (e) {
        select('new')
        load()
        throw e
      }
    })
  if (!space || space.kind !== 'project' || space.archived) return null
  return (
    <footer className="panel-foot run-save">
      <Problem text={error} />
      {doc ? (
        <button
          className="subtle"
          onClick={() => panel({ view: 'file', id: doc.id, version: doc.version })}
        >
          打开已存资料
        </button>
      ) : mode === null ? (
        <button
          className="primary"
          disabled={busy || offline}
          onClick={() => (canRevise ? select('new') : store(false))}
        >
          {busy ? <Busy /> : '存入项目资料'}
        </button>
      ) : (
        <>
          {canRevise ? (
            <label>
              保存方式
              <select
                value={mode}
                disabled={busy}
                onChange={(e) => select(e.target.value === 'revise' ? 'revise' : 'new')}
              >
                <option value="new">另存一份，保留原件</option>
                <option value="revise">作为「{input.name}」的新版本</option>
              </select>
            </label>
          ) : (
            !same && input && <p className="hint">原资料已变化。另存一份会保留当前版本。</p>
          )}
          {canRevise && mode === 'revise' && (
            <p className="hint">
              将更新「{input.name}」，第 {input.version} 版仍可查看和恢复。
            </p>
          )}
          <div className="actions">
            <button
              className="quiet"
              disabled={busy}
              onClick={() => {
                select(null)
                setError('')
              }}
            >
              取消
            </button>
            <button
              className="primary"
              disabled={busy || offline}
              onClick={() => store(canRevise && mode === 'revise')}
            >
              {busy ? <Busy /> : canRevise ? '保存' : '另存一份'}
            </button>
          </div>
        </>
      )}
    </footer>
  )
}
