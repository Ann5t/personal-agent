// Compilation handles syntax, but the app and react-markdown also use
// these two built-ins before an older Android WebView can render a page.
import 'core-js/modules/es.array.at.js'
import 'core-js/modules/es.object.has-own.js'
import { useCallback, useEffect, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { Context, useWorkspace, type Picker } from './workspace'
import type { Panel, Message } from './schema'
import { NoteEditor, Excerpt, excerpt } from './notes'
import { Connect, ModelPicker, Settings } from './models'
import { Transfer } from './backup'
import { Navigation, TopBar, SpaceMenu, Move, SearchPanel, ArchiveList } from './navigation'
import { WebSource } from './web-sources'
import { Permission } from './evidence'
import { Discussion, Detail } from './messages'
import { Inbox, InboxSettings } from './inbox'
import { NoticePdf } from './notice-pdf'
import { GoalView, Ongoing } from './goals'
import { Composer } from './composer'
import { ShareSheet } from './sharing'
import type { IncomingShare } from './api'
import { CreateLocal, Start } from './start'
import { useSwipe } from './gestures'
import { FileView, Files, HistoryView } from './files'
import { RecentlyDeleted } from './trash'
import { AllowPreview, PagePreview } from './preview'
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
    case 'preview':
      return <PagePreview source={page.source} visible={visible} previous={previous} />
    case 'allowPreview':
      return <AllowPreview />
    case 'note':
      return <NoteEditor {...page} previous={previous} />
    case 'quote':
      return <Excerpt {...page} previous={previous} />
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
    case 'noticePdf':
      return <NoticePdf {...page} previous={previous} />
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
    case 'backup':
      return <Transfer exporting={page.exporting} />
    case 'settings':
      return <Settings previous={previous} initial={page.tab} />
    case 'createLocal':
      return <CreateLocal />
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
    case 'trash':
      return <RecentlyDeleted space={page.space} />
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
      return <SearchPanel global={page.global} initial={page.query} />
    case 'message':
      return <Detail message={page.message} previous={previous} />
    case 'permission':
      return <Permission choice={page.choice} proceed={page.proceed} />
  }
}

function area(page: Panel) {
  switch (page.view) {
    case 'allowPreview':
    case 'executor':
    case 'settings':
    case 'createLocal':
    case 'backup':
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
  const [share, acceptShare] = useState<IncomingShare | null>(null)
  const cancelShare = useRef<HTMLButtonElement | null>(null)
  const [target, setTarget] = useState('')
  const [drawer, setDrawer] = useState(false)
  const [collapsed, collapse] = useState(false)
  const [pages, stack] = useState<Panel[]>([])
  const history = useRef<{ drawer: boolean; pages: Panel[]; current: string }[]>([])
  const [picker, showPicker] = useState<Picker | null>(null)
  const [toast, say] = useState('')
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  const notice = useCallback((s: string) => {
    say(s)
    clearTimeout(timer.current)
    timer.current = setTimeout(() => say(''), 2100)
  }, [])
  const data = useWorkspace(current, notice)
  const pendingQuote = useRef<{ project: string; answer: Message } | null>(null)
  const { info, connected, offline, problem, refresh } = data
  const input = useRef<HTMLTextAreaElement>(null)
  const focus = () => requestAnimationFrame(() => input.current?.focus({ preventScroll: true }))
  const close = useCallback(() => {
    showPicker(null)
    stack([])
    setDrawer(false)
  }, [])
  const popPanel = useCallback(() => stack((prev) => prev.slice(0, -1)), [])
  const back = useCallback(() => {
    if (share && connected) {
      cancelShare.current?.click()
      return true
    }
    const menu = Array.from(
      document.querySelectorAll<HTMLButtonElement>(
        picker ? '.popup [data-menu-cancel]' : '[data-menu-cancel]',
      ),
    )
      .filter((b) => !b.closest('[hidden],[inert]') && b.getClientRects().length)
      .at(-1)
    if (menu) {
      menu.click()
      return true
    }
    if (picker) {
      showPicker(null)
      return true
    }
    const step = Array.from(document.querySelectorAll<HTMLButtonElement>('[data-step-back]'))
      .filter((b) => !b.parentElement?.closest('[hidden],[inert]'))
      .at(-1)
    if (step) {
      step.click()
      return true
    }
    if (pages.length) {
      popPanel()
      return true
    }
    if (drawer) {
      setDrawer(false)
      return true
    }
    const prev = connected && history.current.pop()
    if (prev) {
      select(prev.current)
      setTarget('')
      stack(prev.pages)
      setDrawer(prev.drawer)
      return true
    }
    return false
  }, [picker, pages, drawer, share, connected, popPanel])
  const panel = (page: Panel) => {
    showPicker(null)
    stack((prev) => {
      if (page.view === 'search' && prev.at(-1)?.view === 'search') return prev
      return [...prev, page]
    })
  }
  const go = (id = '', message = '', query?: string) => {
    if (
      matchMedia('(max-width: 899px)').matches &&
      ((drawer && !pages.length) ||
        ['search', 'archive', 'inbox'].includes(pages.at(-1)?.view || ''))
    ) {
      // Going from a result to a chat changes the workspace. Keep its
      // origin too, so Back restores the search and the drawer behind it.
      const saved = pages.map((p) => (p.view === 'search' ? { ...p, query } : p))
      history.current.push({ current, pages: saved, drawer })
      if (history.current.length > 12) history.current.shift()
    } else if (id !== current) history.current = []
    pendingQuote.current = null
    select(id)
    setTarget(message)
    close()
    if (current === id) void refresh().catch(() => notice('请检查本机连接。'))
    if (!id && info?.platform !== 'android') focus()
  }
  function quoteTo(project: string, answer: Message) {
    go(project)
    pendingQuote.current = { project, answer }
  }
  useEffect(() => {
    const pending = pendingQuote.current
    if (!pending || !data.ready || !info || current !== pending.project) return
    pendingQuote.current = null
    const answer = pending.answer
    const source = info.spaces.find((s) => s.id === answer.space)
    if (data.space?.archived || source?.archived || source?.parent !== current) {
      notice('对话已移出或已归档，草稿没变。')
      return
    }
    if (data.draft.quote) {
      notice('项目已有引用，请先发送或取消原引用。')
      return
    }
    const quote = excerpt(answer.body)
    data.update({ quote, quote_from: { space: source.id, message: answer.id } })
    if (quote !== answer.body) notice('已引用前 2000 字，点引用可核对。')
    if (info.platform !== 'android') focus()
  }, [current, info, data.ready, data.space, data.draft.quote, data.update, notice])
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && back()) {
        e.preventDefault()
        e.stopPropagation()
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault()
        if (connected && !cancelShare.current) panel({ view: 'search', global: true })
      }
    }
    window.agentBack = back
    window.savedFile = notice
    window.addEventListener('keydown', key)
    return () => window.removeEventListener('keydown', key)
  }, [back, notice, connected])
  useEffect(() => {
    window.receiveShare = (entry) => {
      if (connected) return acceptShare(entry)
      window.PersonalAgent?.finishShare?.(entry.id)
      notice('请先连接主服务，再从原应用分享。')
    }
    window.receiveInbox = (id) => {
      if (!connected) return
      showPicker(null)
      setDrawer(false)
      stack([{ view: 'inbox', focus: id || undefined }])
    }
    return () => {
      delete window.receiveShare
      delete window.receiveInbox
    }
  }, [connected, notice])
  const started = useRef(false)
  useEffect(() => {
    const id = sessionStorage.getItem('just-connected')
    if (!id || !info) return
    sessionStorage.removeItem('just-connected')
    if (info.linked?.id === id) notice('已连接 ' + info.linked.name + '，从左上角打开项目')
  }, [info, notice])
  useEffect(() => {
    if (((!info || (connected && !data.ready)) && !problem) || started.current) return
    started.current = true
    window.ipc?.postMessage('ready')
    window.PersonalAgent?.ready()
  }, [info, connected, data.ready, problem])
  const swipe = useSwipe(
    'right',
    () => setDrawer(true),
    connected && !drawer && !pages.length && !picker && !share,
  )
  if (!info)
    return (
      <div className="loading">
        {problem ? (
          <>
            <p>{problem}</p>
            {!data.revoked && (
              <button className="subtle" onClick={() => location.reload()}>
                重新连接
              </button>
            )}
            <ReturnLocal saveAll={data.saveAll} revoked={data.revoked} />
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
        quoteTo,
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
        popPanel,
        canBack: drawer || pages.length > 1 || !connected,
      }}
    >
      <div
        className={'shell' + (collapsed ? ' collapsed' : '') + (side ? ' split' : '')}
        data-platform={info.platform}
        inert={!!share && connected}
        onPointerDownCapture={toast ? () => say('') : undefined}
        onKeyDownCapture={toast ? () => say('') : undefined}
      >
        {!connected && <Start inactive={!!modal} />}
        {connected && !collapsed && (
          <div className="rail" inert={drawer}>
            <Navigation hide={() => collapse(true)} />
          </div>
        )}
        {connected && (
          <main inert={drawer} {...swipe.handlers}>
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
            {(picker === 'message' || picker === 'photo') && (
              <ModelPicker which="message" imagesOnly={picker === 'photo'} />
            )}
          </main>
        )}
        {connected && !drawer && swipe.distance > 0 && (
          <div
            inert
            aria-hidden="true"
            className="layer drawer peek"
            style={{
              backgroundColor: 'rgba(16,43,36,' + Math.min(0.21, swipe.distance / 1280) + ')',
            }}
          >
            <div
              className="sheet"
              style={{ transform: 'translateX(calc(-100% + min(100%, ' + swipe.distance + 'px)))' }}
            >
              <Navigation hide={() => {}} />
            </div>
          </div>
        )}
        {connected && drawer && (
          <Sheet area="drawer" hidden={pages.length > 0} close={back}>
            <Navigation hide={back} />
          </Sheet>
        )}
        {pages.map((page, i) => (
          <Sheet
            key={page.view + i}
            view={page.view}
            close={back}
            area={area(page)}
            hidden={i !== pages.length - 1}
          >
            <View
              page={page}
              previous={i > 0 || drawer || !connected}
              visible={i === pages.length - 1}
            />
          </Sheet>
        ))}
        {picker && picker !== 'message' && picker !== 'photo' && (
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
      {share && connected && (
        <ShareSheet
          key={share.id}
          item={share}
          cancelRef={cancelShare}
          finish={() => {
            window.PersonalAgent?.finishShare?.(share.id)
            acceptShare(null)
          }}
        />
      )}
    </Context.Provider>
  )
}
// Older WebViews accept gap on grid but ignore it on flex containers.
function checkFlexGap() {
  const probe = document.createElement('div')
  probe.style.cssText = 'position:absolute;display:flex;flex-direction:column;row-gap:1px'
  probe.append(document.createElement('div'), document.createElement('div'))
  document.body.append(probe)
  document.documentElement.classList.toggle('no-flex-gap', probe.scrollHeight !== 1)
  probe.remove()
}
checkFlexGap()
const root = document.getElementById('root')!
const mobile = window.PersonalAgent
const app = createRoot(
  root,
  mobile?.renderFailed ? { onUncaughtError: () => mobile.renderFailed?.() } : {},
)
root.dataset.started = 'true'
app.render(<App />)
