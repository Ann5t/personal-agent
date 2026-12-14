import { api, exportConversation, type ExportFormat } from './api'
import { useState, useRef, useEffect } from 'react'
import {
  Trash2,
  FileText,
  FileArchive,
  ChevronRight,
  Folder,
  MessageCircle,
  Pin,
  PinOff,
  Pencil,
  FolderInput,
} from 'lucide-react'
import { MemoryAccess } from './inbox'
import './choices.css'
import type { Space } from './schema'
import { date } from './schema'
import { useSession } from './workspace'
import { Header, Row, Empty, Problem, Busy, useAction, Icon } from './primitives'

export function SpaceShortcuts({ item, rename }: { item: Space; rename: () => void }) {
  const { edit, panel, close, notice } = useSession()
  const { busy, error, run } = useAction()
  return (
    <>
      <div className="quick-actions">
        <Row icon={<Pencil />} onClick={rename}>
          重命名
        </Row>
        {!item.archived && (
          <Row
            icon={item.pinned ? <PinOff /> : <Pin />}
            disabled={busy}
            onClick={() =>
              run(async () => {
                await edit('pin', { pinned: !item.pinned }, item)
                close()
                notice(item.pinned ? '已取消置顶' : '已置顶')
              })
            }
          >
            {item.pinned ? '取消置顶' : '置顶'}
          </Row>
        )}
        {item.kind === 'chat' && (
          <Row icon={<FolderInput />} onClick={() => panel({ view: 'move', id: item.id })}>
            {item.parent ? '移动对话' : '移入项目'}
          </Row>
        )}
      </div>
      <Problem text={error} />
    </>
  )
}

export function SpaceSettings({ id }: { id: string }) {
  const { info, panel } = useSession()
  const item = info.spaces.find((space) => space.id === id)
  if (!item) return <Header title="内容已移动" previous />
  return (
    <>
      <Header title={item.kind === 'project' ? '项目设置' : '对话设置'} previous />
      <div className="panel-scroll choice-groups">
        {!item.archived && (
          <div>
            <Row tail={<ChevronRight />} onClick={() => panel({ view: 'instructions', item })}>
              {item.kind === 'project' ? '项目要求' : '对话要求'}
            </Row>
            {item.kind === 'project' && (
              <Row
                tail={<ChevronRight />}
                onClick={() => panel({ view: 'skills', space: item.id })}
              >
                项目技能
              </Row>
            )}
            <Row
              tail={<ChevronRight />}
              onClick={() => panel({ view: 'memories', space: item.id })}
            >
              {item.kind === 'project' ? '项目记忆' : '对话记忆'}
            </Row>
          </div>
        )}
        <div>
          {!!item.access?.length && (
            <Row tail={<ChevronRight />} onClick={() => panel({ view: 'serviceAccess', item })}>
              服务授权
            </Row>
          )}

          {!item.archived && info.inbox && <MemoryAccess item={item} />}
        </div>
      </div>
    </>
  )
}

export function ServiceAccess({ id }: { id: string }) {
  const { info, edit, notice } = useSession()
  const { run, busy, error } = useAction()
  const current = info.spaces.find((s) => s.id === id)
  const granted = info.services.filter((s) => current?.access?.includes(s.id))
  return (
    <>
      <Header previous title="服务授权" />
      <div className="panel-scroll stack">
        {granted.length ? (
          <>
            <p className="hint">
              以下服务仅在你选用时可参考本对话。撤销后下次会重新询问，已发送的内容无法收回。
            </p>
            <section>
              {granted.map((s) => (
                <Row
                  key={s.id}
                  disabled={busy}
                  tail="撤销"
                  onClick={() =>
                    run(async () => {
                      if (!current) return
                      await edit('revoke', { service: s.id }, current)
                      notice('已撤销授权')
                    })
                  }
                >
                  {s.name}
                  <small>{s.endpoint}</small>
                </Row>
              ))}
            </section>
          </>
        ) : (
          <p>没有额外授权的服务。</p>
        )}
        <Problem text={error} />
      </div>
    </>
  )
}

export function ExportConversation({ item }: { item: Space }) {
  const { back, notice, info, thread } = useSession()
  const [location, setLocation] = useState('')
  const project = item.kind === 'project'
  const hasFiles =
    thread?.space.id !== item.id || thread.files.some((d) => d.shared && d.space === item.id)
  const { run, error, busy } = useAction()
  const active = useRef<AbortController | null>(null)
  useEffect(() => () => active.current?.abort(), [])
  const save = (format: ExportFormat) =>
    run(async () => {
      const ctrl = new AbortController()
      active.current = ctrl
      const ok = await exportConversation(item, format, ctrl.signal)
      if (ok && !ctrl.signal.aborted) {
        back()
        if (!window.PersonalAgent)
          notice(format === 'materials' ? '已导出项目资料。' : '对话已导出，请确认保存位置。')
      }
    })
  return (
    <>
      <Header previous title={project ? '存储与导出' : '导出对话'} />
      <div className="panel-scroll stack">
        <h3>{item.title}</h3>
        {project && (
          <div className="hint">
            项目资料由{info.linked ? '「' + info.linked.name + '」' : '本机'}
            保存。导入文件夹时使用副本，原目录不会同步改动。
            {!info.linked &&
              (location ? (
                <p className="path">{location}</p>
              ) : (
                <button
                  className="quiet"
                  onClick={() =>
                    run(async () => setLocation(await api<string>({ op: 'location' })))
                  }
                >
                  查看存储位置
                </button>
              ))}
          </div>
        )}
        <section>
          {project && hasFiles && (
            <Row icon={<Folder />} disabled={busy} onClick={() => save('materials')}>
              只下载项目资料<small>当前版本的 ZIP，不含聊天记录和临时附件</small>
            </Row>
          )}
          <Row icon={<FileText />} disabled={busy} onClick={() => save('md')}>
            对话记录<small>Markdown 文本，含引用和来源</small>
          </Row>
          <Row icon={<FileArchive />} disabled={busy} onClick={() => save('zip')}>
            对话和文件
            <small>ZIP 压缩包，含附件{item.kind === 'project' ? '和项目资料' : ''}原件</small>
          </Row>
        </section>
        {item.kind === 'project' && <p className="hint">导出主对话，移入的独立对话可分别导出。</p>}
        {busy && (
          <div role="status">
            <Busy /> 正在整理文件…
          </div>
        )}
        <Problem text={error} />
      </div>
    </>
  )
}

export function Instructions({ item }: { item: Space }) {
  const { edit, notice, close } = useSession()
  const { busy, error, run } = useAction()
  const [text, change] = useState(item.instructions)
  const project = item.kind === 'project'
  return (
    <>
      <Header previous title={project ? '项目要求' : '对话要求'} />
      <div className="panel-scroll stack revise">
        <label>
          希望助手一直遵循什么要求？
          <textarea
            rows={8}
            placeholder="例如，推导时写清每个符号的单位。"
            maxLength={8000}
            value={text}
            onChange={(e) => change(e.target.value)}
            disabled={busy}
          />
        </label>
        <p className="hint">
          只影响「{item.title}」接下来的{project ? '主对话' : '回答'}。清空后保存即可关闭。
        </p>
        <Problem text={error} />
      </div>
      <footer className="panel-foot">
        <button
          className="primary"
          disabled={busy}
          onClick={() =>
            run(async () => {
              await edit('instructions', { instructions: text }, item)
              close()
              notice('已保存')
            })
          }
        >
          保存
        </button>
      </footer>
    </>
  )
}

export function RemoveSpace({ item }: { item: Space }) {
  const { edit, saveAll, close, notice, back } = useSession()
  const { busy, error, run } = useAction()
  const hard = !!item.removed
  return (
    <>
      <Header
        previous
        title={hard ? '彻底删除' : item.kind === 'project' ? '删除项目' : '删除对话'}
      />
      <div className="panel-scroll stack">
        <h3>{item.title}</h3>
        <p>
          {hard
            ? '将永久删除这里的对话、文件和版本，无法撤销。'
            : '将这里的对话和文件移到“已归档”中的“最近删除”，可以恢复。'}
        </p>
        {item.kind === 'project' && <p>移入的独立对话会保留。</p>}
        <Problem text={error} />
      </div>
      <footer className="panel-foot">
        <button className="subtle" disabled={busy} onClick={back}>
          取消
        </button>
        <button
          className="primary"
          style={{ background: 'var(--alert)' }}
          disabled={busy}
          onClick={() =>
            run(async () => {
              await saveAll()
              await edit(hard ? 'purge' : 'remove', hard ? { removed: item.removed } : {}, item)
              if (hard) back()
              else close()
              notice(hard ? '已彻底删除' : '已移到最近删除')
            })
          }
        >
          {hard ? '确认彻底删除' : '移到最近删除'}
        </button>
      </footer>
    </>
  )
}

export function RemovedSpaces() {
  const { info, edit, panel, notice } = useSession()
  const { busy, run, error } = useAction()
  const entries = info.removed_spaces?.slice().sort((a, b) => b.removed! - a.removed!) || []
  return (
    <>
      <Header previous title="最近删除" />
      <div className="panel-scroll">
        {!entries.length && <Empty icon={<Trash2 />} title="没有已删除的项目或对话" />}
        <Problem text={error} />
        {entries.map((item) => (
          <div className="row-group" key={item.id}>
            <Row
              icon={item.kind === 'project' ? <Folder /> : <MessageCircle />}
              disabled={busy}
              aria-label={'恢复 ' + item.title}
              onClick={() =>
                run(async () => {
                  await edit('restore', {}, item)
                  notice('已恢复 ' + item.title)
                })
              }
            >
              {item.title}
              <small>{date(item.removed!)} · 恢复</small>
            </Row>
            <Icon
              label={'彻底删除 ' + item.title}
              disabled={busy}
              onClick={() => panel({ view: 'removeSpace', item })}
            >
              <Trash2 />
            </Icon>
          </div>
        ))}
      </div>
    </>
  )
}
