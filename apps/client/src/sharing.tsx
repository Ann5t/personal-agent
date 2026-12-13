import { useRef, useState, type RefObject } from 'react'
import type { IncomingShare } from './api'
import { date } from './schema'
import { Busy, Problem, Sheet, useAction } from './primitives'
import { useSession } from './workspace'
import './sharing.css'

function lastChange(time: number) {
  const local = new Date(time)
  return local.toDateString() === new Date().toDateString()
    ? local.toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit', hour12: false })
    : date(time)
}

export function ShareSheet({
  item,
  cancelRef,
  finish,
}: {
  item: IncomingShare
  cancelRef: RefObject<HTMLButtonElement | null>
  finish: () => void
}) {
  const { info, space, go, appendShared } = useSession()
  const [target, choose] = useState(space && !space.archived && !space.parent ? space.id : '')
  const { busy, run, error } = useAction()
  const input = useRef<HTMLInputElement>(null)
  const available = info.spaces.filter((s) => !s.archived && !s.parent)
  const titles = new Map<string, number>()
  for (const s of available) titles.set(s.title, (titles.get(s.title) || 0) + 1)
  const groups = [
    ['project', '项目'],
    ['chat', '独立对话'],
  ] as const
  const valid = !target || available.some((s) => s.id === target)
  const add = (files: File[]) =>
    run(async () => {
      if (!valid) throw new Error('对话已不可用，请重新选择。')
      if (files.length !== item.count || files.some((file) => file.size === 0))
        throw new Error('有文件没有读到，请从原应用重新分享。')
      await appendShared(target, item.text, files)
      finish()
      go(target)
    })
  return (
    <div className="incoming-share">
      <Sheet
        area="center"
        close={() => {
          if (!busy) finish()
        }}
      >
        <header className="panel-head">
          <h2>收到分享</h2>
          <button ref={cancelRef} className="quiet" onClick={finish} disabled={busy}>
            取消
          </button>
        </header>
        <div className="panel-scroll">
          <div className="share-snippet">
            {item.count > 0 && <strong>{item.count} 个附件</strong>}
            {item.text}
          </div>
          <label>
            放到哪里
            <select value={target} onChange={(e) => choose(e.target.value)} disabled={busy}>
              {!valid && (
                <option disabled value={target}>
                  请重新选择
                </option>
              )}
              <option value="">新对话</option>
              {groups.map(([kind, label]) => {
                const options = available.filter((s) => s.kind === kind)
                return (
                  options.length > 0 && (
                    <optgroup key={kind} label={label}>
                      {options.map((s) => (
                        <option key={s.id} value={s.id}>
                          {s.title}
                          {(titles.get(s.title) || 0) > 1 && ' · ' + lastChange(s.updated)}
                        </option>
                      ))}
                    </optgroup>
                  )
                )
              })}
            </select>
          </label>
          <p className="hint">接在原草稿后面，等你点发送。</p>
          <Problem text={error} />
          {item.count > 0 && (
            <input
              type="file"
              hidden
              multiple
              ref={input}
              accept={'application/x-personal-agent-share-' + item.id}
              onChange={(e) => {
                const files = Array.from(e.currentTarget.files || [])
                e.currentTarget.value = ''
                void add(files)
              }}
            />
          )}
        </div>
        <footer className="panel-foot">
          <button
            className="primary"
            disabled={!valid || busy}
            onClick={() => (item.count ? input.current?.click() : void add([]))}
          >
            {busy ? <Busy /> : '放入草稿'}
          </button>
        </footer>
      </Sheet>
    </div>
  )
}
