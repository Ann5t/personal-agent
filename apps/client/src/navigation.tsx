import { SpaceShortcuts } from './space-options'
import { useEffect, useState, useRef } from 'react'
import { createPortal } from 'react-dom'
import {
  Archive,
  MonitorPlay,
  Pin,
  Trash2,
  ArrowRight,
  ChevronDown,
  ChevronRight,
  Folder,
  FolderOpen,
  FolderPlus,
  Inbox as Mail,
  Menu,
  MessageCircle,
  PanelLeft,
  Plus,
  RotateCcw,
  Search,
  Settings as Gear,
  X,
} from 'lucide-react'
import { useSession } from './workspace'
import type { Hit, Space } from './schema'
import { api, describe } from './api'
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
import { useChatGestures, archiveWidth } from './chat-gestures'
import './chat-gestures.css'
import { ProgressButton } from './runs'

function ListItem({ item, drag }: { item: Space; drag?: (s?: Space) => void }) {
  const { space, info, go, panel } = useSession()
  return (
    <Row
      key={item.id}
      draggable={!!drag}
      onDragStart={(e) => {
        if (!drag) return
        e.dataTransfer.setData('application/x-personal-chat', 'move')
        e.dataTransfer.effectAllowed = 'move'
        drag(item)
      }}
      onDragEnd={() => drag?.()}
      onContextMenu={(e) => {
        if (e.currentTarget.closest('[data-nav-chat]')) return
        e.preventDefault()
        panel({ view: 'title', id: item.id })
      }}
      aria-current={item.id === space?.id ? 'page' : undefined}
      onClick={() => go(item.id)}
      icon={item.kind === 'project' ? <Folder /> : undefined}
      tail={
        info.attention?.includes(item.id) ? (
          <i className="pending-dot" role="img" aria-label="等你确认" />
        ) : info.busy.includes(item.id) ? (
          <Busy />
        ) : item.pinned ? (
          <Pin className="space-pin" aria-label="已置顶" />
        ) : undefined
      }
    >
      {item.title}
    </Row>
  )
}
export function Navigation({ hide, mobile = false }: { hide: () => void; mobile?: boolean }) {
  const { info, space, go, panel, edit, notice } = useSession()
  const [expanded, expand] = useState<string[]>(() => (space?.parent ? [space.parent] : []))
  const { run, busy, error } = useAction()
  useEffect(() => {
    if (error) notice(error)
  }, [error, notice])
  const ordered = [...info.spaces].sort((a, b) => Number(b.pinned) - Number(a.pinned))
  const projects = ordered.filter((s) => s.kind === 'project' && !s.archived)
  const groups = new Map(projects.map((p) => [p.id, [] as Space[]]))
  const chats: Space[] = []
  for (const s of ordered) {
    if (s.kind !== 'chat' || s.archived) continue
    const group = s.parent ? groups.get(s.parent) : undefined
    if (group) group.push(s)
    else chats.push(s)
  }
  const onMove = (chat: Space, id: string) => {
    const project = projects.find((p) => p.id === id)
    if (id && !project) return
    void run(async () => {
      await edit('move', { parent: id || null }, chat)
      if (id) expand((prev) => (prev.includes(id) ? prev : [...prev, id]))
      notice(project ? '已移入 ' + project.title : '已移回独立对话')
    })
  }
  const { list, slide, drag, clear } = useChatGestures(mobile, info.spaces, onMove, (item) =>
    panel({ view: 'title', id: item.id }),
  )
  const [hover, over] = useState<string>()
  const moving = useRef<Space | undefined>(undefined)
  const target = drag?.target ?? hover
  function desktopDrag(chat?: Space) {
    moving.current = chat
    over(undefined)
  }
  function dropTarget(e: React.DragEvent) {
    const found = (e.target as HTMLElement).closest<HTMLElement>('[data-move-to]')?.dataset.moveTo
    return found === (moving.current?.parent || '') ? undefined : found
  }
  const chatRow = (chat: Space) => {
    if (!mobile) return <ListItem key={chat.id} item={chat} drag={desktopDrag} />
    const action = slide?.id === chat.id ? slide : null
    return (
      <div
        key={chat.id}
        data-nav-chat={chat.id}
        data-no-swipe={action?.open ? '' : undefined}
        className={'nav-chat' + (drag?.chat.id === chat.id ? ' is-lifted' : '')}
        onContextMenu={(e) => e.preventDefault()}
      >
        {action && (
          <>
            {action.x < 0 && (
              <button
                className="chat-move"
                disabled={busy || !action.open}
                onClick={() => {
                  clear()
                  panel({ view: 'move', id: chat.id })
                }}
              >
                <ArrowRight />
                移动
              </button>
            )}
            <button
              type="button"
              className="chat-archive"
              style={{ width: archiveWidth, ...(action.x < 0 ? { left: 'auto', right: 0 } : {}) }}
              disabled={busy || !action.open}
              onClick={() => {
                clear()
                void run(async () => {
                  await edit('archive', { archived: true }, chat)
                  notice('已归档，可在“已归档”中恢复')
                })
              }}
            >
              <Archive />
              归档
            </button>
          </>
        )}
        <div
          className="chat-face"
          style={
            action
              ? {
                  marginLeft: Math.max(0, action.x),
                  marginRight: Math.max(0, -action.x),
                  transition: action.open ? undefined : 'none',
                }
              : undefined
          }
        >
          <ListItem item={chat} />
        </div>
      </div>
    )
  }
  return (
    <nav
      className="nav"
      aria-label="主导航"
      onPointerDownCapture={(e) => {
        if (slide?.open && !(e.target as Element).closest('[data-nav-chat]')) clear()
      }}
    >
      {(slide || drag) && <BackStep onBack={clear} />}
      {drag &&
        createPortal(
          <div
            className="chat-drag-preview"
            role="status"
            style={{
              left: Math.max(12, Math.min(innerWidth - 222, drag.x - 105)),
              top: Math.max(8, Math.min(innerHeight - 74, drag.y - 83)),
            }}
          >
            <span>{drag.chat.title}</span>
            <small>
              {target === undefined
                ? '拖到项目或独立对话'
                : target
                  ? '松开移入 ' + projects.find((p) => p.id === target)?.title
                  : '松开移回独立对话'}
            </small>
          </div>,
          document.body,
        )}
      <header>
        <span className="brand">
          <img alt="" src="/mark.svg" />
          <span>{info.linked?.name || '个人助手'}</span>
        </span>
        <Icon className="desktop" label="折叠导航" onClick={hide}>
          <PanelLeft />
        </Icon>
        <Icon className="mobile" label="关闭导航" onClick={hide}>
          <X />
        </Icon>
      </header>
      <div className="nav-actions">
        {info.inbox && (
          <Row
            icon={<Mail />}
            aria-label="助手"
            tail={
              info.inbox.unread > 0 ? (
                <span className="inbox-count">{info.inbox.unread}</span>
              ) : undefined
            }
            onClick={() => panel({ view: 'inbox' })}
          >
            助手
          </Row>
        )}
        <Row icon={<Search />} onClick={() => panel({ view: 'search', global: true })}>
          搜索
        </Row>
        <Row icon={<FolderOpen />} onClick={() => panel({ view: 'files', global: true })}>
          资料
        </Row>
        <Row icon={<MonitorPlay />} onClick={() => panel({ view: 'live' })}>
          设备现场
        </Row>
      </div>
      <div
        className="nav-list"
        ref={list}
        onDragOver={(e) => {
          if (!moving.current) return
          const destination = dropTarget(e)
          over(destination)
          if (destination !== undefined) {
            e.preventDefault()
            e.dataTransfer.dropEffect = 'move'
          }
        }}
        onDragLeave={(e) => {
          if (!e.currentTarget.contains(e.relatedTarget as Node | null)) over(undefined)
        }}
        onDrop={(e) => {
          if (!moving.current) return
          e.preventDefault()
          const destination = dropTarget(e)
          if (destination !== undefined) onMove(moving.current, destination)
          desktopDrag()
        }}
      >
        <div className="nav-group">
          <div className="nav-label">
            <h4>项目</h4>
            <Icon label="新建项目" onClick={() => panel({ view: 'create' })}>
              <Plus />
            </Icon>
          </div>
          {projects.map((p) => {
            const children = groups.get(p.id)!
            const shown = expanded.includes(p.id)
            return (
              <div key={p.id} data-move-to={p.id}>
                <div className={'nav-project' + (target === p.id ? ' drop-target' : '')}>
                  <ListItem item={p} />
                  {children.length > 0 && (
                    <Icon
                      label={(shown ? '收起' : '展开') + p.title + '的对话'}
                      aria-expanded={shown}
                      onClick={() =>
                        expand((prev) =>
                          shown ? prev.filter((id) => id !== p.id) : [...prev, p.id],
                        )
                      }
                    >
                      {shown ? <ChevronDown /> : <ChevronRight />}
                    </Icon>
                  )}
                </div>
                {shown && children.length > 0 && (
                  <div className="project-chats" role="group" aria-label={p.title + '的对话'}>
                    {children.map(chatRow)}
                  </div>
                )}
              </div>
            )
          })}
          {!projects.length && (
            <Row
              className="first-create"
              icon={<FolderPlus />}
              onClick={() => panel({ view: 'create' })}
            >
              创建项目
            </Row>
          )}
        </div>
        <div className="nav-group" data-move-to="">
          <div className={'nav-label' + (target === '' ? ' drop-target' : '')}>
            <h4>独立对话</h4>
            <Icon label="新建独立对话" onClick={() => go()}>
              <Plus />
            </Icon>
          </div>
          {chats.map(chatRow)}
          {!chats.length && (
            <Row className="first-create" icon={<MessageCircle />} onClick={() => go()}>
              新对话
            </Row>
          )}
        </div>
      </div>
      <footer>
        <Row icon={<Archive />} onClick={() => panel({ view: 'archive' })}>
          已归档
        </Row>
        <Row icon={<Gear />} onClick={() => panel({ view: 'settings' })}>
          设置
        </Row>
      </footer>
    </nav>
  )
}

export function TopBar({ expand, collapsed }: { expand: () => void; collapsed: boolean }) {
  const { space, panel, setDrawer, info } = useSession()
  const selected = space?.kind === 'project' ? '项目资料' : space ? '对话附件' : '全部资料'
  return (
    <header className="topbar">
      <Icon className="mobile" label="打开导航" onClick={() => setDrawer(true)}>
        <Menu />
        {!!info.inbox?.unread && <i aria-hidden className="inbox-dot" />}
      </Icon>
      {collapsed && (
        <Icon className="desktop" label="展开导航" onClick={expand}>
          <PanelLeft />
        </Icon>
      )}
      {space ? (
        <button className="title" onClick={() => panel({ view: 'title' })}>
          <span>{space.title}</span>
          <ChevronDown />
          {info.busy.includes(space.id) && <Busy />}
        </button>
      ) : (
        <h1>新对话</h1>
      )}
      <div className="top-actions">
        <ProgressButton />
        <Icon
          label={space?.kind === 'project' ? '在项目中搜索' : '搜索历史'}
          onClick={() => panel({ view: 'search', global: space?.kind !== 'project' })}
        >
          <Search />
          <span>搜索</span>
        </Icon>
        <Icon label={selected} onClick={() => panel({ view: 'files', global: !space })}>
          <Folder />
          <span>资料</span>
        </Icon>
      </div>
    </header>
  )
}

export function SpaceMenu({ create = false, id }: { create?: boolean; id?: string }) {
  const { space: current, go, info, panel, edit, close, showPicker, notice, back } = useSession()
  const space = id ? info.spaces.find((s) => s.id === id) : current
  const { run, error, busy } = useAction()
  const [title, setTitle] = useState(create ? '' : space?.title || '')
  const [rename, change] = useState(create)
  const children = info.spaces.filter((s) => s.parent === space?.id && !s.archived)
  const parent = info.spaces.find((s) => s.id === space?.parent)
  const project = space?.kind === 'project'
  const submit = () =>
    run(async () => {
      if (create) {
        const s = await api<Space>({ op: 'create', kind: 'project', title: title.trim() })
        go(s.id)
      } else {
        await edit('rename', { title }, space)
        close()
      }
    })
  if (!create && !space)
    return (
      <>
        <Header title="内容已移动" />
        <button onClick={back}>返回</button>
      </>
    )
  return (
    <>
      <Header title={create ? '新建项目' : rename ? '重命名' : project ? '项目选项' : '对话选项'} />
      <div className="panel-scroll stack">
        {rename ? (
          <form
            className="stack"
            onSubmit={(e) => {
              e.preventDefault()
              submit()
            }}
          >
            {!create && <BackStep onBack={() => change(false)} />}
            <label>
              {create ? '项目名称' : '新名称'}
              <input
                placeholder={create ? '给项目取个名字' : ''}
                autoFocus
                maxLength={120}
                value={title}
                onChange={(e) => setTitle(e.target.value)}
              />
            </label>
            <button className="primary" disabled={!title.trim() || busy}>
              {create ? '创建项目' : '保存'}
            </button>
          </form>
        ) : (
          <>
            {id && space && id !== current?.id && <h3>{space.title}</h3>}
            {space && <SpaceShortcuts item={space} rename={() => change(true)} />}
            <section>
              {!space?.archived && current?.id === space?.id && (
                <Row
                  tail={<ChevronRight />}
                  onClick={() =>
                    info.services.some((s) => s.models.length)
                      ? showPicker('space')
                      : panel({ view: 'connect' })
                  }
                >
                  {project ? '项目默认模型与联网' : '对话默认模型与联网'}
                </Row>
              )}

              {space && (!space.archived || !!space.access?.length) && (
                <Row
                  tail={<ChevronRight />}
                  aria-label={project ? '项目设置' : '对话设置'}
                  onClick={() => panel({ view: 'spaceSettings', id: space.id })}
                >
                  {project ? '项目设置' : '对话设置'}
                  <small>
                    {space.archived
                      ? '服务授权'
                      : project
                        ? '要求、记忆、技能与权限'
                        : '要求、记忆与权限'}
                  </small>
                </Row>
              )}
              {space && (
                <Row
                  tail={<ChevronRight />}
                  onClick={() => panel({ view: 'exportConversation', item: space })}
                >
                  {project ? '存储与导出' : '导出对话'}
                </Row>
              )}
            </section>
            <section className="space-end">
              <Row
                tail={space?.archived ? <RotateCcw /> : <Archive />}
                disabled={busy}
                onClick={() =>
                  run(async () => {
                    await edit('archive', { archived: !space?.archived }, space)
                    if (space?.archived) {
                      close()
                      notice('已恢复')
                    } else {
                      if (space?.id === current?.id) go()
                      else close()
                      notice('已归档，可在导航中恢复')
                    }
                  })
                }
              >
                {space?.archived ? '恢复' : '归档'}
              </Row>
              {space && (
                <Row
                  className="destructive"
                  tail={<Trash2 />}
                  onClick={() => panel({ view: 'removeSpace', item: space })}
                >
                  {project ? '删除项目' : '删除对话'}
                </Row>
              )}
            </section>
            {parent && (
              <section>
                <h4>所属项目</h4>
                <ListItem item={parent} />
              </section>
            )}
            {!!children.length && (
              <section>
                <h4>移入的对话</h4>
                {children.map((c) => (
                  <ListItem key={c.id} item={c} />
                ))}
              </section>
            )}
          </>
        )}
        <Problem text={error} />
      </div>
    </>
  )
}

export function Move({ id }: { id?: string }) {
  const { info, space: current, edit, close, notice } = useSession()
  const space = id ? info.spaces.find((s) => s.id === id) : current
  const { run, error, busy } = useAction()
  const [create, setCreate] = useState(false)
  const [title, setTitle] = useState(space?.title || '')
  async function move(parent: Space | null) {
    if (!space) throw new Error('未找到该对话。')
    await edit('move', { parent: parent?.id || null }, space)
    close()
    notice(parent ? '已移入 ' + parent.title : '已移回独立对话')
  }
  return (
    <>
      <Header title="移动对话" previous />
      <div className="panel-scroll stack">
        <p className="hint">保留原文。移入后可按需读取该项目共享的资料，移出后停止共享。</p>
        <section>
          {space?.parent && (
            <Row icon={<MessageCircle />} onClick={() => run(() => move(null))} disabled={busy}>
              移回独立对话
            </Row>
          )}
          {info.spaces
            .filter((p) => p.kind === 'project' && !p.archived && p.id !== space?.parent)
            .map((p) => (
              <Row icon={<Folder />} key={p.id} disabled={busy} onClick={() => run(() => move(p))}>
                {p.title}
              </Row>
            ))}
          {!create && (
            <Row icon={<FolderPlus />} onClick={() => setCreate(true)}>
              移入新项目
            </Row>
          )}
        </section>
        {create && (
          <form
            className="stack"
            onSubmit={(e) => {
              e.preventDefault()
              void run(async () => move(await api<Space>({ op: 'create', kind: 'project', title })))
            }}
          >
            <label>
              项目名称
              <input
                maxLength={120}
                autoFocus
                value={title}
                onChange={(e) => setTitle(e.target.value)}
              />
            </label>
            <button className="primary" disabled={!title.trim() || busy}>
              创建并移入
            </button>
          </form>
        )}
        <Problem text={error} />
      </div>
    </>
  )
}

export function ArchiveList() {
  const { info, edit, go, notice, panel } = useSession()
  const { run, error, busy } = useAction()
  const rows = info.spaces.filter((s) => s.archived)
  return (
    <>
      <Header title="已归档" />
      <div className="panel-scroll">
        {Boolean(info.removed_spaces?.length) && (
          <Row
            icon={<Trash2 />}
            tail={<ChevronRight />}
            onClick={() => panel({ view: 'removedSpaces' })}
          >
            最近删除（{info.removed_spaces.length}）
          </Row>
        )}
        {!rows.length && <Empty icon={<Archive />} title="还没有归档内容" />}
        <Problem text={error} />
        {rows.map((item) => (
          <div className="row-group" key={item.id}>
            <Row
              onClick={() => go(item.id)}
              icon={item.kind === 'project' ? <Folder /> : <MessageCircle />}
            >
              {item.title}
            </Row>
            <button
              className="quiet"
              disabled={busy}
              onClick={() =>
                run(async () => {
                  await edit('archive', { archived: false }, item)
                  notice('已恢复 ' + item.title)
                })
              }
            >
              恢复
            </button>
          </div>
        ))}
      </div>
    </>
  )
}

export function SearchPanel({ global, initial }: { global: boolean; initial?: string }) {
  const { info, space, panel, go } = useSession()
  const [query, setQuery] = useState(initial ?? '')
  const [category, filter] = useState<Hit['kind']>()
  const [offset, seek] = useState(0)
  const results = useRef<HTMLDivElement>(null)
  const select = (group?: Hit['kind'], index = 0) => {
    seek(index)
    filter(group)
    if (results.current) results.current.scrollTop = 0
  }
  const [rows, setRows] = useState<Hit[]>([])
  const [busy, setBusy] = useState(false)
  const [error, report] = useState('')
  const id = global ? null : space?.id
  useEffect(() => {
    if (!query.trim()) {
      setRows([])
      setBusy(false)
      return
    }
    let valid = true
    setBusy(true)
    const timeout = setTimeout(
      () =>
        api<Hit[]>({ op: 'search', space: id, query, category, offset })
          .then((list) => {
            if (valid) {
              setRows(list)
              report('')
            }
          })
          .catch((e) => {
            if (valid) report(describe(e))
          })
          .finally(() => {
            if (valid) setBusy(false)
          }),
      160,
    )
    return () => {
      valid = false
      clearTimeout(timeout)
    }
  }, [query, id, info.revision, category, offset])
  return (
    <>
      <Header title={global ? '搜索' : '在项目中搜索'} />
      <div className="panel-scroll stack" ref={results}>
        <SearchField
          label={global ? '搜索对话、项目和资料' : '搜索项目内的对话和资料'}
          value={query}
          onChange={(t) => {
            setQuery(t)
            setRows([])
            select()
          }}
          focus
        />
        {category && (
          <button className="quiet" onClick={() => select()}>
            显示全部分类
          </button>
        )}
        <Problem text={error} />
        {busy && !rows.length && <Busy />}
        {offset > 0 && (
          <button className="quiet" onClick={() => select(category, offset - 30)}>
            上一页
          </button>
        )}
        {!busy && !!query.trim() && !rows.length && (
          <Empty icon={<Search />} title="没有找到匹配内容" />
        )}
        {(['project', 'chat', 'notice', 'file', 'memory'] as const).map((key) => {
          const subset = rows.filter((r) => r.kind === key)
          if (!subset.length || (category && category !== key)) return null
          const limit = category ? 30 : 10
          return (
            <section key={key}>
              <h4>
                {
                  {
                    project: '项目',
                    chat: global ? '独立对话' : '移入的对话',
                    file: '资料',
                    notice: '助手',
                    memory: '记忆',
                  }[key]
                }
              </h4>
              {subset.slice(0, limit).map((hit) => {
                const from = info.spaces.find((s) => s.id === hit.space)
                const parent = from?.parent && info.spaces.find((s) => s.id === from.parent)
                const location = [
                  parent && parent.title,
                  hit.title !== from?.title ? from?.title : '',
                  from?.archived || (parent && parent.archived) ? '已归档' : '',
                ]
                  .filter(Boolean)
                  .join(' · ')
                return (
                  <Row
                    key={hit.target}
                    tail={<ArrowRight />}
                    onClick={() => {
                      if (hit.kind === 'notice') panel({ view: 'inbox', focus: hit.target })
                      else if (hit.kind === 'memory')
                        panel({ view: 'remember', space: hit.space, source: hit.target })
                      else if (hit.kind === 'file')
                        panel({
                          view: 'file',
                          id: hit.target,
                          page: hit.page,
                          version: hit.version ?? undefined,
                        })
                      else go(hit.space, hit.target === hit.space ? undefined : hit.target, query)
                    }}
                  >
                    {hit.title}
                    {location && <small>{location}</small>}
                    {hit.target !== hit.space && hit.excerpt && <small>{hit.excerpt}</small>}
                  </Row>
                )
              })}
              {subset.length > limit && (
                <button className="quiet" onClick={() => select(key, category ? offset + 30 : 0)}>
                  {category ? '下一页' : '查看更多'}
                </button>
              )}
            </section>
          )
        })}
      </div>
    </>
  )
}
