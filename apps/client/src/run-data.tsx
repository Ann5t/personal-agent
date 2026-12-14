import { useEffect, useState, type ReactNode } from 'react'
import { api, describe } from './api'
import { bytes, type DeviceRun, type Doc, type InputFile, type NumericTable } from './schema'
import { Busy, Header, Problem, useAction } from './primitives'
import { useSession } from './workspace'
import { Measurements } from './measurements'
import { compare, completeText, Diff, type DiffRow } from './review'
import type { Content } from './schema'
import './run-data.css'

const windowSize = 1024 * 1024
export function useExecutionInput(
  code: string,
  busy: boolean,
  platform?: string,
  toolInput = false,
) {
  const { thread } = useSession()
  const [file, choose] = useState<InputFile>()
  const [word, filter] = useState('')
  const [part, setPart] = useState(false)
  const [start, move] = useState('0')
  const [count, resize] = useState('')
  const mobile = platform === 'android'
  if (mobile && /\b(?:input_file|emit)\b/.test(code))
    return {
      ready: false,
      selector: (
        <Problem text="这段程序需要文件流或生成文件。请在电脑或 Linux 设备上运行，或改用手机支持的按字节计算。" />
      ),
      selection: {},
    }
  if (!toolInput && !/\b(?:input_data|input_file)\b/.test(code))
    return { ready: true, selector: null, selection: {} }
  const all = thread?.files ?? []
  const selected = all.find(
    (f) => f.id === file?.id && f.version === file.version && f.digest === file.digest,
  )
  const files = all.filter(
    (f) => f.id === selected?.id || f.name.toLowerCase().includes(word.trim().toLowerCase()),
  )
  const mustSelect = mobile && !!selected && selected.size > windowSize
  const offset = Number(start)
  const length = Number(count)
  const rangeOK =
    !!selected &&
    /^\d+$/.test(start) &&
    /^\d+$/.test(count) &&
    length >= 1 &&
    length <= windowSize &&
    offset <= selected.size - length
  const ready = !!selected && (part ? rangeOK : !mustSelect)
  const window = part && rangeOK ? { offset, length } : undefined
  const selector = (
    <div className="run-input">
      {all.length > 8 && (
        <input
          aria-label="查找数据文件"
          placeholder="按文件名查找"
          type="search"
          value={word}
          disabled={busy}
          onChange={(e) => filter(e.target.value)}
        />
      )}
      {!all.length ? (
        <p>请先在对话或项目中添加文件。可以使用任意格式的原件。</p>
      ) : (
        <>
          <label>
            {toolInput ? '发送给工具的文件' : '计算用的数据'}
            <select
              value={selected?.id ?? ''}
              disabled={busy}
              onChange={(e) => {
                const entry = files.find((f) => f.id === e.target.value)
                setPart(false)
                move('0')
                resize(String(Math.min(windowSize, entry?.size || 0)))
                if (!entry) {
                  choose(undefined)
                  return
                }
                const { id, name, size, version, digest } = entry
                choose({ id, name, size, version, digest })
              }}
            >
              <option value="">{files.length ? '选择一份资料' : '没有匹配的资料'}</option>
              {files.map((f) => (
                <option key={f.id} value={f.id}>
                  {f.name} · 第 {f.version} 版 · {bytes(f.size)}
                  {f.space !== thread?.space.id ? ' · 项目资料' : ''}
                </option>
              ))}
            </select>
          </label>
          {file && !selected && <Problem text="这份资料已更新或移出，请重新选择。" />}
          {!!selected?.size && (
            <label className="run-window">
              <input
                type="checkbox"
                checked={part}
                disabled={busy}
                onChange={(e) => setPart(e.target.checked)}
              />
              只发送指定片段
            </label>
          )}
          {selected && part && (
            <>
              <div className="run-offset">
                <label>
                  起点（从 0 开始）
                  <input
                    inputMode="numeric"
                    disabled={busy}
                    value={start}
                    onChange={(e) => move(e.target.value)}
                  />
                </label>
                <label>
                  字节数
                  <input
                    inputMode="numeric"
                    disabled={busy}
                    value={count}
                    onChange={(e) => resize(e.target.value)}
                  />
                </label>
              </div>
              {!rangeOK && (
                <Problem
                  text={
                    '请在文件的 ' +
                    selected.size +
                    ' 字节内选择，单段最多 ' +
                    windowSize +
                    ' 字节。'
                  }
                />
              )}
            </>
          )}
          {mustSelect && !part ? (
            <p className="hint">
              手机隔离计算每次可读 1 MiB。请选一段数据，需要读整份可选择电脑或 Linux 设备。
            </p>
          ) : selected ? (
            <p className="hint">
              仅发送{toolInput ? '' : '代码和'}「{selected.name}」第 {selected.version} 版
              {window ? '从偏移 ' + offset + ' 起的 ' + length + ' 字节' : '的完整副本'}
              。输出可能包含文件内容。
            </p>
          ) : (
            <p className="hint">
              {toolInput
                ? '程序可读取所选内容的副本 input.bin。'
                : '仅向这台设备发送你选中的文件内容和代码。'}
            </p>
          )}
          {selected && selected.size > 32 * windowSize && !part && /\binput_data\b/.test(code) && (
            <p className="hint">
              程序会一次读入全部数据，可能耗尽内存。可要求助手改用 input_file 分段处理。
            </p>
          )}
        </>
      )}
    </div>
  )
  return { selector, ready, selection: ready ? { input: { ...file, window } } : {} }
}

type Preview = {
  table: NumericTable | null
  saved: Doc | null
  target: Doc | null
  replacement: string | null
}

export function useResult(item?: DeviceRun) {
  const { thread } = useSession()
  const source = thread?.files.find((file) => file.id === item?.ticket.input?.id)
  const [data, set] = useState<{ id: string; view?: Preview; error?: string }>()
  const id = item?.stage === 'completed' && item.output.trim() ? item.ticket.id : undefined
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
  }, [id, token, source?.version, source?.shared])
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
  const { space, panel, refresh, notice, offline } = useSession()
  const { run, busy, error, setError } = useAction()
  const [mode, select] = useState<'new' | number | null>(null)
  const [copy, save] = useState<Doc>()
  const doc = copy || view.saved
  const input = item.ticket.input
  // The result preview can arrive before the long poll carrying the new
  // project version. Missing that update must never default to a new copy.
  const target = view.target
  const stale = typeof mode === 'number' && target?.version !== mode
  const changed = target && target.version !== input?.version
  const store = (base: number | null) =>
    run(async () => {
      try {
        const file = await api<Doc>({
          op: 'keep_result',
          id: item.ticket.id,
          fingerprint: item.fingerprint,
          base,
        })
        save(file)
        select(null)
        notice(base ? '已保存为第 ' + file.version + ' 版' : '已存入项目资料')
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
          onClick={() => (target ? select('new') : store(null))}
        >
          {busy ? <Busy /> : '存入项目资料'}
        </button>
      ) : (
        <>
          {target && !stale ? (
            <label>
              保存方式
              <select
                value={mode === 'new' ? 'new' : 'revise'}
                disabled={busy}
                onChange={(e) => select(e.target.value === 'revise' ? target.version : 'new')}
              >
                <option value="new">另存一份，保留原件</option>
                <option value="revise">作为「{target.name}」的新版本</option>
              </select>
            </label>
          ) : (
            input && <p className="hint">原资料已变化，请重新选择保存方式。</p>
          )}
          {target && !stale && typeof mode === 'number' && (
            <p className="hint">
              {changed
                ? '运行时用的是第 ' + input?.version + ' 版。请先核对当前第 ' + mode + ' 版。'
                : '将更新「' + target.name + '」，第 ' + mode + ' 版仍可查看和恢复。'}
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
              disabled={busy || offline || stale}
              onClick={() =>
                typeof mode === 'number' && changed
                  ? panel({ view: 'reviewResult', id: item.ticket.id, base: mode })
                  : store(typeof mode === 'number' ? mode : null)
              }
            >
              {busy ? (
                <Busy />
              ) : stale ? (
                '资料已变化'
              ) : changed && typeof mode === 'number' ? (
                '核对变化'
              ) : target ? (
                '保存'
              ) : (
                '另存一份'
              )}
            </button>
          </div>
        </>
      )}
    </footer>
  )
}

export function ResultReview({ id, base }: { id: string; base: number }) {
  const { thread, panel, offline, back, refresh, notice } = useSession()
  const item = thread?.runs?.find((run) => run.ticket.id === id)
  const { view, error } = useResult(item)
  const current = view?.target
  const data = view?.replacement
  const { busy, run, error: problem } = useAction()
  const [diff, show] = useState<DiffRow[] | null>()
  const [fault, report] = useState('')
  const target =
    current &&
    current.version === base &&
    !thread?.files.some((f) => f.id === current.id && (!f.shared || f.version > base))
      ? current
      : null
  useEffect(() => {
    if (!target || !data) return
    const abort = new AbortController()
    api<Content>({ op: 'content', id: target.id, version: base }, abort.signal)
      .then(async (c) => (completeText(c) ? await compare(c.text, data) : null))
      .then((rows) => {
        if (!abort.signal.aborted) show(rows)
      })
      .catch((e) => {
        if (!abort.signal.aborted) report(describe(e))
      })
    return () => abort.abort()
  }, [base, target?.id, data])
  return (
    <>
      <Header title="核对变化" previous />
      <div className="panel-scroll stack">
        <Problem text={error || fault || problem} />
        {!view && !error && <Busy />}
        {view && !target && (
          <p role="status">
            {view.saved ? '已在另一端保存，请返回查看。' : '资料又有变化，请返回重新核对。'}
          </p>
        )}
        {item && target && (
          <>
            <section className="change-heading">
              <h3>{target.name}</h3>
              <p>
                运行结果基于第 {item.ticket.input?.version} 版。下方与当前第 {base} 版比较。
              </p>
              <button
                className="quiet"
                onClick={() => panel({ view: 'file', id: target.id, version: base })}
              >
                打开第 {base} 版
              </button>
            </section>
            {diff && <Diff rows={diff} />}
            {diff === null && (
              <>
                <p>无法完整比较，请分别核对当前文件和下方结果。</p>
                <pre className="review-code">{data}</pre>
              </>
            )}
            <p className="hint">采用后，整份运行结果将保存为第 {base + 1} 版。历史版本仍可恢复。</p>
          </>
        )}
      </div>
      <footer className="panel-foot">
        <button className="subtle" onClick={back}>
          暂不采用
        </button>
        {item && target && (
          <button
            className="primary"
            disabled={busy || offline || diff === undefined || !!fault}
            onClick={() =>
              run(async () => {
                const doc = await api<Doc>({
                  op: 'keep_result',
                  id,
                  fingerprint: item.fingerprint,
                  base,
                })
                await refresh()
                back()
                notice('已保存为第 ' + doc.version + ' 版')
              })
            }
          >
            采用结果
          </button>
        )}
      </footer>
    </>
  )
}
