import { useEffect, useState } from 'react'
import { Trash2, Undo2 } from 'lucide-react'
import { api, describe } from './api'
import { date } from './schema'
import { BackStep, Busy, Header, Icon, Problem, useAction } from './primitives'
import { useSession } from './workspace'

type Removed = {
  id: string
  space: string
  name: string
  version: number
  removed: number
  can_purge: boolean
}

export function RecentlyDeleted({ space }: { space?: string }) {
  const { info, refresh, notice } = useSession()
  const [list, set] = useState<Removed[]>()
  const [target, ask] = useState<Removed>()
  const { error, busy, run, setError } = useAction()
  const [issue, report] = useState('')
  const count = space ? info.trash?.[space] : info.trash
  useEffect(() => {
    const signal = new AbortController()
    api<Removed[]>({ op: 'trash', space }, signal.signal)
      .then((data) => {
        if (!signal.signal.aborted) {
          set(data)
          report('')
        }
      })
      .catch((e) => {
        if (!signal.signal.aborted) report(describe(e))
      })
    return () => signal.abort()
  }, [space, count, info.revision])
  const act = (item: Removed, purge: boolean) =>
    run(async () => {
      await api({
        op: purge ? 'purge_file' : 'recover_file',
        space: item.space,
        id: item.id,
        removed: item.removed,
      })
      ask(undefined)
      set((rows) => rows?.filter((r) => r.id !== item.id))
      await refresh()
      notice(purge ? '资料已彻底删除' : '已恢复到原位置')
    })
  const cancel = () => {
    if (!busy) {
      ask(undefined)
      setError('')
    }
  }
  return (
    <>
      <Header title={target ? '彻底删除' : '最近删除'} previous />
      <div className="panel-scroll stack">
        <Problem text={error || issue} />
        {target ? (
          <>
            <BackStep onBack={cancel} />
            <p className="file-warning">从主设备永久删除“{target.name}”及其所有版本？</p>
            <p className="hint">
              无法撤销。过去的消息与摘录会保留。已导出的备份和设备上的原文件不受影响。
            </p>
            <div className="actions">
              <button className="subtle" disabled={busy} onClick={cancel}>
                取消
              </button>
              <button className="danger" disabled={busy} onClick={() => act(target, true)}>
                永久删除
              </button>
            </div>
          </>
        ) : !list ? (
          !issue && <Busy />
        ) : !list.length ? (
          <p>最近删除为空</p>
        ) : (
          <>
            {list.map((row) => {
              const source = info.spaces.find((s) => s.id === row.space)
              return (
                <div className="removed-file" key={row.id}>
                  <div>
                    <strong>{row.name}</strong>
                    <small>
                      {!space && source ? source.title + ' · ' : ''}
                      {date(row.removed)} · 共 {row.version} 版
                    </small>
                    {source?.archived ? (
                      <small>先恢复已归档的项目或对话。</small>
                    ) : (
                      !row.can_purge && <small>仍有工作在用，结束或停止后可彻底删除。</small>
                    )}
                  </div>
                  {!source?.archived && (
                    <>
                      <button className="quiet" disabled={busy} onClick={() => act(row, false)}>
                        <Undo2 />
                        恢复
                      </button>
                      {row.can_purge && (
                        <Icon
                          label={'彻底删除 ' + row.name}
                          disabled={busy}
                          onClick={() => {
                            setError('')
                            ask(row)
                          }}
                        >
                          <Trash2 />
                        </Icon>
                      )}
                    </>
                  )}
                </div>
              )
            })}
          </>
        )}
      </div>
    </>
  )
}
