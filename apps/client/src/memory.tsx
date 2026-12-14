import { useEffect, useState } from 'react'
import { ArrowUpRight, Bookmark, ChevronRight } from 'lucide-react'
import { api, describe } from './api'
import { useSession } from './workspace'
import { date, type Message } from './schema'
import { Busy, Header, Problem, Row, SearchField, useAction } from './primitives'
import './memory.css'

type Saved = {
  space: string
  title: string
  message: string
  body: string
  personal: boolean
  revision: number
  updated: number
  automatic: boolean
  paused: boolean
  included: boolean
}
type Page = { items: Saved[]; paused: boolean; more: boolean; local: boolean }

export function MemoryAction({ message: m }: { message: Message }) {
  const { panel } = useSession()
  if (m.phase !== 'complete' || !m.body) return null
  return (
    <Row
      icon={<Bookmark />}
      onClick={() => panel({ view: 'remember', space: m.space, source: m.id, seed: m.body })}
    >
      记住或修改
    </Row>
  )
}

export function MemoryList({ space, visible }: { space?: string; visible: boolean }) {
  const { info, panel, refresh, notice } = useSession()
  const item = info.spaces.find((s) => s.id === space)
  const [term, setTerm] = useState('')
  const [offset, setOffset] = useState(0)
  const [data, set] = useState<Page>()
  const [loadError, fail] = useState('')
  const [version, bump] = useState(0)
  const { busy, run, error } = useAction()
  useEffect(() => {
    if (!visible) return
    const ac = new AbortController()
    const timer = window.setTimeout(
      () => {
        api<Page>({ op: 'memories', space, term, offset }, ac.signal).then(
          (result) => {
            if (ac.signal.aborted) return
            if (!result.items.length && offset) {
              setOffset(0)
              return
            }
            set(result)
            fail('')
          },
          (e) => {
            if (!ac.signal.aborted) fail(describe(e))
          },
        )
      },
      term ? 170 : 0,
    )
    return () => {
      ac.abort()
      clearTimeout(timer)
    }
  }, [visible, space, offset, term, version])
  return (
    <>
      <Header
        previous
        title={space ? (item?.kind === 'project' ? '项目记忆' : '对话记忆') : '管理记忆'}
      />
      <div className="panel-scroll stack">
        {space && data && (
          <label className="check memory-check">
            <input
              type="checkbox"
              checked={!data.paused}
              disabled={busy}
              onChange={() =>
                run(async () => {
                  await api({ op: 'pause_memory', space, pause: !data.paused })
                  bump((v) => v + 1)
                  await refresh()
                  notice(data.paused ? '已启用记忆' : '已暂停自动记忆')
                })
              }
            />
            在此处自动记住和使用
          </label>
        )}
        <p className="hint">
          {space
            ? '明确说“请记住”可保存简短要求，也可在消息选项里手动记录。暂停后仍保留原对话。'
            : '在这里查看各个对话保存的内容。项目间不会自动共享。'}
        </p>
        <SearchField
          label="搜索记忆"
          value={term}
          onChange={(t) => {
            setTerm(t)
            setOffset(0)
          }}
        />
        <Problem text={loadError || error} />
        {!data && !loadError && <Busy />}
        {data && !data.items.length && <p>{term ? '没有匹配的记忆。' : '还没有保存记忆。'}</p>}
        <section>
          {data?.items.map((m) => (
            <Row
              key={m.message}
              tail={<ChevronRight />}
              onClick={() => panel({ view: 'remember', space: m.space, source: m.message })}
            >
              <span className="memory-line">{m.body}</span>
              <small>
                {!space && m.title + ' · '}
                {m.paused
                  ? '已暂停'
                  : m.personal
                    ? !m.included || !data.local
                      ? '本机关联未启用'
                      : '仅本机关联'
                    : '仅此对话'}{' '}
                · {date(m.updated)}
              </small>
            </Row>
          ))}
        </section>
        {offset > 0 && (
          <button className="quiet" onClick={() => setOffset(offset - 50)}>
            上一页
          </button>
        )}
        {data?.more && (
          <button className="quiet" onClick={() => setOffset(offset + 50)}>
            下一页
          </button>
        )}
      </div>
    </>
  )
}

export function Remember({
  space,
  source,
  seed,
}: {
  space: string
  source: string
  seed?: string
}) {
  const { back, go, notice, refresh, info } = useSession()
  const { busy, error, run } = useAction()
  const [data, set] = useState<Page>()
  const [loadError, fail] = useState('')
  const [body, edit] = useState('')
  const [personal, scope] = useState(false)
  const [removing, forget] = useState(false)
  const entry = data?.items[0]
  const existing = !!entry?.body
  const here = info.spaces.find((s) => s.id === space)
  const long = !!seed && Array.from(seed).length > 600
  useEffect(() => {
    const ac = new AbortController()
    api<Page>({ op: 'memories', space, source }, ac.signal).then(
      (result) => {
        if (ac.signal.aborted) return
        const current = result.items[0]
        set(result)
        edit(current?.body || (!long && seed) || '')
        scope(!!current?.body && current.personal)
      },
      (e) => {
        if (!ac.signal.aborted) fail(describe(e))
      },
    )
    return () => ac.abort()
  }, [source, space, long, seed])
  const save = () =>
    run(async () => {
      await api({
        op: 'remember',
        input: {
          message: source,
          body: removing ? '' : body.trim(),
          personal: !removing && personal,
          revision: entry?.revision || 0,
        },
      })
      await refresh()
      back()
      notice(removing ? '已忘记，原消息仍保留' : '记忆已保存')
    })
  return (
    <>
      <Header
        title={removing ? '忘记这条内容？' : existing ? '修改记忆' : '记住这条内容'}
        previous
      />
      <div className="panel-scroll stack revise">
        <Problem text={loadError || error} />
        {!data && !loadError && <Busy />}
        {data && (
          <>
            <Row icon={<ArrowUpRight />} onClick={() => go(space, source)}>
              查看原消息<small>{here?.title}</small>
            </Row>
            {removing ? (
              <p>这条记忆将从所有设备移除。原消息和已经发出的回答会保留。</p>
            ) : (
              <>
                <label>
                  记住什么？
                  <textarea
                    rows={5}
                    value={body}
                    disabled={busy}
                    onChange={(e) => edit(e.target.value)}
                    placeholder={long ? '原文较长，写下想保留的重点。' : '写下想保留的内容'}
                  />
                  <small className="hint">{Array.from(body).length} / 600</small>
                </label>
                <label className="check memory-check">
                  <input
                    type="checkbox"
                    checked={personal}
                    disabled={busy}
                    onChange={(e) => scope(e.target.checked)}
                  />
                  仅用于助手在本机找关联
                </label>
                <p className="hint">
                  {data.paused
                    ? '此处已暂停自动记忆。重新启用前不会使用这条内容。'
                    : personal
                      ? !data.local ||
                        entry?.included === false ||
                        info.inbox?.excluded.includes(space) ||
                        info.inbox?.excluded.includes(here?.parent || '')
                        ? '目前未启用此处的本机关联。这条记忆只保存，不参与回答。'
                        : '仅在允许的对话之间查找联系。备注不会发给模型或搜索服务，原消息仍留在对话中。'
                      : '仅在当前对话中供所选模型参考。不会作为指令或操作授权。'}
                </p>
                {existing && (
                  <button
                    className="quiet forget-memory"
                    disabled={busy}
                    onClick={() => forget(true)}
                  >
                    忘记这条内容
                  </button>
                )}
              </>
            )}
          </>
        )}
      </div>
      {data && (
        <footer className="panel-foot">
          <button
            className="subtle"
            disabled={busy}
            onClick={() => (removing ? forget(false) : back())}
          >
            取消
          </button>
          <button
            className={removing ? 'primary forget-confirm' : 'primary'}
            onClick={save}
            disabled={busy || (!removing && (!body.trim() || Array.from(body.trim()).length > 600))}
          >
            {removing ? '确认忘记' : '保存记忆'}
          </button>
        </footer>
      )}
    </>
  )
}
