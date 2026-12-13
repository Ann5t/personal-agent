import { useEffect, useState } from 'react'
import {
  Archive,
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
import { canConfigure, type Hit, type Space } from './schema'
import { api, describe } from './api'
import { Busy, Empty, Header, Icon, Problem, Row, SearchField, useAction } from './primitives'
import { MemoryAccess } from './inbox'
import { ProgressButton } from './runs'

function ListItem({ item }: { item: Space }) {
  const { space, info, go } = useSession()
  return (
    <Row
      key={item.id}
      aria-current={item.id === space?.id ? 'page' : undefined}
      onClick={() => go(item.id)}
      icon={item.kind === 'project' ? <Folder /> : undefined}
      tail={
        info.attention?.includes(item.id) ? (
          <i className="pending-dot" role="img" aria-label="等你确认" />
        ) : info.busy.includes(item.id) ? (
          <Busy />
        ) : undefined
      }
    >
      {item.title}
    </Row>
  )
}
export function Navigation({ hide }: { hide: () => void }) {
  const { info, go, panel } = useSession()
  const projects = info.spaces.filter((s) => s.kind === 'project' && !s.archived)
  const chats = info.spaces.filter(
    (s) =>
      s.kind === 'chat' && !s.archived && (!s.parent || !projects.some((p) => p.id === s.parent)),
  )
  return (
    <nav className="nav" aria-label="主导航">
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
      </div>
      <div className="nav-list">
        <div className="nav-group">
          <div className="nav-label">
            <h4>项目</h4>
            <Icon label="新建项目" onClick={() => panel({ view: 'create' })}>
              <Plus />
            </Icon>
          </div>
          {projects.map((p) => (
            <ListItem key={p.id} item={p} />
          ))}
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
        <div className="nav-group">
          <div className="nav-label">
            <h4>独立对话</h4>
            <Icon label="新建独立对话" onClick={() => go()}>
              <Plus />
            </Icon>
          </div>
          {chats.map((c) => (
            <ListItem key={c.id} item={c} />
          ))}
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

export function SpaceMenu({ create = false }: { create?: boolean }) {
  const { space, go, info, panel, edit, close, showPicker, notice } = useSession()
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
        await edit('rename', { title })
        close()
      }
    })
  return (
    <>
      <Header title={create ? '新建项目' : project ? '项目选项' : '对话选项'} />
      <div className="panel-scroll stack">
        {rename ? (
          <form
            className="stack"
            onSubmit={(e) => {
              e.preventDefault()
              submit()
            }}
          >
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
            <section>
              <Row tail={<ChevronRight />} onClick={() => change(true)}>
                重命名
              </Row>
              {!space?.archived && (
                <Row
                  tail={<ChevronRight />}
                  onClick={() =>
                    info.services.some((s) => s.models.length)
                      ? showPicker('space')
                      : panel({ view: canConfigure(info) ? 'connect' : 'settings' })
                  }
                >
                  {project ? '项目默认模型与联网' : '对话默认模型与联网'}
                </Row>
              )}
              {space && !space.archived && info.inbox && <MemoryAccess item={space} />}
              {!project && (
                <Row tail={<ChevronRight />} onClick={() => panel({ view: 'move' })}>
                  {space?.parent ? '移动对话' : '移入项目'}
                </Row>
              )}
              <Row
                tail={space?.archived ? <RotateCcw /> : <Archive />}
                disabled={busy}
                onClick={() =>
                  run(async () => {
                    await edit('archive', { archived: !space?.archived })
                    if (space?.archived) {
                      close()
                      notice('已恢复')
                    } else {
                      go()
                      notice('已归档，可在导航中恢复')
                    }
                  })
                }
              >
                {space?.archived ? '恢复' : '归档'}
              </Row>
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

export function Move() {
  const { info, space, edit, close, notice } = useSession()
  const { run, error, busy } = useAction()
  const [create, setCreate] = useState(false)
  const [title, setTitle] = useState(space?.title || '')
  async function move(parent: Space | null) {
    await edit('move', { parent: parent?.id || null })
    close()
    notice(parent ? '已移入 ' + parent.title : '已移回独立对话')
  }
  return (
    <>
      <Header title="移动对话" previous />
      <div className="panel-scroll stack">
        <p className="hint">保留原文。项目里的资料不会随对话移出。</p>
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
  const { info, edit, go, notice } = useSession()
  const { run, error, busy } = useAction()
  const rows = info.spaces.filter((s) => s.archived)
  return (
    <>
      <Header title="已归档" />
      <div className="panel-scroll">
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
        api<Hit[]>({ op: 'search', space: id, query })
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
  }, [query, id, info.revision])
  return (
    <>
      <Header title={global ? '搜索' : '在项目中搜索'} />
      <div className="panel-scroll stack">
        <SearchField
          label={global ? '搜索对话、项目和资料' : '搜索项目内的对话和资料'}
          value={query}
          onChange={setQuery}
          focus
        />
        <Problem text={error} />
        {!busy && !!query.trim() && !rows.length && (
          <Empty icon={<Search />} title="没有找到匹配内容" />
        )}
        {(['project', 'chat', 'notice', 'file'] as const).map((key) => {
          const subset = rows.filter((r) => r.kind === key)
          if (!subset.length) return null
          return (
            <section key={key}>
              <h4>
                {
                  {
                    project: '项目',
                    chat: global ? '独立对话' : '移入的对话',
                    file: '资料',
                    notice: '助手',
                  }[key]
                }
              </h4>
              {subset.map((hit) => {
                const from = info.spaces.find((s) => s.id === hit.space)
                return (
                  <Row
                    key={hit.target}
                    tail={<ArrowRight />}
                    onClick={() => {
                      if (hit.kind === 'notice') panel({ view: 'inbox', focus: hit.target })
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
                    {hit.target !== hit.space && (
                      <small>{hit.kind === 'file' ? from?.title : hit.excerpt}</small>
                    )}
                  </Row>
                )
              })}
            </section>
          )
        })}
      </div>
    </>
  )
}
