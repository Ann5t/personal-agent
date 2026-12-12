import { useCallback, useEffect, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { Context, useWorkspace, type Picker } from './workspace'
import type { Panel } from './schema'
import { Connect, ModelPicker, Settings } from './models'
import { Navigation, TopBar, SpaceMenu, Move, SearchPanel, ArchiveList } from './navigation'
import { WebSource } from './web-sources'
import { Permission } from './evidence'
import { Discussion, Detail } from './messages'
import { Inbox, InboxSettings } from './inbox'
import { GoalView, Ongoing } from './goals'
import { Composer } from './composer'
import { FileView, Files, HistoryView } from './files'
import { Busy, Sheet } from './primitives'
import { Devices, ReturnLocal } from './devices'
import './styles.css'
import './panels.css'
import './web.css'
import './inbox.css'
import './goals.css'
import { RunView, ManualRun, Executor } from './runs'

function View({ page, previous, visible }: { page: Panel; previous: boolean; visible: boolean }) {
  switch (page.view) {
    case 'inbox':
      return (
        <Inbox
          focus={page.focus}
          before={page.before}
          archived={!!page.archived}
          visible={visible}
          previous={previous}
        />
      )
    case 'inboxSettings':
      return <InboxSettings previous={previous} />
    case 'goal':
      return <GoalView id={page.id} previous={previous} />
    case 'ongoing':
      return <Ongoing purpose={page.purpose} previous={previous} />
    case 'progress':
      return <RunView id={page.id} previous={previous} />
    case 'runCode':
      return <ManualRun code={page.code} message={page.message} />
    case 'executor':
      return <Executor />
    case 'settings':
      return <Settings previous={previous} />
    case 'devices':
      return <Devices standalone />
    case 'webSource':
      return <WebSource service={page.service} previous={previous} />
    case 'connect':
      return <Connect service={page.service} previous={previous} />
    case 'title':
    case 'create':
      return <SpaceMenu create={page.view === 'create'} />
    case 'archive':
      return <ArchiveList />
    case 'move':
      return <Move />
    case 'files':
      return <Files global={page.global} previous={previous} />
    case 'file':
      return (
        <FileView
          visible={visible}
          id={page.id}
          version={page.version}
          initial={page.page ?? 0}
          previous={previous}
        />
      )
    case 'history':
      return <HistoryView doc={page.doc} />
    case 'search':
      return <SearchPanel global={page.global} />
    case 'message':
      return <Detail message={page.message} previous={previous} />
    case 'permission':
      return <Permission choice={page.choice} proceed={page.proceed} />
  }
}

function area(page: Panel) {
  switch (page.view) {
    case 'executor':
    case 'settings':
    case 'connect':
    case 'webSource':
    case 'devices':
    case 'permission':
    case 'create':
    case 'move':
    case 'title':
      return 'center'
    default:
      return 'side'
  }
}
function App() {
  const [current, select] = useState('')
  const [target, setTarget] = useState('')
  const [drawer, setDrawer] = useState(false)
  const [collapsed, collapse] = useState(false)
  const [pages, stack] = useState<Panel[]>([])
  const [picker, showPicker] = useState<Picker | null>(null)
  const [toast, say] = useState('')
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  const notice = useCallback((s: string) => {
    say(s)
    clearTimeout(timer.current)
    timer.current = setTimeout(() => say(''), 2100)
  }, [])
  const data = useWorkspace(current, notice)
  const { info, offline, problem, refresh } = data
  const input = useRef<HTMLTextAreaElement>(null)
  const focus = () => requestAnimationFrame(() => input.current?.focus({ preventScroll: true }))
  const close = useCallback(() => {
    showPicker(null)
    stack([])
    setDrawer(false)
  }, [])
  const back = useCallback(() => {
    const menu = document.querySelector<HTMLButtonElement>('[data-menu-cancel]')
    if (menu) {
      menu.click()
      return true
    }
    if (picker) {
      showPicker(null)
      return true
    }
    if (pages.length) {
      stack((prev) => prev.slice(0, -1))
      return true
    }
    if (drawer) {
      setDrawer(false)
      return true
    }
    return false
  }, [picker, pages, drawer])
  const panel = (page: Panel) => {
    showPicker(null)
    setDrawer(false)
    stack((prev) => {
      if (['search', 'files', 'settings', 'archive', 'create', 'title'].includes(page.view))
        return [page]
      return [...prev, page]
    })
  }
  const go = (id = '', message = '') => {
    select(id)
    setTarget(message)
    close()
    if (current === id) void refresh().catch(() => notice('请检查本机连接。'))
    if (!id && info?.platform !== 'android') focus()
  }
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && back()) {
        e.preventDefault()
        e.stopPropagation()
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault()
        panel({ view: 'search', global: true })
      }
    }
    window.agentBack = back
    window.savedFile = notice
    window.addEventListener('keydown', key)
    return () => window.removeEventListener('keydown', key)
  }, [back, notice])
  useEffect(() => {
    window.receiveInbox = (id) => {
      showPicker(null)
      setDrawer(false)
      stack([{ view: 'inbox', focus: id || undefined }])
    }
    return () => {
      delete window.receiveInbox
    }
  }, [])
  const started = useRef(false)
  useEffect(() => {
    const id = sessionStorage.getItem('just-connected')
    if (!id || !info) return
    sessionStorage.removeItem('just-connected')
    if (info.linked?.id === id) notice('已连接 ' + info.linked.name + '，从左上角打开项目')
  }, [info, notice])
  useEffect(() => {
    if (((!info || !data.ready) && !problem) || started.current) return
    started.current = true
    window.ipc?.postMessage('ready')
    window.PersonalAgent?.ready()
  }, [info, data.ready, problem])
  const edge = useRef({ x: 0, y: 0 })
  if (!info)
    return (
      <div className="loading">
        {problem ? (
          <>
            <p>{problem}</p>
            <button className="subtle" onClick={() => location.reload()}>
              重新连接
            </button>
            <ReturnLocal saveAll={data.saveAll} />
          </>
        ) : (
          <Busy />
        )}
      </div>
    )
  const modal = pages.at(-1)
  const side = modal && area(modal) === 'side'
  return (
    <Context.Provider
      value={{
        ...data,
        info,
        go,
        focus,
        target,
        reached: () => setTarget(''),
        notice,
        showPicker,
        picker,
        panel,
        setDrawer,
        close,
        back,
      }}
    >
      <div
        className={'shell' + (collapsed ? ' collapsed' : '') + (side ? ' split' : '')}
        data-platform={info.platform}
        onPointerDownCapture={toast ? () => say('') : undefined}
        onKeyDownCapture={toast ? () => say('') : undefined}
      >
        {!collapsed && (
          <div className="rail">
            <Navigation hide={() => collapse(true)} />
          </div>
        )}
        <main
          onTouchStart={(e) => {
            const p = e.touches[0]
            edge.current = { x: p.clientX, y: p.clientY }
          }}
          onTouchEnd={(e) => {
            const p = e.changedTouches[0]
            if (
              !modal &&
              !picker &&
              edge.current.x < 30 &&
              p.clientX - edge.current.x > 85 &&
              Math.abs(edge.current.y - p.clientY) < 50
            )
              setDrawer(true)
          }}
        >
          <TopBar collapsed={collapsed} expand={() => collapse(false)} />
          {offline && (
            <div className="offline" role="status">
              {info.linked && problem.includes('连不上主服务')
                ? '连不上主服务，正在重试。草稿保存在本机。'
                : problem || '正在重新连接…'}
            </div>
          )}
          <Discussion key={current} scope={current} />
          <Composer scope={current} input={input} />
          {picker === 'message' && <ModelPicker which={picker} />}
        </main>
        {drawer && (
          <Sheet area="drawer" close={back}>
            <Navigation hide={back} />
          </Sheet>
        )}
        {pages.map((page, i) => (
          <Sheet key={page.view + i} close={back} area={area(page)} hidden={i !== pages.length - 1}>
            <View page={page} previous={i > 0} visible={i === pages.length - 1} />
          </Sheet>
        ))}
        {picker && picker !== 'message' && (
          <div className="settings-popup">
            <ModelPicker which={picker} />
          </div>
        )}
        {toast && (
          <div className="toast" role="status">
            {toast}
          </div>
        )}
      </div>
    </Context.Provider>
  )
}
createRoot(document.getElementById('root')!).render(<App />)
